use crate::driver::{Batch, Driver, Limits, QueryOptions, TabId, catalog};
use crate::sql::Dialect;
use crate::statement::{self, Statement};
use crate::stream::{self, Producer, RowStream};
use crate::text::{first_column, foreign_keys, text_rows};
use crate::{
    CancellationToken, Column, Direction, Error, Features, Field, ForeignKey, Index, IndexColumn,
    NameFilter, PrimaryKeyColumn, QueryResult, Result, Row, Rows, Table, TableKind,
    TableProperties, TableRef, Trigger, Value,
};
use async_trait::async_trait;
use rusqlite::backup::{Backup, StepResult};
use rusqlite::config::DbConfig;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, LoadExtensionGuard, OpenFlags};
use selisik_core::connection::{ConnectionKind, SavedConnection};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::mpsc;

const DIALECT: Dialect = Dialect::Sqlite;

pub(crate) struct Sqlite {
    source: Source,
    read_only: bool,
}

/// Where connections come from.
#[derive(Clone)]
enum Source {
    /// A new connection for each operation, so that they do not wait for each other.
    File {
        path: PathBuf,
        extensions: Vec<PathBuf>,
        read_only: bool,
    },
    /// The data is gone when the connection closes, so there is only one.
    Memory(Arc<Mutex<Connection>>),
}

impl Source {
    fn with<T>(&self, work: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        match self {
            Self::File {
                path,
                extensions,
                read_only,
            } => work(&mut open(path, extensions, *read_only)?),
            Self::Memory(connection) => {
                work(&mut connection.lock().unwrap_or_else(PoisonError::into_inner))
            }
        }
    }
}

fn open(path: &Path, extensions: &[PathBuf], read_only: bool) -> Result<Connection> {
    // Without `SQLITE_OPEN_URI`, so that a name is always the name of a file.
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(path, flags).map_err(error)?;
    prepare(&connection, extensions)?;
    if read_only {
        connection
            .pragma_update(None, "query_only", true)
            .map_err(error)?;
    }
    Ok(connection)
}

fn prepare(connection: &Connection, extensions: &[PathBuf]) -> Result<()> {
    // Double quotes are for names only. A wrong name would become text otherwise.
    for option in [
        DbConfig::SQLITE_DBCONFIG_DQS_DML,
        DbConfig::SQLITE_DBCONFIG_DQS_DDL,
    ] {
        connection.set_db_config(option, false).map_err(error)?;
    }
    for extension in extensions {
        load_extension(connection, extension)?;
    }
    Ok(())
}

#[allow(unsafe_code)]
fn load_extension(connection: &Connection, path: &Path) -> Result<()> {
    // SAFETY: an extension is native code that nothing can check. The caller
    // passes only those that the user chose and allowed in the settings.
    let loaded = unsafe {
        LoadExtensionGuard::new(connection)
            .and_then(|_guard| connection.load_extension(path, None::<&str>))
    };
    loaded.map_err(error)
}

fn error(error: rusqlite::Error) -> Error {
    let (message, code, position) = match error {
        rusqlite::Error::SqliteFailure(code, message) => {
            let message = message.unwrap_or_else(|| code.to_string());
            (message, Some(code.extended_code.to_string()), None)
        }
        rusqlite::Error::SqlInputError {
            error, msg, offset, ..
        } => {
            let code = error.extended_code.to_string();
            (msg, Some(code), u32::try_from(offset).ok())
        }
        error => (error.to_string(), None, None),
    };
    Error::Database {
        message,
        code,
        position,
    }
}

/// Points an error in a statement to its place in the whole script.
fn statement_error(script: &str, statement: &Statement, source: rusqlite::Error) -> Error {
    let mut error = error(source);
    if let Error::Database { position, .. } = &mut error {
        *position = position.and_then(|offset| {
            let before = script.get(..statement.range.start + offset as usize)?;
            u32::try_from(before.chars().count() + 1).ok()
        });
    }
    error
}

fn value(value: ValueRef) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(value) => Value::Int(value),
        ValueRef::Real(value) => Value::Float(value),
        ValueRef::Text(value) => Value::Text(String::from_utf8_lossy(value).into_owned()),
        ValueRef::Blob(value) => Value::Bytes(value.into()),
    }
}

fn is_binary(data_type: &str) -> bool {
    data_type.to_ascii_lowercase().contains("blob")
}

fn fields(statement: &rusqlite::Statement) -> Vec<Field> {
    let columns = statement.columns();
    let field = |column: rusqlite::Column| {
        let data_type = column.decl_type().map(str::to_string);
        Field {
            name: column.name().into(),
            binary: data_type.as_deref().is_some_and(is_binary),
            data_type,
        }
    };
    columns.map(field).collect()
}

/// Runs every statement in order. `row` gets the fields and rows of those that
/// return any, and stops the statement when it returns `false`.
fn run_script(
    connection: &Connection,
    script: &str,
    cancel: &CancellationToken,
    mut started: impl FnMut(&Statement, Option<Vec<Field>>),
    mut row: impl FnMut(Row) -> bool,
    mut finished: impl FnMut(Statement, u64),
) -> Result<()> {
    for item in statement::split(DIALECT, script) {
        if cancel.is_cancelled() {
            return Err(Error::Canceled);
        }
        let failed = |source| statement_error(script, &item, source);
        let changes = connection.total_changes();
        let mut statement = connection.prepare(&item.text).map_err(failed)?;
        let count = statement.column_count();
        started(&item, (count > 0).then(|| fields(&statement)));
        let mut rows = statement.raw_query();
        while let Some(found) = rows.next().map_err(failed)? {
            let values = (0..count).map(|index| Ok(value(found.get_ref(index)?)));
            let values = values.collect::<rusqlite::Result<Row>>().map_err(failed)?;
            if !row(values) {
                break;
            }
        }
        drop(rows);
        // Unlike `changes`, this does not keep the number of an earlier statement.
        let changed = connection.total_changes() != changes;
        drop(statement);
        finished(item, if changed { connection.changes() } else { 0 });
    }
    Ok(())
}

/// Stops what the connection does when the token is canceled.
fn cancelable<T>(
    connection: &mut Connection,
    cancel: &CancellationToken,
    work: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T> {
    let token = cancel.clone();
    connection
        .progress_handler(1000, Some(move || token.is_cancelled()))
        .map_err(error)?;
    let result = work(connection);
    connection
        .progress_handler(0, None::<fn() -> bool>)
        .map_err(error)?;
    match result {
        Err(_) if cancel.is_cancelled() => Err(Error::Canceled),
        result => result,
    }
}

fn run(
    connection: &Connection,
    script: &str,
    cancel: &CancellationToken,
    max_rows: Option<usize>,
) -> Result<Vec<QueryResult>> {
    let results = std::cell::RefCell::new(Vec::<QueryResult>::new());
    run_script(
        connection,
        script,
        cancel,
        |statement, fields| {
            results.borrow_mut().push(QueryResult {
                // Marks a statement that returns rows until it finishes.
                affected_rows: fields.is_none().then_some(0),
                data: Rows {
                    fields: fields.unwrap_or_default(),
                    rows: Vec::new(),
                },
                command: statement.command.clone(),
                ..QueryResult::default()
            });
        },
        |row| {
            if let Some(result) = results.borrow_mut().last_mut() {
                result.row_count += 1;
                if max_rows.is_none_or(|max| result.data.rows.len() < max) {
                    result.data.rows.push(row);
                }
            }
            true
        },
        |statement, changes| {
            if let Some(result) = results.borrow_mut().last_mut() {
                if result.affected_rows.is_some() || changes > 0 {
                    result.affected_rows = Some(changes);
                }
                result.text = statement.text;
            }
        },
    )?;
    Ok(results.into_inner())
}

/// Streams the rows of the first statement that returns any.
fn run_to(connection: &Connection, script: &str, producer: &mut Producer) -> Result<()> {
    let cancel = producer.stop.clone();
    let producer = std::cell::RefCell::new(producer);
    // 0 before the statement, 1 while it runs, 2 after it.
    let stage = std::cell::Cell::new(0);
    run_script(
        connection,
        script,
        &cancel,
        |_, fields| {
            if let (0, Some(fields)) = (stage.get(), fields) {
                stage.set(1);
                producer.borrow_mut().fields(fields);
            }
        },
        |row| stage.get() != 1 || producer.borrow_mut().blocking_row(row),
        |_, _| {
            if stage.get() == 1 {
                stage.set(2);
            }
        },
    )
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let result = tokio::task::spawn_blocking(work).await;
    result.unwrap_or_else(|failure| Err(Error::other(failure.to_string())))
}

impl Sqlite {
    pub async fn connect(connection: &SavedConnection, limits: &Limits) -> Result<Self> {
        let database = connection.database.clone().unwrap_or_default();
        let read_only = connection.read_only;
        let extensions = limits.sqlite_extensions.clone();
        let create = connection.options.get("createDatabaseFile");
        let create = create.and_then(serde_json::Value::as_bool) == Some(true);
        let source = blocking(move || {
            if database.is_empty() || database == ":memory:" {
                let connection = Connection::open_in_memory().map_err(error)?;
                prepare(&connection, &extensions)?;
                return Ok(Source::Memory(Arc::new(Mutex::new(connection))));
            }
            let path = PathBuf::from(database);
            // SQLite would create it, so a wrong path would open an empty database.
            if !create && !path.exists() {
                let path = path.display();
                return Err(Error::other(format!("Database file not found: {path}")));
            }
            let source = Source::File {
                path,
                extensions,
                read_only,
            };
            source.with(|connection| {
                let version = connection.query_row("PRAGMA schema_version", [], |_| Ok(()));
                version.map_err(error)
            })?;
            Ok(source)
        });
        Ok(Self {
            source: source.await?,
            read_only,
        })
    }

    async fn foreign_keys(&self, sql: String) -> Result<Vec<ForeignKey>> {
        Ok(foreign_keys(&catalog(self, &sql).await?))
    }

    async fn script(&self, name: &str, kind: &str) -> Result<String> {
        let sql = format!(
            "SELECT sql FROM sqlite_master WHERE type = '{kind}' AND name = {}",
            DIALECT.text(name)
        );
        let scripts = first_column(&catalog(self, &sql).await?);
        let missing = || Error::other(format!("No {kind} named {name}"));
        scripts.into_iter().next().ok_or_else(missing)
    }

    async fn list(&self, kind: &str, table_kind: TableKind) -> Result<Vec<Table>> {
        let sql = format!("SELECT name FROM sqlite_master WHERE type = '{kind}' ORDER BY name");
        let names = first_column(&catalog(self, &sql).await?);
        let table = |name: &String| Table::new(None, name, table_kind);
        Ok(names.iter().map(table).collect())
    }
}

#[async_trait]
impl Driver for Sqlite {
    fn kind(&self) -> ConnectionKind {
        ConnectionKind::Sqlite
    }

    fn dialect(&self) -> Option<Dialect> {
        Some(DIALECT)
    }

    fn read_only(&self) -> bool {
        self.read_only
    }

    fn version(&self) -> &str {
        rusqlite::version()
    }

    fn features(&self) -> Features {
        Features {
            properties: true,
            backups: true,
            restore: true,
            ..Features::default()
        }
    }

    async fn list_databases(&self, _filter: &NameFilter) -> Result<Vec<String>> {
        let rows = catalog(self, "PRAGMA database_list").await?;
        let file = |file: Option<String>| file.unwrap_or_else(|| ":memory:".into());
        Ok(text_rows(&rows)
            .map(|row| file(row.filled("file")))
            .collect())
    }

    async fn list_tables(&self, _filter: &NameFilter) -> Result<Vec<Table>> {
        self.list("table", TableKind::Table).await
    }

    async fn list_views(&self, _filter: &NameFilter) -> Result<Vec<Table>> {
        self.list("view", TableKind::View).await
    }

    async fn list_columns(&self, table: Option<&TableRef>) -> Result<Vec<Column>> {
        let sql = match table {
            Some(table) => {
                let name = DIALECT.text(&table.name);
                format!("SELECT {name} AS table_name, * FROM pragma_table_xinfo({name})")
            }
            None => "SELECT m.name AS table_name, p.* FROM sqlite_master m \
                     JOIN pragma_table_xinfo(m.name) p WHERE m.type IN ('table', 'view') \
                     ORDER BY m.type, m.name, p.cid"
                .into(),
        };
        let rows = catalog(self, &sql).await?;
        let columns = text_rows(&rows).map(|row| {
            let default = row.get("dflt_value").filter(|default| default != "NULL");
            let data_type = row.text("type");
            Column {
                table: row.text("table_name"),
                name: row.text("name"),
                nullable: !row.flag("notnull"),
                has_default: default.is_some(),
                default,
                position: row.number::<u32>("cid").unwrap_or(0) + 1,
                // 1 is a hidden column of a virtual table.
                generated: matches!(row.number("hidden"), Some(2 | 3)),
                binary: is_binary(&data_type),
                data_type,
                ..Column::default()
            }
        });
        Ok(columns.collect())
    }

    async fn list_indexes(&self, table: &TableRef) -> Result<Vec<Index>> {
        let sql = format!(
            "SELECT l.seq AS id, l.name AS name, l.\"unique\" AS is_unique, l.origin AS origin, \
             x.name AS column_name, x.\"desc\" AS is_descending \
             FROM pragma_index_list({}) l LEFT JOIN pragma_index_xinfo(l.name) x ON x.key = 1 \
             ORDER BY l.seq, x.seqno",
            DIALECT.text(&table.name)
        );
        let rows = catalog(self, &sql).await?;
        let mut indexes: Vec<Index> = Vec::new();
        for row in text_rows(&rows) {
            let id = row.text("id");
            if indexes.last().is_none_or(|index| index.id != id) {
                indexes.push(Index {
                    id,
                    name: row.text("name"),
                    columns: Vec::new(),
                    unique: row.flag("is_unique"),
                    primary: row.text("origin") == "pk",
                    nulls_not_distinct: false,
                });
            }
            // An expression has no name.
            if let (Some(index), Some(name)) = (indexes.last_mut(), row.get("column_name")) {
                let descending = row.flag("is_descending");
                index.columns.push(IndexColumn {
                    name,
                    direction: if descending {
                        Direction::Desc
                    } else {
                        Direction::Asc
                    },
                    prefix: None,
                });
            }
        }
        Ok(indexes)
    }

    async fn list_triggers(&self, table: &TableRef) -> Result<Vec<Trigger>> {
        let sql = format!(
            "SELECT name, sql FROM sqlite_master WHERE type = 'trigger' AND tbl_name = {}",
            DIALECT.text(&table.name)
        );
        let rows = catalog(self, &sql).await?;
        let trigger = |row: crate::text::TextRow| Trigger {
            name: row.text("name"),
            sql: row.get("sql"),
            ..Trigger::default()
        };
        Ok(text_rows(&rows).map(trigger).collect())
    }

    async fn primary_keys(&self, table: &TableRef) -> Result<Vec<PrimaryKeyColumn>> {
        let sql = format!(
            "SELECT name, pk FROM pragma_table_xinfo({}) WHERE pk > 0 ORDER BY pk",
            DIALECT.text(&table.name)
        );
        let rows = catalog(self, &sql).await?;
        let key = |row: crate::text::TextRow| PrimaryKeyColumn {
            name: row.text("name"),
            position: row.number("pk").unwrap_or(0),
        };
        Ok(text_rows(&rows).map(key).collect())
    }

    // Foreign keys have no names here: `id` numbers those of a table.
    async fn outgoing_keys(&self, table: &TableRef) -> Result<Vec<ForeignKey>> {
        let name = DIALECT.text(&table.name);
        self.foreign_keys(format!(
            "SELECT {name} AS from_table, p.id AS constraint_name, p.\"from\" AS from_column, \
             p.\"table\" AS to_table, p.\"to\" AS to_column, p.on_update AS on_update, \
             p.on_delete AS on_delete FROM pragma_foreign_key_list({name}) p ORDER BY p.id, p.seq"
        ))
        .await
    }

    async fn incoming_keys(&self, table: &TableRef) -> Result<Vec<ForeignKey>> {
        self.foreign_keys(format!(
            "SELECT m.name AS from_table, p.id AS constraint_name, p.\"from\" AS from_column, \
             p.\"table\" AS to_table, p.\"to\" AS to_column, p.on_update AS on_update, \
             p.on_delete AS on_delete FROM sqlite_master m \
             JOIN pragma_foreign_key_list(m.name) p \
             WHERE m.type = 'table' AND p.\"table\" = {} COLLATE NOCASE \
             ORDER BY m.name, p.id, p.seq",
            DIALECT.text(&table.name)
        ))
        .await
    }

    async fn table_properties(&self, table: &TableRef) -> Result<TableProperties> {
        let (size, indexes, triggers, relations) = tokio::try_join!(
            self.table_length(table),
            self.list_indexes(table),
            self.list_triggers(table),
            self.outgoing_keys(table),
        )?;
        Ok(TableProperties {
            size,
            indexes,
            triggers,
            relations,
            ..TableProperties::default()
        })
    }

    async fn table_script(&self, table: &TableRef) -> Result<String> {
        self.script(&table.name, "table").await
    }

    async fn view_script(&self, view: &TableRef, _kind: TableKind) -> Result<String> {
        self.script(&view.name, "view").await
    }

    async fn run(&self, sql: &str, options: &QueryOptions) -> Result<Vec<QueryResult>> {
        let source = self.source.clone();
        let sql = sql.to_string();
        let max_rows = options.max_rows;
        // Also stops when nobody waits for the result any more.
        let cancel = options.cancel.child_token();
        let _stop = cancel.clone().drop_guard();
        blocking(move || {
            source.with(|connection| {
                let result = cancelable(connection, &cancel, |open| {
                    run(open, &sql, &cancel, max_rows)
                });
                // The shared connection must not stay in a transaction.
                if !connection.is_autocommit() {
                    connection.execute_batch("ROLLBACK").map_err(error)?;
                }
                result
            })
        })
        .await
    }

    async fn run_in_transaction(&self, sql: &str, _tab: Option<TabId>) -> Result<Vec<QueryResult>> {
        let source = self.source.clone();
        let sql = sql.to_string();
        blocking(move || {
            source.with(|connection| {
                let transaction = connection.unchecked_transaction().map_err(error)?;
                // Dropping the transaction rolls it back.
                let results = run(&transaction, &sql, &CancellationToken::new(), None)?;
                transaction.commit().map_err(error)?;
                Ok(results)
            })
        })
        .await
    }

    async fn run_batches(&self, mut batches: mpsc::Receiver<Batch>) -> Result<bool> {
        self.check_write()?;
        let source = self.source.clone();
        blocking(move || {
            source.with(|connection| {
                let transaction = connection.unchecked_transaction().map_err(error)?;
                while let Some(batch) = batches.blocking_recv() {
                    match batch {
                        Batch::Run(sql) => transaction.execute_batch(&sql).map_err(error)?,
                        Batch::Commit => {
                            transaction.commit().map_err(error)?;
                            return Ok(true);
                        }
                    }
                }
                Ok(false)
            })
        })
        .await
    }

    async fn restore_file(&self, file: &Path) -> Result<()> {
        self.check_write()?;
        let source = self.source.clone();
        let file = file.to_path_buf();
        blocking(move || {
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
            let from = Connection::open_with_flags(&file, flags).map_err(error)?;
            // A file that is not a database fails here, before anything changes.
            let check = from.query_row("PRAGMA quick_check(1)", [], |row| row.get::<_, String>(0));
            let check = check.map_err(error)?;
            if check != "ok" {
                return Err(Error::other(format!("The backup is damaged: {check}")));
            }
            source.with(|connection| {
                let backup = Backup::new(&from, connection).map_err(error)?;
                // In one step, so that others see the old or the new data.
                match backup.step(-1).map_err(error)? {
                    StepResult::Done => Ok(()),
                    _ => Err(Error::other("The database is in use".to_string())),
                }
            })
        })
        .await
    }

    async fn run_stream(&self, sql: &str, chunk: usize) -> Result<RowStream> {
        let (mut producer, pending) = stream::channel(chunk);
        let source = self.source.clone();
        let sql = sql.to_string();
        tokio::task::spawn_blocking(move || {
            if let Source::Memory(_) = &source {
                // Reads everything first. The connection is needed for other work
                // while the stream waits for its reader.
                let stop = producer.stop.clone();
                let results = source.with(|connection| {
                    cancelable(connection, &stop, |open| run(open, &sql, &stop, None))
                });
                let results = match results {
                    Ok(results) => results,
                    Err(error) => return producer.blocking_finish(Err(error)),
                };
                let mut results = results.into_iter();
                if let Some(result) = results.find(|result| !result.data.fields.is_empty()) {
                    producer.fields(result.data.fields);
                    let mut rows = result.data.rows.into_iter();
                    while rows.next().is_some_and(|row| producer.blocking_row(row)) {}
                }
                return producer.blocking_finish(Ok(()));
            }
            let result = source.with(|connection| {
                let stop = producer.stop.clone();
                cancelable(connection, &stop, |open| run_to(open, &sql, &mut producer))
            });
            producer.blocking_finish(result);
        });
        pending.open().await
    }

    /// Creates the file next to the open one.
    async fn create_database(&self, name: &str, _: &str, _: &str) -> Result<String> {
        self.check_write()?;
        let folder = match &self.source {
            Source::File { path, .. } => path.parent().map(Path::to_path_buf),
            Source::Memory(_) => None,
        };
        let path = folder.unwrap_or_default().join(format!("{name}.db"));
        blocking(move || {
            open(&path, &[], false)?;
            Ok(path.display().to_string())
        })
        .await
    }

    async fn truncate_all(&self, _schema: Option<&str>) -> Result<()> {
        self.check_write()?;
        let tables = self.list_tables(&NameFilter::default()).await?;
        let delete = |table: &Table| format!("DELETE FROM {};", DIALECT.quote(&table.name));
        // Foreign keys are checked at the end, so the order does not matter.
        let mut sql = "PRAGMA defer_foreign_keys = ON;".to_string();
        sql.extend(tables.iter().map(delete));
        self.run_in_transaction(&sql, None).await.map(drop)
    }
}
