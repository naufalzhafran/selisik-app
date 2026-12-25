use crate::sql::{self, Dialect};
use crate::statement;
use crate::{
    AlterIndexes, AlterPartitions, AlterRelations, AlterTable, CancellationToken, Changes, Column,
    Element, Error, Features, Filter, ForeignKey, Index, Insert, NameFilter, NewColumn, Partition,
    PrimaryKeyColumn, QueryResult, Result, Routine, RowData, RowStream, Rows, Table, TableKind,
    TableProperties, TableQuery, TableRef, Trigger, Value, mysql, postgres, redis, sqlite, text,
};
use async_trait::async_trait;
use selisik_core::connection::{ConnectionKind, SavedConnection};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::mpsc;

/// Tells tabs apart. A tab can have a connection of its own for a transaction.
pub type TabId = u64;

/// A part of a long script that is applied as a whole or not at all.
#[derive(Clone, Debug, PartialEq)]
pub enum Batch {
    Run(String),
    /// The end. Without it nothing is kept.
    Commit,
}

/// Settings for all connections.
#[derive(Clone, Debug)]
pub struct Limits {
    pub max_connections: usize,
    /// How many tabs can have a connection of their own.
    pub max_reserved: usize,
    pub connect_timeout: Duration,
    /// When a connection that is not in use is closed.
    pub idle_timeout: Duration,
    /// SQLite extensions to load. They run code, so this stays empty unless the
    /// user turned it on.
    pub sqlite_extensions: Vec<PathBuf>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_connections: 8,
            max_reserved: 2,
            connect_timeout: Duration::from_secs(15),
            idle_timeout: Duration::from_secs(20),
            sqlite_extensions: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct QueryOptions {
    /// Runs on the tab's own connection, if it has one.
    pub tab: Option<TabId>,
    /// Canceling it stops the query.
    pub cancel: CancellationToken,
    /// Only allows reading, even if the connection can write.
    pub read_only: bool,
    /// Keeps only the first rows of each result. The others are only counted.
    pub max_rows: Option<usize>,
}

/// Opens a connection. The driver must be used inside a Tokio runtime.
pub async fn connect(connection: &SavedConnection, limits: &Limits) -> Result<Arc<dyn Driver>> {
    Ok(match connection.kind {
        ConnectionKind::Sqlite => Arc::new(sqlite::Sqlite::connect(connection, limits).await?),
        ConnectionKind::Postgres => {
            Arc::new(postgres::Postgres::connect(connection, limits).await?)
        }
        ConnectionKind::Mysql | ConnectionKind::Mariadb => {
            Arc::new(mysql::Mysql::connect(connection, limits).await?)
        }
        ConnectionKind::Redis => Arc::new(redis::Redis::connect(connection, limits).await?),
    })
}

/// A connection to one database. What a database does not have returns an empty
/// list, and what it cannot do returns [`Error::NotSupported`].
#[async_trait]
pub trait Driver: Send + Sync {
    fn kind(&self) -> ConnectionKind;
    /// `None` if the database has no SQL.
    fn dialect(&self) -> Option<Dialect>;
    fn read_only(&self) -> bool;
    /// The version of the server, as it writes it.
    fn version(&self) -> &str;
    fn features(&self) -> Features;
    /// The schema of tables without one.
    fn default_schema(&self) -> Option<&str> {
        None
    }

    async fn list_databases(&self, filter: &NameFilter) -> Result<Vec<String>>;
    async fn list_schemas(&self, _filter: &NameFilter) -> Result<Vec<String>> {
        Ok(Vec::new())
    }
    /// Tables, without views. The filter is for schemas.
    async fn list_tables(&self, filter: &NameFilter) -> Result<Vec<Table>>;
    /// Views, with materialized ones.
    async fn list_views(&self, filter: &NameFilter) -> Result<Vec<Table>>;
    async fn list_routines(&self, _filter: &NameFilter) -> Result<Vec<Routine>> {
        Ok(Vec::new())
    }
    /// The columns of a table or view, or of all of them.
    async fn list_columns(&self, table: Option<&TableRef>) -> Result<Vec<Column>>;
    async fn list_indexes(&self, _table: &TableRef) -> Result<Vec<Index>> {
        Ok(Vec::new())
    }
    async fn list_triggers(&self, _table: &TableRef) -> Result<Vec<Trigger>> {
        Ok(Vec::new())
    }
    async fn list_partitions(&self, _table: &TableRef) -> Result<Vec<Partition>> {
        Ok(Vec::new())
    }
    async fn primary_keys(&self, table: &TableRef) -> Result<Vec<PrimaryKeyColumn>>;
    /// The table's own foreign keys.
    async fn outgoing_keys(&self, _table: &TableRef) -> Result<Vec<ForeignKey>> {
        Ok(Vec::new())
    }
    /// Foreign keys of other tables that point to the table.
    async fn incoming_keys(&self, _table: &TableRef) -> Result<Vec<ForeignKey>> {
        Ok(Vec::new())
    }
    async fn table_properties(&self, table: &TableRef) -> Result<TableProperties>;
    /// How many rows a table has. This can be an estimate.
    async fn table_length(&self, table: &TableRef) -> Result<u64> {
        self.count(table, &Filter::default()).await
    }

    /// The statement that creates the table.
    async fn table_script(&self, table: &TableRef) -> Result<String>;
    async fn view_script(&self, view: &TableRef, kind: TableKind) -> Result<String>;
    async fn routine_script(&self, _routine: &Routine) -> Result<String> {
        Err(Error::NotSupported)
    }

    async fn list_charsets(&self) -> Result<Vec<String>> {
        Ok(Vec::new())
    }
    async fn default_charset(&self) -> Result<Option<String>> {
        Ok(None)
    }
    async fn list_collations(&self, _charset: &str) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    /// Runs a script without looking at read-only mode. With `tab`, runs it on
    /// the connection of the tab, if it has one.
    #[doc(hidden)]
    async fn run(&self, sql: &str, options: &QueryOptions) -> Result<Vec<QueryResult>>;
    /// Runs a script that applies as a whole or not at all, except for what the
    /// database cannot undo. In a tab with a transaction it becomes part of it.
    #[doc(hidden)]
    async fn run_in_transaction(&self, sql: &str, tab: Option<TabId>) -> Result<Vec<QueryResult>>;
    /// Runs scripts as they come in, all in one transaction. Returns whether
    /// they were kept, which they are not if the last one is missing.
    async fn run_batches(&self, batches: mpsc::Receiver<Batch>) -> Result<bool> {
        self.check_write()?;
        // Counts down, far away from the numbers of tabs.
        static NEXT: AtomicU64 = AtomicU64::new(u64::MAX);
        let tab = NEXT.fetch_sub(1, Ordering::Relaxed);
        self.reserve(tab).await?;
        let result = run_batches(self, tab, batches).await;
        // Rolls back what was not committed.
        let released = self.release(tab).await;
        let kept = result?;
        released.map(|()| kept)
    }
    /// Replaces the whole database with the one in a file.
    async fn restore_file(&self, _file: &Path) -> Result<()> {
        Err(Error::NotSupported)
    }
    #[doc(hidden)]
    async fn run_stream(&self, sql: &str, chunk: usize) -> Result<RowStream>;

    /// Gives a tab a connection of its own, for a transaction.
    async fn reserve(&self, _tab: TabId) -> Result<()> {
        Err(Error::NotSupported)
    }
    /// Takes the connection back. An open transaction is rolled back.
    async fn release(&self, _tab: TabId) -> Result<()> {
        Ok(())
    }
    #[doc(hidden)]
    async fn has_reserved(&self, _tab: TabId) -> bool {
        false
    }

    /// Creates a database and returns its name.
    async fn create_database(&self, name: &str, charset: &str, collation: &str) -> Result<String>;
    async fn set_description(&self, _table: &TableRef, _description: &str) -> Result<()> {
        Err(Error::NotSupported)
    }
    /// Empties every table of a schema.
    async fn truncate_all(&self, _schema: Option<&str>) -> Result<()> {
        Err(Error::NotSupported)
    }

    async fn disconnect(&self) {}

    // What follows is the same for every SQL database.

    /// Refuses in read-only mode.
    fn check_write(&self) -> Result<()> {
        match self.read_only() {
            true => Err(Error::ReadOnly),
            false => Ok(()),
        }
    }

    /// Refuses a script that may write, if only reading is allowed.
    fn check_script(&self, script: &str, read_only: bool) -> Result<()> {
        if !read_only && !self.read_only() {
            return Ok(());
        }
        let statements = statement::split(self.sql()?, script);
        let reads = |statement: &statement::Statement| statement.kind.is_read_only();
        match statements.iter().all(reads) {
            true => Ok(()),
            false => Err(Error::ReadOnly),
        }
    }

    /// The SQL dialect, or an error if there is none.
    fn sql(&self) -> Result<Dialect> {
        self.dialect().ok_or(Error::NotSupported)
    }

    /// Adds the default schema to a name without one.
    fn resolve(&self, table: &TableRef) -> TableRef {
        let schema = table.schema.as_deref().or(self.default_schema());
        TableRef::new(
            schema.filter(|_| self.default_schema().is_some()),
            &table.name,
        )
    }

    /// Runs a script and returns a result for each statement.
    async fn query(&self, script: &str, options: &QueryOptions) -> Result<Vec<QueryResult>> {
        self.check_script(script, options.read_only)?;
        self.run(script, options).await
    }

    /// Runs one query and reads its rows in chunks.
    async fn stream(&self, sql: &str, chunk: usize) -> Result<RowStream> {
        self.check_script(sql, false)?;
        self.run_stream(sql, chunk).await
    }

    fn select_sql(&self, query: &TableQuery) -> Result<String> {
        let mut query = query.clone();
        query.table = self.resolve(&query.table);
        Ok(sql::select(self.sql()?, &query))
    }

    async fn select(&self, query: &TableQuery) -> Result<Rows> {
        let sql = self.select_sql(query)?;
        first(self.query(&sql, &QueryOptions::default()).await?)
    }

    async fn count(&self, table: &TableRef, filter: &Filter) -> Result<u64> {
        let sql = sql::count(self.sql()?, &self.resolve(table), filter);
        let rows = first(self.query(&sql, &QueryOptions::default()).await?)?;
        let total = text::text_rows(&rows).next();
        Ok(total.and_then(|row| row.number("total")).unwrap_or(0))
    }

    /// Reads the rows of a table in chunks, with their total number.
    async fn select_stream(&self, query: &TableQuery, chunk: usize) -> Result<RowStream> {
        let total = self.count(&query.table, &query.filter).await?;
        let mut stream = self.stream(&self.select_sql(query)?, chunk).await?;
        stream.total_rows = Some(total);
        Ok(stream)
    }

    /// Edits as SQL, to show to the user.
    async fn changes_sql(&self, changes: &Changes) -> Result<Option<String>> {
        let changes = typed_changes(self, changes).await?;
        Ok(sql::changes(self.sql()?, &changes))
    }

    /// Saves edits and returns the updated rows, one result for each update.
    async fn apply_changes(&self, changes: &Changes, tab: Option<TabId>) -> Result<Vec<Rows>> {
        self.check_write()?;
        let dialect = self.sql()?;
        let changes = typed_changes(self, changes).await?;
        let mut statements = Vec::new();
        statements.extend(
            changes
                .inserts
                .iter()
                .filter_map(|item| sql::insert(dialect, item)),
        );
        statements.extend(
            changes
                .updates
                .iter()
                .map(|item| sql::update(dialect, item)),
        );
        statements.extend(
            changes
                .updates
                .iter()
                .map(|item| sql::select_updated(dialect, item)),
        );
        statements.extend(
            changes
                .deletes
                .iter()
                .map(|item| sql::delete(dialect, item)),
        );
        let Some(script) = sql::script(statements) else {
            return Ok(Vec::new());
        };
        let results = self.run_in_transaction(&script, tab).await?;
        let rows = results
            .into_iter()
            .filter(|result| result.command == "SELECT");
        Ok(rows.map(|result| result.data).collect())
    }

    /// Rows as a statement. Their text is converted for the columns, which have
    /// to be those of the table.
    fn insert_sql(&self, rows: Insert, columns: &[Column]) -> Result<Option<String>> {
        let dialect = self.sql()?;
        let mut rows = rows;
        rows.table = self.resolve(&rows.table);
        for (name, value) in rows.rows.iter_mut().flat_map(RowData::iter_mut) {
            if let Some(column) = columns.iter().find(|column| column.name == *name) {
                typed_value(dialect, column, value);
            }
        }
        Ok(sql::insert(dialect, &rows))
    }

    async fn alter_table_sql(&self, spec: &AlterTable) -> Result<Option<String>> {
        let mut spec = spec.clone();
        spec.table = self.resolve(&spec.table);
        let changes = !spec.changes.is_empty() || spec.reorder.is_some();
        let existing = match self.dialect() {
            Some(Dialect::Mysql) if changes => self.list_columns(Some(&spec.table)).await?,
            _ => Vec::new(),
        };
        sql::alter_table(self.sql()?, &spec, &existing)
    }

    async fn alter_table(&self, spec: &AlterTable) -> Result<()> {
        let mut spec = spec.clone();
        // The order is about the columns after the other changes.
        let reorder = spec.reorder.take();
        apply(self, self.alter_table_sql(&spec).await?).await?;
        if reorder.is_some() {
            let spec = AlterTable {
                table: spec.table,
                reorder,
                ..AlterTable::default()
            };
            apply(self, self.alter_table_sql(&spec).await?).await?;
        }
        Ok(())
    }

    fn alter_indexes_sql(&self, spec: &AlterIndexes) -> Result<Option<String>> {
        let mut spec = spec.clone();
        spec.table = self.resolve(&spec.table);
        sql::alter_indexes(self.sql()?, &spec)
    }

    async fn alter_indexes(&self, spec: &AlterIndexes) -> Result<()> {
        apply(self, self.alter_indexes_sql(spec)?).await
    }

    fn alter_relations_sql(&self, spec: &AlterRelations) -> Result<Option<String>> {
        let mut spec = spec.clone();
        spec.table = self.resolve(&spec.table);
        for relation in &mut spec.adds {
            relation.to = self.resolve(&relation.to);
        }
        sql::alter_relations(self.sql()?, &spec)
    }

    async fn alter_relations(&self, spec: &AlterRelations) -> Result<()> {
        apply(self, self.alter_relations_sql(spec)?).await
    }

    fn alter_partitions_sql(&self, spec: &AlterPartitions) -> Result<Option<String>> {
        let mut spec = spec.clone();
        spec.table = self.resolve(&spec.table);
        sql::alter_partitions(self.sql()?, &spec)
    }

    async fn alter_partitions(&self, spec: &AlterPartitions) -> Result<()> {
        apply(self, self.alter_partitions_sql(spec)?).await
    }

    fn create_table_sql(&self, table: &TableRef, columns: &[NewColumn]) -> Result<String> {
        sql::create_table(self.sql()?, &self.resolve(table), columns)
    }

    async fn create_table(&self, table: &TableRef, columns: &[NewColumn]) -> Result<()> {
        apply(self, Some(self.create_table_sql(table, columns)?)).await
    }

    fn rename_sql(&self, name: &TableRef, element: Element, new_name: &str) -> Result<String> {
        let dialect = self.sql()?;
        let new = dialect.quote(new_name);
        let table = dialect.table(&self.resolve(name));
        let kind = element.sql();
        match (dialect, element) {
            (Dialect::Postgres, Element::Schema) => {
                let name = dialect.quote(&name.name);
                Ok(format!("ALTER SCHEMA {name} RENAME TO {new};"))
            }
            (Dialect::Postgres, Element::Table | Element::View | Element::MaterializedView)
            | (Dialect::Sqlite, Element::Table) => {
                Ok(format!("ALTER {kind} {table} RENAME TO {new};"))
            }
            (Dialect::Mysql, Element::Table | Element::View) => {
                Ok(format!("RENAME TABLE {table} TO {new};"))
            }
            _ => Err(Error::NotSupported),
        }
    }

    async fn rename(&self, name: &TableRef, element: Element, new_name: &str) -> Result<()> {
        apply(self, Some(self.rename_sql(name, element, new_name)?)).await
    }

    async fn drop_element(&self, name: &TableRef, element: Element) -> Result<()> {
        let dialect = self.sql()?;
        let name = match element {
            Element::Schema | Element::Database => dialect.quote(&name.name),
            _ => dialect.table(&self.resolve(name)),
        };
        self.check_write()?;
        // Not in a transaction, where a database cannot be dropped.
        let sql = format!("DROP {} {name}", element.sql());
        self.run(&sql, &QueryOptions::default()).await.map(drop)
    }

    fn truncate_sql(&self, table: &TableRef) -> Result<String> {
        let dialect = self.sql()?;
        let table = dialect.table(&self.resolve(table));
        Ok(match dialect {
            Dialect::Sqlite => format!("DELETE FROM {table}; VACUUM;"),
            Dialect::Postgres | Dialect::Mysql => format!("TRUNCATE TABLE {table}"),
        })
    }

    async fn truncate(&self, table: &TableRef) -> Result<()> {
        self.check_write()?;
        let sql = self.truncate_sql(table)?;
        self.run(&sql, &QueryOptions::default()).await.map(drop)
    }

    fn duplicate_sql(&self, table: &TableRef, new_name: &str) -> Result<String> {
        let dialect = self.sql()?;
        let table = self.resolve(table);
        let new = TableRef {
            name: new_name.into(),
            ..table.clone()
        };
        let (table, new) = (dialect.table(&table), dialect.table(&new));
        Ok(match dialect {
            Dialect::Mysql => {
                format!(
                    "CREATE TABLE {new} LIKE {table};\nINSERT INTO {new} SELECT * FROM {table};"
                )
            }
            Dialect::Postgres | Dialect::Sqlite => {
                format!("CREATE TABLE {new} AS SELECT * FROM {table};")
            }
        })
    }

    async fn duplicate(&self, table: &TableRef, new_name: &str) -> Result<()> {
        apply(self, Some(self.duplicate_sql(table, new_name)?)).await
    }

    /// Starts a transaction on the tab's own connection.
    async fn begin(&self, tab: TabId) -> Result<()> {
        control(self, tab, "BEGIN").await
    }

    async fn commit(&self, tab: TabId) -> Result<()> {
        control(self, tab, "COMMIT").await
    }

    async fn rollback(&self, tab: TabId) -> Result<()> {
        control(self, tab, "ROLLBACK").await
    }
}

async fn control<D: Driver + ?Sized>(driver: &D, tab: TabId, sql: &str) -> Result<()> {
    if !driver.has_reserved(tab).await {
        return Err(Error::NotReserved);
    }
    let options = QueryOptions {
        tab: Some(tab),
        ..QueryOptions::default()
    };
    driver.run(sql, &options).await.map(drop)
}

async fn apply<D: Driver + ?Sized>(driver: &D, sql: Option<String>) -> Result<()> {
    driver.check_write()?;
    match sql {
        Some(sql) => driver.run_in_transaction(&sql, None).await.map(drop),
        None => Ok(()),
    }
}

/// The rows of the first result.
pub(crate) fn first(results: Vec<QueryResult>) -> Result<Rows> {
    Ok(results.into_iter().next().unwrap_or_default().data)
}

/// Runs work to its end, even if nobody waits for it any more.
pub(crate) async fn detached<T: Send + 'static>(
    work: impl Future<Output = Result<T>> + Send + 'static,
) -> Result<T> {
    let result = tokio::spawn(work).await;
    result.unwrap_or_else(|failure| Err(Error::other(failure.to_string())))
}

/// Runs one query on the database's own tables.
pub(crate) async fn catalog<D: Driver + ?Sized>(driver: &D, sql: &str) -> Result<Rows> {
    first(driver.run(sql, &QueryOptions::default()).await?)
}

/// Turns values typed as text into the type of their column, where the database
/// does not do it.
async fn run_batches<D: Driver + ?Sized>(
    driver: &D,
    tab: TabId,
    mut batches: mpsc::Receiver<Batch>,
) -> Result<bool> {
    let options = QueryOptions {
        tab: Some(tab),
        ..QueryOptions::default()
    };
    driver.run("BEGIN", &options).await?;
    while let Some(batch) = batches.recv().await {
        match batch {
            Batch::Run(sql) => driver.run(&sql, &options).await.map(drop)?,
            Batch::Commit => {
                driver.run("COMMIT", &options).await?;
                return Ok(true);
            }
        }
    }
    Ok(false)
}

async fn typed_changes<D: Driver + ?Sized>(driver: &D, changes: &Changes) -> Result<Changes> {
    let mut changes = changes.clone();
    let dialect = driver.sql()?;
    let mut known: Vec<(TableRef, Vec<Column>)> = Vec::new();
    let inserts = changes.inserts.iter_mut().map(|item| &mut item.table);
    let updates = changes.updates.iter_mut().map(|item| &mut item.table);
    let deletes = changes.deletes.iter_mut().map(|item| &mut item.table);
    for table in inserts.chain(updates).chain(deletes) {
        *table = driver.resolve(table);
        let new = !known.iter().any(|(name, _)| name == table);
        if new && dialect != Dialect::Sqlite {
            let columns = driver.list_columns(Some(table)).await?;
            known.push((table.clone(), columns));
        }
    }
    let convert = |table: &TableRef, column: &str, value: &mut Value| {
        let columns = known.iter().find(|(name, _)| name == table);
        let column =
            columns.and_then(|(_, columns)| columns.iter().find(|item| item.name == column));
        if let Some(column) = column {
            typed_value(dialect, column, value);
        }
    };
    for insert in &mut changes.inserts {
        for (column, value) in insert.rows.iter_mut().flat_map(RowData::iter_mut) {
            convert(&insert.table, column, value);
        }
    }
    for update in &mut changes.updates {
        convert(&update.table, &update.column, &mut update.value);
        for (column, value) in &mut update.keys {
            convert(&update.table, column, value);
        }
    }
    for delete in &mut changes.deletes {
        for (column, value) in &mut delete.keys {
            convert(&delete.table, column, value);
        }
    }
    Ok(changes)
}

fn typed_value(dialect: Dialect, column: &Column, value: &mut Value) {
    let Value::Text(text) = &*value else {
        return;
    };
    let text = text.trim();
    let typed = match dialect {
        Dialect::Mysql if column.data_type.starts_with("bit") => {
            let bits = text
                .strip_prefix("b'")
                .and_then(|bits| bits.strip_suffix('\''));
            match bits {
                Some(bits) => u64::from_str_radix(bits, 2).ok(),
                None => text.parse().ok(),
            }
            .map(Value::UInt)
        }
        Dialect::Postgres if column.is_array && text.starts_with('[') => {
            let json = serde_json::from_str::<Vec<serde_json::Value>>(text).ok();
            json.map(|items| Value::Array(items.into_iter().map(from_json).collect()))
        }
        _ => None,
    };
    if let Some(typed) = typed {
        *value = typed;
    }
}

fn from_json(json: serde_json::Value) -> Value {
    match json {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(value) => Value::Bool(value),
        serde_json::Value::Number(value) => Value::Decimal(value.to_string()),
        serde_json::Value::String(value) => Value::Text(value),
        serde_json::Value::Array(items) => Value::Array(items.into_iter().map(from_json).collect()),
        object => Value::Json(object),
    }
}
