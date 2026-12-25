//! MySQL and MariaDB. This file connects and runs queries, `catalog` reads what
//! the database contains.

mod catalog;
mod decode;

use crate::driver::{Limits, QueryOptions, TabId, detached};
use crate::error::full_message;
use crate::reserved::Reserved;
use crate::sql::Dialect;
use crate::statement::{self, Kind, Statement};
use crate::stream::{self, Producer, RowStream};
use crate::tls::{self, filled};
use crate::{CancellationToken, Error, QueryResult, Result, Rows};
use mysql_async::prelude::Queryable;
use mysql_async::{
    ClientIdentity, Conn, Opts, OptsBuilder, Pool, PoolConstraints, PoolOpts, SslOpts,
};
use selisik_core::connection::{ConnectionKind, SavedConnection};
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{OwnedMutexGuard, OwnedSemaphorePermit, Semaphore};

const DIALECT: Dialect = Dialect::Mysql;

/// The statement was empty, or only a comment.
const EMPTY_QUERY: u16 = 1065;

pub(crate) struct Mysql {
    server: Arc<Server>,
    kind: ConnectionKind,
    read_only: bool,
    version: String,
    mariadb: bool,
    version_number: (u32, u32, u32),
}

struct Server {
    pool: Pool,
    /// For connections outside the pool.
    opts: Opts,
    connect_timeout: Duration,
    /// One for each connection of the pool, so that waiting for one that is in
    /// use does not count as time to connect.
    permits: Arc<Semaphore>,
    reserved: Reserved<Conn>,
}

/// The connection a query runs on.
enum Session {
    Pool(Conn, OwnedSemaphorePermit),
    Tab(OwnedMutexGuard<Conn>),
}

impl Deref for Session {
    type Target = Conn;

    fn deref(&self) -> &Conn {
        match self {
            Self::Pool(conn, _) => conn,
            Self::Tab(conn) => conn,
        }
    }
}

impl DerefMut for Session {
    fn deref_mut(&mut self) -> &mut Conn {
        match self {
            Self::Pool(conn, _) => conn,
            Self::Tab(conn) => conn,
        }
    }
}

fn error(error: mysql_async::Error) -> Error {
    match error {
        mysql_async::Error::Server(error) => Error::Database {
            message: error.message,
            code: Some(error.code.to_string()),
            position: None,
        },
        error => Error::Other(full_message(&error)),
    }
}

fn is_empty_query(error: &mysql_async::Error) -> bool {
    matches!(error, mysql_async::Error::Server(error) if error.code == EMPTY_QUERY)
}

/// The parts to send one after another, with their statements. That is the whole
/// script, except for a server before 5.5. It can run several statements at once
/// too, but the library does not see that. So procedures that return rows do not
/// work there either.
fn parts<'a>(
    conn: &Conn,
    script: &'a str,
    statements: &'a [Statement],
) -> Vec<(&'a str, &'a [Statement])> {
    // The statements in a routine cannot run on their own.
    let routine = |statement: &Statement| {
        let kinds = [
            "CREATE_PROCEDURE",
            "CREATE_FUNCTION",
            "CREATE_TRIGGER",
            "CREATE_EVENT",
        ];
        kinds.contains(&statement.command.as_str())
    };
    if conn.server_version() >= (5, 5, 0) || statements.len() < 2 || statements.iter().any(routine)
    {
        return vec![(script, statements)];
    }
    let one = |statement: &'a Statement| (statement.text.as_str(), std::slice::from_ref(statement));
    statements.iter().map(one).collect()
}

/// Runs a script and reads the results of all its statements.
async fn collect(
    conn: &mut Conn,
    script: &str,
    statements: &[Statement],
    max_rows: Option<usize>,
) -> Result<Vec<QueryResult>, mysql_async::Error> {
    let mut results = Vec::new();
    for (script, statements) in parts(conn, script, statements) {
        results.extend(collect_part(conn, script, statements, max_rows).await?);
    }
    Ok(results)
}

async fn collect_part(
    conn: &mut Conn,
    script: &str,
    statements: &[Statement],
    max_rows: Option<usize>,
) -> Result<Vec<QueryResult>, mysql_async::Error> {
    let mut results = Vec::new();
    let mut statement = 0;
    let mut reader = match conn.query_iter(script).await {
        Err(error) if is_empty_query(&error) => return Ok(results),
        reader => reader?,
    };
    loop {
        let Some(columns) = reader.columns() else {
            // This is where an error in a later statement shows up.
            return match reader.next().await {
                Err(error) if !is_empty_query(&error) => Err(error),
                _ => Ok(results),
            };
        };
        let mut result = QueryResult::default();
        let mut call = false;
        if let Some(statement) = statements.get(statement) {
            result.command = statement.command.clone();
            result.text = statement.text.clone();
            call = statement.command == "CALL";
        }
        result.data.fields = columns.iter().map(decode::field).collect();
        if columns.is_empty() {
            result.affected_rows = Some(reader.affected_rows());
        }
        // A procedure returns any number of results, and then one without columns.
        if !call || columns.is_empty() {
            statement += 1;
        }
        while let Some(row) = reader.next().await? {
            result.row_count += 1;
            if max_rows.is_none_or(|max| result.data.rows.len() < max) {
                result.data.rows.push(decode::row(row));
            }
        }
        // A comment after the last statement has a result too.
        if statements.is_empty() || statement <= statements.len() {
            results.push(result);
        }
    }
}

/// Sends the rows of the first statement that returns some.
async fn stream_part(
    conn: &mut Conn,
    script: &str,
    producer: &mut Producer,
    sent: &mut bool,
) -> Result<(), mysql_async::Error> {
    let mut reader = conn.query_iter(script).await?;
    while let Some(columns) = reader.columns() {
        let send = !*sent && !columns.is_empty();
        if send {
            producer.fields(columns.iter().map(decode::field).collect());
            *sent = true;
        }
        while let Some(row) = reader.next().await? {
            if send {
                producer.row(decode::row(row)).await;
            }
        }
    }
    reader.next().await.map(drop)
}

/// Closes a connection without giving it back to the pool.
fn close(conn: Conn) {
    tokio::spawn(conn.disconnect());
}

impl Server {
    async fn timed(
        &self,
        connecting: impl Future<Output = mysql_async::Result<Conn>>,
    ) -> Result<Conn> {
        match tokio::time::timeout(self.connect_timeout, connecting).await {
            Ok(result) => result.map_err(|failure| match error(failure) {
                Error::Database { message, .. } | Error::Other(message) => Error::Connect(message),
                other => other,
            }),
            Err(_) => Err(Error::connect("timed out")),
        }
    }

    /// A connection outside the pool, which is closed when it is dropped.
    async fn open(&self) -> Result<Conn> {
        self.timed(Conn::new(self.opts.clone())).await
    }

    async fn session(&self, tab: Option<TabId>) -> Result<Session> {
        if let Some(conn) = self.reserved.get(tab).await {
            return Ok(Session::Tab(conn));
        }
        let permit = self.permits.clone().acquire_owned().await;
        let permit = permit.map_err(|_| Error::connect("closed"))?;
        Ok(Session::Pool(
            self.timed(self.pool.get_conn()).await?,
            permit,
        ))
    }

    /// Waits for the work, or tells the server to stop it.
    async fn cancelable<T>(
        &self,
        id: u32,
        cancel: &CancellationToken,
        work: impl Future<Output = Result<T, mysql_async::Error>>,
    ) -> Result<T> {
        if cancel.is_cancelled() {
            return Err(Error::Canceled);
        }
        let mut work = std::pin::pin!(work);
        tokio::select! {
            biased;
            result = &mut work => return result.map_err(error),
            () = cancel.cancelled() => {}
        }
        let mut other = self.open().await?;
        // The server ignores a request that arrives between two statements, and
        // some functions, such as `sleep`, only end early.
        for _ in 0..40 {
            let request = other.query_drop(format!("KILL QUERY {id}"));
            let _ = tokio::time::timeout(Duration::from_secs(5), request).await;
            if tokio::time::timeout(Duration::from_millis(250), &mut work)
                .await
                .is_ok()
            {
                break;
            }
        }
        Err(Error::Canceled)
    }

    /// Gives a connection back to the pool in the state it was in.
    async fn finish(&self, session: Session, statements: &[Statement], broken: bool) {
        let Session::Pool(mut conn, _permit) = session else {
            return;
        };
        let transaction = |statement: &Statement| statement.kind == Kind::Transaction;
        let rollback = statements.iter().any(transaction);
        // A late request to cancel would stop the next query.
        if broken || rollback && conn.query_drop("ROLLBACK").await.is_err() {
            close(conn);
        }
    }

    async fn run(&self, script: &str, options: &QueryOptions) -> Result<Vec<QueryResult>> {
        let statements = statement::split(DIALECT, script);
        if statements.is_empty() {
            return Ok(Vec::new());
        }
        let mut session = self.session(options.tab).await?;
        let id = session.id();
        let work = collect(&mut session, script, &statements, options.max_rows);
        let result = self.cancelable(id, &options.cancel, work).await;
        // An error that is not from the database leaves the connection broken.
        let broken = matches!(&result, Err(error) if !matches!(error, Error::Database { .. }));
        self.finish(session, &statements, broken).await;
        result.map_err(|error| explain(script, error))
    }

    async fn run_in_transaction(
        &self,
        script: &str,
        tab: Option<TabId>,
    ) -> Result<Vec<QueryResult>> {
        let statements = statement::split(DIALECT, script);
        let mut session = self.session(tab).await?;
        // In a tab, an error only undoes this script and not the transaction.
        let (begin, commit, rollback) = match session {
            Session::Pool(..) => ("START TRANSACTION", "COMMIT", "ROLLBACK"),
            Session::Tab(_) => (
                "SAVEPOINT selisik",
                "RELEASE SAVEPOINT selisik",
                "ROLLBACK TO SAVEPOINT selisik",
            ),
        };
        let own = matches!(session, Session::Pool(..));
        session.query_drop(begin).await.map_err(error)?;
        let results = collect(&mut session, script, &statements, None).await;
        let end = if results.is_ok() { commit } else { rollback };
        let ended = session.query_drop(end).await;
        self.finish(session, &[], ended.is_err()).await;
        let results = results.map_err(error)?;
        // The savepoint is gone if a statement ended the transaction.
        if own {
            ended.map_err(error)?;
        }
        Ok(results)
    }

    async fn stream(&self, script: &str, mut producer: Producer) {
        // Outside the pool, because a stream can stay open for long.
        let mut conn = match self.open().await {
            Ok(conn) => conn,
            Err(error) => return producer.finish(Err(error)).await,
        };
        let statements = statement::split(DIALECT, script);
        let stop = producer.stop.clone();
        let id = conn.id();
        let work = async {
            let mut sent = false;
            for (script, _) in parts(&conn, script, &statements) {
                stream_part(&mut conn, script, &mut producer, &mut sent).await?;
            }
            Ok(())
        };
        let work = async {
            match work.await {
                Err(error) if is_empty_query(&error) => Ok(()),
                result => result,
            }
        };
        let result = self.cancelable(id, &stop, work).await;
        producer.finish(result).await;
        close(conn);
    }
}

/// `DELIMITER` is a command of MySQL's own client, which many scripts contain.
fn explain(script: &str, error: Error) -> Error {
    let first = script.split_whitespace().next().unwrap_or_default();
    match error {
        Error::Database {
            message,
            code,
            position,
        } if first.eq_ignore_ascii_case("DELIMITER") => Error::Database {
            message: format!("DELIMITER is only supported in the command line client, {message}"),
            code,
            position,
        },
        error => error,
    }
}

fn tls_options(connection: &SavedConnection) -> Result<SslOpts> {
    // Only for its errors, which name the file that cannot be read.
    tls::config(connection)?;
    let path = |file| filled(file).map(PathBuf::from);
    let mut options = SslOpts::default()
        .with_danger_accept_invalid_certs(!tls::checks_certificate(connection))
        // MySQL makes its own certificates without the name of the host, and its
        // clients do not compare it unless asked to.
        .with_danger_skip_domain_validation(true);
    if let Some(ca) = path(&connection.ssl_ca_file) {
        options = options
            .with_root_certs(vec![ca.into()])
            .with_disable_built_in_roots(true);
    }
    let files = (
        path(&connection.ssl_cert_file),
        path(&connection.ssl_key_file),
    );
    if let (Some(cert), Some(key)) = files {
        options = options.with_client_identity(Some(ClientIdentity::new(cert.into(), key.into())));
    }
    Ok(options)
}

fn options(connection: &SavedConnection, limits: &Limits) -> Result<Opts> {
    let constraints = PoolConstraints::new(0, limits.max_connections.max(1));
    let pool = PoolOpts::default()
        .with_constraints(constraints.unwrap_or_default())
        .with_inactive_connection_ttl(limits.idle_timeout)
        // Keeps what a query has set, as before.
        .with_reset_connection(false);
    let clear_text = connection.options.get("enableClearText");
    let mut options = OptsBuilder::default()
        .user(filled(&connection.username))
        .pass(filled(&connection.password))
        .db_name(filled(&connection.database))
        .enable_cleartext_plugin(clear_text.and_then(|value| value.as_bool()) == Some(true))
        .prefer_socket(false)
        .pool_opts(pool);
    if connection.use_socket {
        let socket = filled(&connection.socket_path).unwrap_or("/var/run/mysqld/mysqld.sock");
        options = options.socket(Some(socket));
    } else {
        options = options
            .ip_or_hostname(filled(&connection.host).unwrap_or("localhost"))
            .tcp_port(connection.port.unwrap_or(3306));
        if connection.ssl {
            options = options.ssl_opts(tls_options(connection)?);
        }
    }
    Ok(options.into())
}

/// The numbers at the start of a version, such as `10.11.2-MariaDB`.
fn version_number(version: &str) -> (u32, u32, u32) {
    let end = version.find(|char: char| !char.is_ascii_digit() && char != '.');
    let numbers = version[..end.unwrap_or(version.len())].split('.');
    let mut numbers = numbers.map(|number| number.parse().unwrap_or(0));
    let mut next = || numbers.next().unwrap_or(0);
    (next(), next(), next())
}

impl Mysql {
    pub async fn connect(connection: &SavedConnection, limits: &Limits) -> Result<Self> {
        let opts = options(connection, limits)?;
        let server = Server {
            pool: Pool::new(opts.clone()),
            opts,
            connect_timeout: limits.connect_timeout,
            permits: Arc::new(Semaphore::new(limits.max_connections.max(1))),
            reserved: Reserved::new(limits.max_reserved),
        };
        let mut mysql = Self {
            server: Arc::new(server),
            kind: connection.kind,
            read_only: connection.read_only,
            version: String::new(),
            mariadb: false,
            version_number: (0, 0, 0),
        };
        let rows = mysql.read("SELECT VERSION() AS version").await?;
        mysql.version = crate::text::first_column(&rows).pop().unwrap_or_default();
        mysql.mariadb = mysql.version.contains("MariaDB");
        mysql.version_number = version_number(&mysql.version);
        Ok(mysql)
    }

    async fn read(&self, sql: &str) -> Result<Rows> {
        let mut session = self.server.session(None).await?;
        let results = collect(&mut session, sql, &[], None).await;
        crate::driver::first(results.map_err(error)?)
    }

    async fn run_script(&self, sql: &str, options: &QueryOptions) -> Result<Vec<QueryResult>> {
        let server = self.server.clone();
        let sql = sql.to_string();
        let mut options = options.clone();
        options.cancel = options.cancel.child_token();
        let _stop = options.cancel.clone().drop_guard();
        detached(async move { server.run(&sql, &options).await }).await
    }

    async fn run_atomic(&self, sql: &str, tab: Option<TabId>) -> Result<Vec<QueryResult>> {
        let server = self.server.clone();
        let sql = sql.to_string();
        detached(async move { server.run_in_transaction(&sql, tab).await }).await
    }

    /// Runs a script that changes settings of its connection.
    async fn run_apart(&self, sql: &str) -> Result<()> {
        let mut conn = self.server.open().await?;
        let sql = sql.to_string();
        detached(async move {
            let statements = statement::split(DIALECT, &sql);
            let results = collect(&mut conn, &sql, &statements, Some(0)).await;
            results.map(drop).map_err(error)
        })
        .await
    }

    async fn open_stream(&self, sql: &str, chunk: usize) -> Result<RowStream> {
        let (producer, pending) = stream::channel(chunk);
        let server = self.server.clone();
        let sql = sql.to_string();
        tokio::spawn(async move { server.stream(&sql, producer).await });
        pending.open().await
    }

    async fn release_tab(&self, tab: TabId) -> Result<()> {
        if let Some(mut conn) = self.server.reserved.remove(tab).await {
            conn.query_drop("ROLLBACK").await.map_err(error)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_versions() {
        assert_eq!(version_number("8.4.13"), (8, 4, 13));
        assert_eq!(version_number("10.11.2-MariaDB-1:10.11.2"), (10, 11, 2));
        assert_eq!(version_number("5.7"), (5, 7, 0));
        assert_eq!(version_number(""), (0, 0, 0));
    }
}
