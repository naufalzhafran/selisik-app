//! PostgreSQL. This file connects and runs queries, `catalog` reads what the
//! database contains.

mod catalog;
mod decode;

use crate::driver::{Limits, QueryOptions, TabId, detached};
use crate::error::full_message;
use crate::reserved::Reserved;
use crate::sql::Dialect;
use crate::statement::{self, Kind, Statement};
use crate::stream::{self, Producer, RowStream};
use crate::tls::{self, filled};
use crate::{CancellationToken, Error, Field, QueryResult, Result, Row, Rows, Value};
use deadpool_postgres::{Manager, Object, Pool, Runtime, Timeouts};
use futures_util::TryStreamExt;
use selisik_core::connection::SavedConnection;
use std::ops::Deref;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::OwnedMutexGuard;
use tokio_postgres::config::SslMode;
use tokio_postgres::error::{ErrorPosition, SqlState};
use tokio_postgres::types::Type;
use tokio_postgres::{Client, Config, SimpleQueryMessage, SimpleQueryStream};
use tokio_postgres_rustls::MakeRustlsConnect;

const DIALECT: Dialect = Dialect::Postgres;

pub(crate) struct Postgres {
    server: Arc<Server>,
    read_only: bool,
    schema: String,
    version: String,
    /// Such as `160004` for 16.4 and `90426` for 9.4.26.
    version_number: u32,
}

struct Server {
    pool: Pool,
    tls: MakeRustlsConnect,
    reserved: Reserved<Object>,
}

/// The connection a query runs on. It is short-lived, so its size does not matter.
#[allow(clippy::large_enum_variant)]
enum Session {
    Pool(Object),
    Tab(OwnedMutexGuard<Object>),
}

impl Deref for Session {
    type Target = Client;

    fn deref(&self) -> &Client {
        match self {
            Self::Pool(client) => client,
            Self::Tab(client) => client,
        }
    }
}

fn error(error: tokio_postgres::Error) -> Error {
    let Some(error) = error.as_db_error() else {
        return Error::Other(full_message(&error));
    };
    Error::Database {
        message: error.message().into(),
        code: Some(error.code().code().into()),
        position: match error.position() {
            Some(ErrorPosition::Original(position)) => Some(*position),
            _ => None,
        },
    }
}

fn connect_error(error: deadpool_postgres::PoolError) -> Error {
    match &error {
        deadpool_postgres::PoolError::Backend(backend) => match backend.as_db_error() {
            Some(error) => Error::connect(error.message()),
            None => Error::Connect(full_message(backend)),
        },
        deadpool_postgres::PoolError::Timeout(_) => Error::connect("timed out"),
        _ => Error::Connect(full_message(&error)),
    }
}

/// The names and types of the columns a statement returns.
type Types = Vec<(String, Type)>;

async fn prepare(client: &Client, sql: &str) -> Result<Types, tokio_postgres::Error> {
    let statement = client.prepare(sql).await?;
    let columns = statement.columns().iter();
    Ok(columns
        .map(|column| (column.name().into(), column.type_().clone()))
        .collect())
}

/// The types of a script with one statement. An error in the statement shows
/// up here, before it runs.
async fn only_types(
    client: &Client,
    script: &str,
    statements: &[Statement],
) -> Result<Option<Types>, tokio_postgres::Error> {
    // Transaction control has to work after an error, when nothing else does.
    if statements.len() != 1 || statements[0].kind == Kind::Transaction {
        return Ok(None);
    }
    match prepare(client, script).await {
        Ok(types) => Ok(Some(types)),
        // A connection pooler such as PgBouncer can lose prepared statements.
        Err(error)
            if [
                Some(&SqlState::DUPLICATE_PSTATEMENT),
                Some(&SqlState::INVALID_SQL_STATEMENT_NAME),
            ]
            .contains(&error.code()) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn typed_fields(names: Vec<Field>, types: Option<&Types>) -> Vec<Field> {
    let Some(types) = types.filter(|types| types.len() == names.len()) else {
        return names;
    };
    let field = |(name, data_type): &(String, Type)| Field {
        name: name.clone(),
        data_type: Some(data_type.name().into()),
        binary: *data_type == Type::BYTEA,
    };
    types.iter().map(field).collect()
}

fn typed_row(row: &mut Row, types: Option<&Types>) {
    let Some(types) = types.filter(|types| types.len() == row.len()) else {
        return;
    };
    for (value, (_, data_type)) in row.iter_mut().zip(types) {
        if let Value::Text(text) = value {
            *value = decode::decode(data_type, std::mem::take(text));
        }
    }
}

enum Event {
    Fields(Vec<Field>),
    Row(Row),
    Done(u64),
}

/// A script that was sent as it is. Every value comes back as text.
struct Events(Pin<Box<SimpleQueryStream>>);

impl Events {
    async fn send(client: &Client, script: &str) -> Result<Self, tokio_postgres::Error> {
        Ok(Self(Box::pin(client.simple_query_raw(script).await?)))
    }

    async fn next(&mut self) -> Result<Option<Event>, tokio_postgres::Error> {
        while let Some(message) = self.0.try_next().await? {
            return Ok(Some(match message {
                SimpleQueryMessage::RowDescription(columns) => {
                    let field = |column: &tokio_postgres::SimpleColumn| Field {
                        name: column.name().into(),
                        ..Field::default()
                    };
                    Event::Fields(columns.iter().map(field).collect())
                }
                SimpleQueryMessage::Row(row) => {
                    let values = (0..row.len()).map(|index| row.try_get(index).map(Value::from));
                    Event::Row(values.collect::<Result<_, _>>()?)
                }
                SimpleQueryMessage::CommandComplete(count) => Event::Done(count),
                _ => continue,
            }));
        }
        Ok(None)
    }
}

async fn collect(
    client: &Client,
    script: &str,
    statements: &[Statement],
    max_rows: Option<usize>,
) -> Result<Vec<QueryResult>, tokio_postgres::Error> {
    let mut results = Vec::new();
    let mut current = QueryResult::default();
    let mut events = Events::send(client, script).await?;
    while let Some(event) = events.next().await? {
        match event {
            Event::Fields(fields) => current.data.fields = fields,
            Event::Row(row) => {
                current.row_count += 1;
                if max_rows.is_none_or(|max| current.data.rows.len() < max) {
                    current.data.rows.push(row);
                }
            }
            Event::Done(count) => {
                let mut result = std::mem::take(&mut current);
                let statement = statements.get(results.len());
                let reads = statement.is_some_and(|statement| statement.kind.is_read_only());
                result.affected_rows = (!reads).then_some(count);
                if let Some(statement) = statement {
                    result.command = statement.command.clone();
                    result.text = statement.text.clone();
                }
                results.push(result);
            }
        }
    }
    Ok(results)
}

impl Server {
    async fn client(&self) -> Result<Object> {
        self.pool.get().await.map_err(connect_error)
    }

    async fn session(&self, tab: Option<TabId>) -> Result<Session> {
        Ok(match self.reserved.get(tab).await {
            Some(client) => Session::Tab(client),
            None => Session::Pool(self.client().await?),
        })
    }

    /// Waits for the work, or tells the server to stop it.
    async fn cancelable<T>(
        &self,
        client: &Client,
        cancel: &CancellationToken,
        work: impl Future<Output = Result<T, tokio_postgres::Error>>,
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
        let token = client.cancel_token();
        // The server ignores a request that arrives between two statements.
        for _ in 0..40 {
            let request = token.cancel_query(self.tls.clone());
            let _ = tokio::time::timeout(Duration::from_secs(5), request).await;
            if let Ok(result) = tokio::time::timeout(Duration::from_millis(250), &mut work).await {
                return result.map_err(|_| Error::Canceled);
            }
        }
        Err(Error::Canceled)
    }

    /// Gives a connection back to the pool in the state it was in.
    async fn finish(&self, session: Session, statements: &[Statement], canceled: bool) {
        let Session::Pool(client) = session else {
            return;
        };
        // A late request to cancel would stop the next query.
        if canceled {
            drop(Object::take(client));
            return;
        }
        let transaction = |statement: &Statement| statement.kind == Kind::Transaction;
        if statements.iter().any(transaction) && client.batch_execute("ROLLBACK").await.is_err() {
            drop(Object::take(client));
        }
    }

    async fn run(&self, script: &str, options: &QueryOptions) -> Result<Vec<QueryResult>> {
        let statements = statement::split(DIALECT, script);
        if statements.is_empty() {
            return Ok(Vec::new());
        }
        let session = self.session(options.tab).await?;
        let work = async {
            let types = only_types(&session, script, &statements).await?;
            let results = collect(&session, script, &statements, options.max_rows).await?;
            Ok((types, results))
        };
        let result = self.cancelable(&session, &options.cancel, work).await;
        let (types, mut results) = match result {
            Ok(done) => done,
            Err(error) => {
                // An error that is not from the database leaves the connection broken.
                let broken = !matches!(error, Error::Database { .. });
                self.finish(session, &statements, broken).await;
                return Err(error);
            }
        };
        if statements.len() > 1 {
            self.add_types(&session, &statements, &mut results).await;
        } else if let Some(result) = results.first_mut() {
            set_types(result, types.as_ref());
        }
        self.finish(session, &statements, false).await;
        Ok(results)
    }

    /// Finds the types of a script's results after it has run, because a
    /// statement can use a table that an earlier one creates.
    async fn add_types(
        &self,
        session: &Session,
        statements: &[Statement],
        results: &mut [QueryResult],
    ) {
        // An error here would end the transaction of a tab.
        let other = match session {
            Session::Tab(_) => self.client().await.ok(),
            Session::Pool(_) => None,
        };
        let client: &Client = match (session, &other) {
            (_, Some(other)) => other,
            (Session::Pool(client), None) => client,
            (Session::Tab(_), None) => return,
        };
        for (result, statement) in results.iter_mut().zip(statements) {
            if !result.data.fields.is_empty() {
                let types = prepare(client, &statement.text).await.ok();
                set_types(result, types.as_ref());
            }
        }
    }

    async fn run_in_transaction(
        &self,
        script: &str,
        tab: Option<TabId>,
    ) -> Result<Vec<QueryResult>> {
        let statements = statement::split(DIALECT, script);
        let session = self.session(tab).await?;
        let own = matches!(session, Session::Pool(_));
        if own {
            session.batch_execute("BEGIN").await.map_err(error)?;
        }
        let result = async {
            let types = only_types(&session, script, &statements).await?;
            let mut results = collect(&session, script, &statements, None).await?;
            if let (Some(types), Some(result)) = (types, results.first_mut()) {
                set_types(result, Some(&types));
            }
            Ok(results)
        };
        let mut results = result.await.map_err(error);
        if let Ok(results) = &mut results
            && statements.len() > 1
        {
            self.add_types(&session, &statements, results).await;
        }
        if own {
            let end = if results.is_ok() {
                "COMMIT"
            } else {
                "ROLLBACK"
            };
            let ended = session.batch_execute(end).await.map_err(error);
            if let Err(error) = ended {
                self.finish(session, &[], true).await;
                return results.and(Err(error));
            }
        }
        results
    }

    async fn stream(&self, script: &str, mut producer: Producer) {
        let statements = statement::split(DIALECT, script);
        let client = match self.client().await {
            // Out of the pool, because a stream can stay open for long.
            Ok(client) => Object::take(client),
            Err(error) => return producer.finish(Err(error)).await,
        };
        let stop = producer.stop.clone();
        let work = async {
            let mut types = vec![only_types(&client, script, &statements).await?];
            if statements.len() > 1 {
                types.clear();
                for statement in &statements {
                    types.push(prepare(&client, &statement.text).await.ok());
                }
            }
            let mut statement = 0;
            // The number of the statement whose rows are sent.
            let mut sent = None;
            let mut events = Events::send(&client, script).await?;
            while let Some(event) = events.next().await? {
                let types = types.get(statement).and_then(Option::as_ref);
                match event {
                    Event::Fields(fields) if sent.is_none() => {
                        sent = Some(statement);
                        producer.fields(typed_fields(fields, types));
                    }
                    Event::Row(mut row) if sent == Some(statement) => {
                        typed_row(&mut row, types);
                        producer.row(row).await;
                    }
                    Event::Done(_) => statement += 1,
                    _ => {}
                }
            }
            Ok(())
        };
        let result = self.cancelable(&client, &stop, work).await;
        producer.finish(result).await;
    }
}

fn set_types(result: &mut QueryResult, types: Option<&Types>) {
    let fields = std::mem::take(&mut result.data.fields);
    result.data.fields = typed_fields(fields, types);
    for row in &mut result.data.rows {
        typed_row(row, types);
    }
}

impl Postgres {
    pub async fn connect(connection: &SavedConnection, limits: &Limits) -> Result<Self> {
        let mut config = Config::new();
        config
            .application_name("Selisik")
            .connect_timeout(limits.connect_timeout)
            .port(connection.port.unwrap_or(5432))
            .ssl_mode(SslMode::Disable);
        if let Some(user) = filled(&connection.username) {
            config.user(user);
        }
        if let Some(password) = filled(&connection.password) {
            config.password(password);
        }
        if let Some(database) = filled(&connection.database) {
            config.dbname(database);
        }
        if connection.use_socket {
            #[cfg(unix)]
            config.host_path(filled(&connection.socket_path).unwrap_or("/var/run/postgresql"));
            #[cfg(not(unix))]
            return Err(Error::NotSupported);
        } else {
            config.host(filled(&connection.host).unwrap_or("localhost"));
            if connection.ssl {
                config.ssl_mode(SslMode::Require);
            }
        }
        let tls = MakeRustlsConnect::new(tls::config(connection)?);
        let pool = Pool::builder(Manager::new(config, tls.clone()))
            .max_size(limits.max_connections)
            .runtime(Runtime::Tokio1)
            .timeouts(Timeouts {
                create: Some(limits.connect_timeout),
                ..Timeouts::default()
            })
            .build()
            .map_err(Error::connect)?;
        let idle_timeout = limits.idle_timeout;
        let weak = pool.weak();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(idle_timeout).await;
                let Some(pool) = weak.upgrade() else { break };
                pool.retain(|_, metrics| metrics.last_used() < idle_timeout);
            }
        });
        let server = Server {
            pool,
            tls,
            reserved: Reserved::new(limits.max_reserved),
        };
        let mut postgres = Self {
            server: Arc::new(server),
            read_only: connection.read_only,
            schema: String::new(),
            version: String::new(),
            version_number: 0,
        };
        let rows = postgres
            .read(
                "SELECT version() AS version, current_schema() AS schema, \
                 current_setting('server_version_num') AS number",
            )
            .await?;
        if let Some(row) = crate::text::text_rows(&rows).next() {
            let version = row.text("version");
            postgres.version = version.split(" on ").next().unwrap_or_default().into();
            // There is none if the search path has no schema that exists.
            postgres.schema = row.filled("schema").unwrap_or_else(|| "public".into());
            postgres.version_number = row.number("number").unwrap_or(0);
        }
        Ok(postgres)
    }

    /// Runs one query on the catalog. Its values stay text.
    async fn read(&self, sql: &str) -> Result<Rows> {
        let client = self.server.client().await?;
        let results = collect(&client, sql, &[], None).await;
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

    async fn open_stream(&self, sql: &str, chunk: usize) -> Result<RowStream> {
        let (producer, pending) = stream::channel(chunk);
        let server = self.server.clone();
        let sql = sql.to_string();
        tokio::spawn(async move { server.stream(&sql, producer).await });
        pending.open().await
    }

    async fn release_tab(&self, tab: TabId) -> Result<()> {
        if let Some(client) = self.server.reserved.remove(tab).await {
            client.batch_execute("ROLLBACK").await.map_err(error)?;
        }
        Ok(())
    }
}
