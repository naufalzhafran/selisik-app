//! Redis. It has no tables, so its keys are shown as a table named `keys` and
//! the output of `INFO` as a view named `info`.

mod command;
mod edit;
mod reply;

use crate::sql::Dialect;
use crate::tls::{self, filled};
use crate::{
    Changes, Column, Error, Features, Field, Filter, Limits, NameFilter, PrimaryKeyColumn,
    QueryOptions, QueryResult, Result, Row, RowStream, Rows, TabId, Table, TableKind,
    TableProperties, TableQuery, TableRef, Value, driver::Driver, error::full_message,
};
use ::redis::aio::MultiplexedConnection;
use ::redis::{
    AsyncConnectionConfig, Cmd, ErrorKind, Pipeline, RedisConnectionInfo, RedisError,
    Value as Reply, cmd, pipe,
};
use async_trait::async_trait;
use command::Command;
use rustls::pki_types::ServerName;
use selisik_core::connection::{ConnectionKind, SavedConnection};
use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_util::task::AbortOnDropHandle;

const KEYS: &str = "keys";
const INFO: &str = "info";
/// The columns of `keys`: name, type and whether it can be edited.
const COLUMNS: [(&str, &str, bool); 6] = [
    ("key", "TEXT", true),
    ("value", "json", true),
    ("type", "TEXT", false),
    ("encoding", "TEXT", false),
    ("ttl", "INTEGER", true),
    ("memory", "INTEGER", false),
];
/// How many keys the server looks at for one reply.
const SCAN_COUNT: usize = 1000;

struct Settings {
    host: String,
    port: u16,
    username: Option<String>,
    password: Option<String>,
    tls: Option<TlsConnector>,
    timeout: Duration,
}

struct Open {
    connection: MultiplexedConnection,
    /// Reads and writes. Dropping it closes the connection.
    task: AbortOnDropHandle<()>,
}

pub(crate) struct Redis {
    settings: Settings,
    /// One connection for everything, so that `SELECT` also changes which keys
    /// are listed.
    open: Mutex<Option<Open>>,
    /// Held while a new connection is made.
    opening: tokio::sync::Mutex<()>,
    /// To go back to after the connection was lost.
    database: Mutex<i64>,
    version: String,
    read_only: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Closes the connection unless the script came to its end. Nothing else stops a
/// command that waits, such as `BLPOP`, and all others would wait behind it.
struct Running<'a> {
    redis: &'a Redis,
    done: bool,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        if !self.done {
            lock(&self.redis.open).take();
        }
    }
}

impl Settings {
    async fn open(&self, database: i64) -> Result<Open> {
        let opening = async {
            let address = (self.host.as_str(), self.port);
            let stream = TcpStream::connect(address).await.map_err(Error::connect)?;
            let _ = stream.set_nodelay(true);
            // Notices a server that is gone, because replies can take any time.
            let keepalive = socket2::TcpKeepalive::new()
                .with_time(Duration::from_secs(30))
                .with_interval(Duration::from_secs(10));
            let _ = socket2::SockRef::from(&stream).set_tcp_keepalive(&keepalive);
            let Some(tls) = &self.tls else {
                return self.start(stream, database).await;
            };
            let name = ServerName::try_from(self.host.clone()).map_err(Error::connect)?;
            let stream = tls.connect(name, stream).await.map_err(Error::connect)?;
            self.start(stream, database).await
        };
        let timeout = tokio::time::timeout(self.timeout, opening).await;
        timeout.unwrap_or_else(|_| Err(Error::Connect("The server did not answer in time".into())))
    }

    async fn start<S>(&self, stream: S, database: i64) -> Result<Open>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let mut info = RedisConnectionInfo::default()
            .set_db(database)
            .set_skip_set_lib_name();
        if let Some(username) = &self.username {
            info = info.set_username(username);
        }
        if let Some(password) = &self.password {
            info = info.set_password(password);
        }
        let config = AsyncConnectionConfig::new().set_response_timeout(None);
        let connection = MultiplexedConnection::new_with_config(&info, stream, config).await;
        let (connection, task) = connection.map_err(|error| Error::Connect(message(&error)))?;
        Ok(Open {
            connection,
            task: AbortOnDropHandle::new(tokio::spawn(task)),
        })
    }
}

fn message(error: &RedisError) -> String {
    match (error.kind(), error.code()) {
        (ErrorKind::Server(_) | ErrorKind::Extension, Some(code)) => {
            reply::server_error(code, error.detail())
        }
        _ => full_message(error),
    }
}

fn failed(error: RedisError) -> Error {
    match error.kind() {
        ErrorKind::Server(_) | ErrorKind::Extension => Error::Database {
            message: message(&error),
            code: error.code().map(Into::into),
            position: None,
        },
        _ => Error::Other(message(&error)),
    }
}

/// An error that the server replied with, also as one of several replies.
fn accept(reply: Reply) -> Result<Reply> {
    match reply {
        Reply::ServerError(error) => Err(Error::Database {
            message: reply::server_error(error.code(), error.details()),
            code: Some(error.code().into()),
            position: None,
        }),
        reply => Ok(reply),
    }
}

fn no_table(table: &TableRef) -> Error {
    Error::Other(format!("Redis has no table {}", table.name))
}

/// Which keys a filter asks for. What the user writes is the start of a key.
fn pattern(filter: &Filter) -> String {
    let text = match filter {
        Filter::Sql(text) => text.clone(),
        Filter::Conditions(conditions) => {
            let condition = conditions
                .iter()
                .find(|condition| condition.column == "key");
            let value = condition.and_then(|condition| condition.values.first());
            value.map(Value::to_string).unwrap_or_default()
        }
    };
    let text = text.trim();
    format!("{}*", text.strip_suffix('*').unwrap_or(text))
}

impl Redis {
    pub async fn connect(connection: &SavedConnection, limits: &Limits) -> Result<Self> {
        let tls = match connection.ssl {
            true => Some(TlsConnector::from(Arc::new(tls::config(connection)?))),
            false => None,
        };
        let text = |text| filled(text).map(String::from);
        let database = filled(&connection.database).and_then(|name| name.trim().parse().ok());
        let mut redis = Self {
            settings: Settings {
                host: text(&connection.host).unwrap_or_else(|| "localhost".into()),
                port: connection.port.unwrap_or(6379),
                username: text(&connection.username),
                password: text(&connection.password),
                tls,
                timeout: limits.connect_timeout,
            },
            open: Mutex::new(None),
            opening: tokio::sync::Mutex::new(()),
            database: Mutex::new(database.unwrap_or(0)),
            version: "Unknown".into(),
            read_only: connection.read_only,
        };
        // Opening says nothing yet: a server that wants a password or TLS only
        // tells after the first command.
        let info = match redis.info().await {
            Ok(info) => info,
            // Not every user may run INFO.
            Err(Error::Database { code, .. }) if code.as_deref() == Some("NOPERM") => Vec::new(),
            Err(error @ Error::Connect(_)) => return Err(error),
            Err(error) => return Err(Error::connect(error)),
        };
        if let Some((_, version)) = info.into_iter().find(|(name, _)| name == "redis_version") {
            redis.version = version;
        }
        Ok(redis)
    }

    /// The connection, or a new one if it was lost.
    async fn connection(&self) -> Result<MultiplexedConnection> {
        let current = || {
            let open = lock(&self.open);
            let open = open.as_ref().filter(|open| !open.task.is_finished());
            open.map(|open| open.connection.clone())
        };
        if let Some(connection) = current() {
            return Ok(connection);
        }
        let _opening = self.opening.lock().await;
        if let Some(connection) = current() {
            return Ok(connection);
        }
        let database = *lock(&self.database);
        let open = self.settings.open(database).await?;
        let connection = open.connection.clone();
        *lock(&self.open) = Some(open);
        Ok(connection)
    }

    async fn send(&self, command: &Cmd) -> Result<Reply> {
        let mut connection = self.connection().await?;
        accept(
            connection
                .send_packed_command(command)
                .await
                .map_err(failed)?,
        )
    }

    /// Sends commands together and returns a reply for each of them.
    async fn send_all(&self, commands: &Pipeline) -> Result<Vec<Reply>> {
        let count = commands.len();
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut connection = self.connection().await?;
        connection
            .send_packed_commands(commands, 0, count)
            .await
            .map_err(failed)
    }

    async fn info(&self) -> Result<Vec<(String, String)>> {
        Ok(reply::info(&reply::text(&self.send(&cmd("INFO")).await?)))
    }

    /// Whether the server lists the command as one that only reads. It also
    /// knows the commands of its modules.
    async fn only_reads(&self, command: &Command) -> bool {
        if let Some(known) = command.is_read_only() {
            return known;
        }
        let mut question = cmd("COMMAND");
        question.arg("INFO").arg(&command.words[0]);
        let Ok(Reply::Array(commands)) = self.send(&question).await else {
            return false;
        };
        let Some(Reply::Array(details)) = commands.first() else {
            return false;
        };
        match details.get(2) {
            Some(Reply::Array(flags) | Reply::Set(flags)) => {
                flags.iter().any(|flag| reply::text(flag) == "readonly")
            }
            _ => false,
        }
    }

    async fn run_line(&self, line: &str, read_only: bool) -> Result<Rows> {
        let refused = |message: String| Ok(reply::single("error", message.into()));
        let Some(command) = Command::parse(line) else {
            return refused(
                "Invalid argument(s): a quote is not closed or has text after it".into(),
            );
        };
        if command.is_endless() {
            let name = command.name.to_uppercase();
            return refused(format!("{name} is not supported here"));
        }
        if read_only && !self.only_reads(&command).await {
            return refused("This command is not allowed in Read-Only mode.".into());
        }
        let mut message = Cmd::new();
        for word in &command.words {
            message.arg(word);
        }
        let reply = match self.send(&message).await {
            Ok(reply) => reply,
            // The other commands still run.
            Err(Error::Database { message, .. }) => return refused(message),
            Err(error) => return Err(error),
        };
        match command.name.as_str() {
            "select" if reply == Reply::Okay => {
                let name = command
                    .words
                    .get(1)
                    .map(|word| String::from_utf8_lossy(word));
                if let Some(database) = name.and_then(|name| name.parse().ok()) {
                    *lock(&self.database) = database;
                }
            }
            "reset" => *lock(&self.database) = 0,
            _ => {}
        }
        Ok(reply::rows(&command, reply))
    }

    async fn run_lines(&self, script: &str, options: &QueryOptions) -> Result<Vec<QueryResult>> {
        let mut running = Running {
            redis: self,
            done: false,
        };
        let mut results = Vec::new();
        let lines = script.lines().map(str::trim);
        for line in lines.filter(|line| !line.is_empty() && !line.starts_with('#')) {
            let mut data = self.run_line(line, options.read_only).await?;
            let row_count = data.rows.len() as u64;
            data.rows.truncate(options.max_rows.unwrap_or(usize::MAX));
            results.push(QueryResult {
                data,
                row_count,
                affected_rows: None,
                command: line
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_uppercase(),
                text: line.into(),
            });
        }
        running.done = true;
        Ok(results)
    }

    /// The names of keys, in the order of the server, up to a number of them.
    async fn scan(&self, pattern: &str, limit: Option<usize>) -> Result<Vec<Vec<u8>>> {
        let mut cursor = String::from("0");
        let mut keys = Vec::new();
        // The server can return a key twice.
        let mut known = HashSet::new();
        loop {
            let mut scan = cmd("SCAN");
            scan.arg(&cursor)
                .arg("MATCH")
                .arg(pattern)
                .arg("COUNT")
                .arg(SCAN_COUNT);
            let Reply::Array(parts) = self.send(&scan).await? else {
                return Err(Error::other("SCAN returned something else than a list"));
            };
            let mut parts = parts.into_iter();
            cursor = parts
                .next()
                .map(|cursor| reply::text(&cursor))
                .unwrap_or_default();
            if let Some(Reply::Array(page)) = parts.next() {
                for key in page {
                    if let Reply::BulkString(key) = key
                        && known.insert(key.clone())
                    {
                        keys.push(key);
                    }
                }
            }
            let enough = limit.is_some_and(|limit| keys.len() >= limit);
            if enough || cursor == "0" || cursor.is_empty() {
                return Ok(keys);
            }
        }
    }

    /// The rows of keys, without those that are gone.
    async fn rows(&self, keys: &[Vec<u8>]) -> Result<Vec<Row>> {
        let mut questions = pipe();
        for key in keys {
            questions.cmd("TYPE").arg(key);
            questions.cmd("OBJECT").arg("ENCODING").arg(key);
            questions.cmd("TTL").arg(key);
            questions.cmd("MEMORY").arg("USAGE").arg(key);
        }
        let details = self.send_all(&questions).await?;
        let mut values = pipe();
        let mut found = Vec::new();
        for (key, details) in keys.iter().zip(details.chunks(4)) {
            let kind = reply::text(&accept(details[0].clone())?);
            let words: &[&str] = match kind.as_str() {
                "none" => continue,
                "string" => &["GET"],
                "list" => &["LRANGE", "0", "-1"],
                "set" => &["SMEMBERS"],
                "zset" => &["ZRANGE", "0", "-1", "WITHSCORES"],
                "hash" => &["HGETALL"],
                "stream" => &["XRANGE", "-", "+"],
                "ReJSON-RL" => &["JSON.GET"],
                // Of a module. Its type is shown without a value.
                _ => &["EXISTS"],
            };
            let question = values.cmd(words[0]).arg(key);
            for word in &words[1..] {
                question.arg(word);
            }
            found.push((key, kind, details, words.join(" ")));
        }
        let values = self.send_all(&values).await?;
        let rows = found
            .into_iter()
            .zip(values)
            .map(|((key, kind, details, line), value)| {
                // Old servers have no MEMORY, and a user may not run everything.
                let detail = |index: usize| match &details[index] {
                    Reply::ServerError(_) => Value::Null,
                    reply => reply::cell(reply.clone()),
                };
                let encoding = match detail(1) {
                    Value::Null => "unknown".into(),
                    encoding => encoding,
                };
                let value = match (value, kind.as_str()) {
                    (Reply::ServerError(_), _) => Value::Null,
                    (value, "ReJSON-RL") => {
                        let json = serde_json::from_str(&reply::text(&value));
                        json.map_or(Value::Null, Value::Json)
                    }
                    _ if line == "EXISTS" => Value::Null,
                    (value, _) => reply::value(&line, value),
                };
                let key = reply::cell(Reply::BulkString(key.clone()));
                vec![key, value, kind.into(), encoding, detail(2), detail(3)]
            });
        Ok(rows.collect())
    }

    async fn reply_text(&self, name: &str, key: &[u8]) -> Result<String> {
        Ok(reply::text(&self.send(cmd(name).arg(key)).await?))
    }

    async fn set_value(&self, key: &[u8], value: &Value) -> Result<()> {
        let mut kind = self.reply_text("TYPE", key).await?;
        // A new key starts as empty text.
        let new =
            kind == "none" || (kind == "string" && self.reply_text("STRLEN", key).await? == "0");
        if new {
            kind = edit::infer(value).into();
        }
        let commands = edit::write(key, &kind, value)?;
        let ttl: i64 = self.reply_text("PTTL", key).await?.parse().unwrap_or(-1);
        let mut script = pipe();
        script.atomic();
        if kind != "ReJSON-RL" {
            script.cmd("DEL").arg(key);
        }
        let keeps_ttl = ttl > 0 && !commands.is_empty();
        for command in commands {
            script.add_command(command);
        }
        if keeps_ttl {
            script.cmd("PEXPIRE").arg(key).arg(ttl);
        }
        // MULTI and a reply for each command come before the one of EXEC.
        let mut connection = self.connection().await?;
        let replies = connection
            .send_packed_commands(&script, script.len() + 1, 1)
            .await;
        for reply in replies.map_err(failed)? {
            if let Reply::Array(replies) = accept(reply)? {
                for reply in replies {
                    accept(reply)?;
                }
            }
        }
        Ok(())
    }

    async fn set_ttl(&self, key: &[u8], value: &Value) -> Result<()> {
        let mut command;
        match value.to_string().trim().parse::<i64>() {
            Ok(-1) => {
                command = cmd("PERSIST");
                command.arg(key);
            }
            Ok(seconds @ 1..) => {
                command = cmd("EXPIRE");
                command.arg(key).arg(seconds);
            }
            _ => {
                return Err(Error::other(
                    "The TTL must be -1 or a number of seconds above 0",
                ));
            }
        }
        self.send(&command).await.map(drop)
    }

    async fn set(&self, key: &[u8], column: &str, value: &Value) -> Result<()> {
        match column {
            "value" => self.set_value(key, value).await,
            "ttl" => self.set_ttl(key, value).await,
            _ => Err(Error::Other(format!(
                "The column {column} cannot be edited"
            ))),
        }
    }

    /// Fails if there is a key with the new name, which would be lost.
    async fn rename_key(&self, key: &[u8], new: &[u8]) -> Result<()> {
        if key == new {
            return Ok(());
        }
        if new.is_empty() {
            return Err(Error::other("A key needs a name"));
        }
        match self.send(cmd("RENAMENX").arg(key).arg(new)).await? {
            Reply::Int(0) | Reply::Boolean(false) => Err(exists(new)),
            _ => Ok(()),
        }
    }
}

fn exists(key: &[u8]) -> Error {
    Error::Other(format!(
        "The key {} already exists",
        String::from_utf8_lossy(key)
    ))
}

fn key_of(keys: &[(String, Value)]) -> Result<Vec<u8>> {
    let key = keys.iter().find(|(name, _)| name == "key");
    let key = key.ok_or_else(|| Error::other("The edit does not name a key"))?;
    Ok(edit::bytes(&key.1))
}

fn key_fields() -> Vec<Field> {
    reply::fields(COLUMNS.map(|(name, ..)| name))
}

/// Keeps only some columns, in the order they were asked for.
fn only(rows: Rows, columns: &[String]) -> Rows {
    if columns.is_empty() {
        return rows;
    }
    let index = |name: &String| rows.fields.iter().position(|field| field.name == *name);
    let kept: Vec<usize> = columns.iter().filter_map(index).collect();
    let pick = |row: &Row| kept.iter().map(|&index| row[index].clone()).collect();
    Rows {
        fields: kept
            .iter()
            .map(|&index| rows.fields[index].clone())
            .collect(),
        rows: rows.rows.iter().map(pick).collect(),
    }
}

#[async_trait]
impl Driver for Redis {
    fn kind(&self) -> ConnectionKind {
        ConnectionKind::Redis
    }

    fn dialect(&self) -> Option<Dialect> {
        None
    }

    fn read_only(&self) -> bool {
        self.read_only
    }

    fn version(&self) -> &str {
        &self.version
    }

    fn features(&self) -> Features {
        Features {
            properties: true,
            ..Features::default()
        }
    }

    async fn list_databases(&self, filter: &NameFilter) -> Result<Vec<String>> {
        let config = self.send(cmd("CONFIG").arg("GET").arg("databases")).await;
        let count = match config {
            Ok(Reply::Array(pair)) => pair
                .get(1)
                .and_then(|count| reply::text(count).parse().ok()),
            Ok(Reply::Map(pairs)) => pairs
                .first()
                .and_then(|(_, count)| reply::text(count).parse().ok()),
            // Hosted servers often refuse it.
            _ => None,
        };
        let names = (0..count.unwrap_or(16)).map(|index: u32| index.to_string());
        let wanted = |name: &String| match &filter.name {
            Some(only) => name == only,
            None => {
                (filter.only.is_empty() || filter.only.contains(name))
                    && !filter.ignore.contains(name)
            }
        };
        Ok(names.filter(wanted).collect())
    }

    async fn list_tables(&self, _filter: &NameFilter) -> Result<Vec<Table>> {
        Ok(vec![Table::new(None, KEYS, TableKind::Table)])
    }

    async fn list_views(&self, _filter: &NameFilter) -> Result<Vec<Table>> {
        Ok(vec![Table::new(None, INFO, TableKind::View)])
    }

    async fn list_columns(&self, table: Option<&TableRef>) -> Result<Vec<Column>> {
        let mut columns = Vec::new();
        let wanted = |name| table.is_none_or(|table| table.name == name);
        if let Some(table) = table.filter(|_| !wanted(KEYS) && !wanted(INFO)) {
            return Err(no_table(table));
        }
        if wanted(KEYS) {
            columns.extend(
                (0..)
                    .zip(COLUMNS)
                    .map(|(position, (name, data_type, editable))| Column {
                        table: KEYS.into(),
                        name: name.into(),
                        data_type: data_type.into(),
                        generated: !editable,
                        position,
                        ..Column::default()
                    }),
            );
        }
        if wanted(INFO) {
            let info = self.info().await?;
            columns.extend((0..).zip(info).map(|(position, (name, _))| Column {
                table: INFO.into(),
                name,
                data_type: "TEXT".into(),
                position,
                ..Column::default()
            }));
        }
        Ok(columns)
    }

    async fn primary_keys(&self, table: &TableRef) -> Result<Vec<PrimaryKeyColumn>> {
        let key = PrimaryKeyColumn {
            name: "key".into(),
            position: 1,
        };
        Ok(if table.name == KEYS {
            vec![key]
        } else {
            Vec::new()
        })
    }

    async fn table_properties(&self, table: &TableRef) -> Result<TableProperties> {
        Ok(TableProperties {
            size: self.count(table, &Filter::default()).await?,
            ..TableProperties::default()
        })
    }

    async fn table_script(&self, _table: &TableRef) -> Result<String> {
        Err(Error::NotSupported)
    }

    async fn view_script(&self, _view: &TableRef, _kind: TableKind) -> Result<String> {
        Err(Error::NotSupported)
    }

    async fn list_charsets(&self) -> Result<Vec<String>> {
        Ok(vec!["utf8".into()])
    }

    async fn default_charset(&self) -> Result<Option<String>> {
        Ok(Some("utf8".into()))
    }

    async fn run(&self, script: &str, options: &QueryOptions) -> Result<Vec<QueryResult>> {
        tokio::select! {
            biased;
            () = options.cancel.cancelled() => Err(Error::Canceled),
            results = self.run_lines(script, options) => results,
        }
    }

    async fn run_in_transaction(&self, _: &str, _: Option<TabId>) -> Result<Vec<QueryResult>> {
        Err(Error::NotSupported)
    }

    async fn run_stream(&self, _: &str, _: usize) -> Result<RowStream> {
        Err(Error::NotSupported)
    }

    async fn create_database(&self, _: &str, _: &str, _: &str) -> Result<String> {
        Err(Error::NotSupported)
    }

    /// Deletes every key of the database.
    async fn truncate_all(&self, _schema: Option<&str>) -> Result<()> {
        self.check_write()?;
        self.send(&cmd("FLUSHDB")).await.map(drop)
    }

    async fn disconnect(&self) {
        lock(&self.open).take();
    }

    /// A command that is not allowed is reported in its result, and the others
    /// still run.
    async fn query(&self, script: &str, options: &QueryOptions) -> Result<Vec<QueryResult>> {
        let options = QueryOptions {
            read_only: options.read_only || self.read_only,
            ..options.clone()
        };
        self.run(script, &options).await
    }

    fn select_sql(&self, query: &TableQuery) -> Result<String> {
        let pattern = pattern(&query.filter);
        Ok(format!(
            "SCAN 0 MATCH {pattern} COUNT {}",
            query.limit.unwrap_or(100)
        ))
    }

    async fn select(&self, query: &TableQuery) -> Result<Rows> {
        let rows = match query.table.name.as_str() {
            KEYS => {
                let offset = query.offset.unwrap_or(0) as usize;
                let end = query
                    .limit
                    .map(|limit| offset.saturating_add(limit as usize));
                let keys = self.scan(&pattern(&query.filter), end).await?;
                let end = end.unwrap_or(usize::MAX).min(keys.len());
                Rows {
                    fields: key_fields(),
                    rows: self.rows(&keys[offset.min(end)..end]).await?,
                }
            }
            INFO => {
                let info = self.info().await?;
                let row = info
                    .iter()
                    .map(|(_, value)| value.as_str().into())
                    .collect();
                Rows {
                    fields: reply::fields(info.iter().map(|(name, _)| name.as_str())),
                    rows: vec![row],
                }
            }
            _ => return Err(no_table(&query.table)),
        };
        Ok(only(rows, &query.columns))
    }

    async fn count(&self, table: &TableRef, filter: &Filter) -> Result<u64> {
        match (table.name.as_str(), pattern(filter)) {
            (KEYS, pattern) if pattern == "*" => Ok(reply::text(&self.send(&cmd("DBSIZE")).await?)
                .parse()
                .unwrap_or(0)),
            (KEYS, pattern) => Ok(self.scan(&pattern, None).await?.len() as u64),
            (INFO, _) => Ok(1),
            _ => Err(no_table(table)),
        }
    }

    async fn changes_sql(&self, _changes: &Changes) -> Result<Option<String>> {
        Err(Error::NotSupported)
    }

    async fn apply_changes(&self, changes: &Changes, _tab: Option<TabId>) -> Result<Vec<Rows>> {
        self.check_write()?;
        let inserts = changes.inserts.iter().map(|insert| &insert.table);
        let updates = changes.updates.iter().map(|update| &update.table);
        let deletes = changes.deletes.iter().map(|delete| &delete.table);
        if let Some(table) = inserts
            .chain(updates)
            .chain(deletes)
            .find(|table| table.name != KEYS)
        {
            return Err(no_table(table));
        }
        for delete in &changes.deletes {
            self.send(cmd("DEL").arg(key_of(&delete.keys)?)).await?;
        }
        for row in changes.inserts.iter().flat_map(|insert| &insert.rows) {
            let key = row.get("key").filter(|key| !key.is_null()).map(edit::bytes);
            let key = key.filter(|key| !key.is_empty());
            let key = key.ok_or_else(|| Error::other("A key needs a name"))?;
            if self.send(cmd("SET").arg(&key).arg("").arg("NX")).await? == Reply::Nil {
                return Err(exists(&key));
            }
            for column in ["value", "ttl"] {
                if let Some(value) = row.get(column).filter(|value| !value.is_null()) {
                    self.set(&key, column, value).await?;
                }
            }
        }
        // All updates name a key as it was before, so new names come last.
        let mut renamed = Vec::new();
        for update in &changes.updates {
            let key = key_of(&update.keys)?;
            match update.column.as_str() {
                "key" => renamed.push((key, edit::bytes(&update.value))),
                column => self.set(&key, column, &update.value).await?,
            }
        }
        for (key, new) in &renamed {
            self.rename_key(key, new).await?;
        }
        let mut results = Vec::new();
        for update in &changes.updates {
            let key = key_of(&update.keys)?;
            let new = renamed
                .iter()
                .find(|(old, _)| *old == key)
                .map(|(_, new)| new.clone());
            results.push(Rows {
                fields: key_fields(),
                rows: self.rows(&[new.unwrap_or(key)]).await?,
            });
        }
        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Condition, Operator};

    #[test]
    fn makes_patterns() {
        let condition = |column: &str, value: &str| {
            Filter::Conditions(vec![Condition {
                column: column.into(),
                operator: Operator::Equal,
                values: vec![value.into()],
                or: false,
            }])
        };
        assert_eq!(pattern(&Filter::default()), "*");
        assert_eq!(pattern(&condition("key", " user: ")), "user:*");
        assert_eq!(pattern(&condition("key", "user:*")), "user:*");
        assert_eq!(pattern(&condition("type", "list")), "*");
        assert_eq!(pattern(&Filter::Sql("a?".into())), "a?*");
    }
}
