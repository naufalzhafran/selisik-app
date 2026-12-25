use super::{DIALECT, Mysql};
use crate::driver::{Driver, QueryOptions, TabId};
use crate::sql::{Dialect, name_filter};
use crate::text::{TextRow, first_column, foreign_keys, text_rows};
use crate::{
    Column, Direction, Error, Features, Filter, ForeignKey, Index, IndexColumn, NameFilter,
    PrimaryKeyColumn, QueryResult, Result, Routine, RoutineKind, RoutineParam, RowStream, Rows,
    Table, TableKind, TableProperties, TableRef, Trigger,
};
use async_trait::async_trait;
use selisik_core::connection::ConnectionKind;
use std::collections::HashMap;

/// There is no schema between a database and its tables.
const FOREIGN_KEYS: &str = "
    SELECT cu.constraint_name AS constraint_name, cu.table_name AS from_table,
        cu.column_name AS from_column, cu.referenced_table_name AS to_table,
        cu.referenced_column_name AS to_column, rc.update_rule AS on_update,
        rc.delete_rule AS on_delete
    FROM information_schema.key_column_usage cu
    JOIN information_schema.referential_constraints rc
        ON cu.constraint_name = rc.constraint_name
        AND cu.constraint_schema = rc.constraint_schema
        AND cu.table_name = rc.table_name
    WHERE cu.table_schema = database()";

const BINARY_TYPES: [&str; 6] = [
    "binary",
    "varbinary",
    "tinyblob",
    "blob",
    "mediumblob",
    "longblob",
];

/// The values in `enum('a','b')`.
fn enum_values(column_type: &str) -> Option<Vec<String>> {
    let is_enum = column_type.get(..5)?.eq_ignore_ascii_case("enum(");
    let list = column_type
        .get(5..)?
        .strip_suffix(')')
        .filter(|_| is_enum)?;
    let mut values = Vec::new();
    let mut value: Option<String> = None;
    let mut chars = list.chars().peekable();
    while let Some(char) = chars.next() {
        match (&mut value, char) {
            (None, '\'') => value = Some(String::new()),
            (None, _) => {}
            (Some(text), '\'') if chars.peek() == Some(&'\'') => text.extend(chars.next()),
            (Some(_), '\'') => values.extend(value.take()),
            (Some(text), char) => text.push(char),
        }
    }
    Some(values)
}

/// MariaDB returns defaults as SQL. This returns them as MySQL does, which has
/// text without quotes, and expressions in parentheses to tell them apart.
fn mariadb_default(default: String) -> Option<String> {
    if default.eq_ignore_ascii_case("null") {
        return None;
    }
    let text = default
        .strip_prefix('\'')
        .and_then(|text| text.strip_suffix('\''));
    if let Some(text) = text {
        return Some(text.replace("''", "'"));
    }
    let lower = default.to_ascii_lowercase();
    let known = default.parse::<f64>().is_ok()
        || lower.starts_with("current_timestamp")
        || lower.starts_with("b'")
        || lower.starts_with('(');
    Some(if known {
        default
    } else {
        format!("({default})")
    })
}

impl Mysql {
    fn has_generated_columns(&self) -> bool {
        let first = if self.mariadb { (10, 2, 5) } else { (5, 7, 6) };
        self.version_number >= first
    }

    fn column(&self, row: TextRow) -> Column {
        let mut default = row.get("column_default");
        // Older versions of MariaDB do it like MySQL.
        if self.mariadb && self.version_number >= (10, 2, 7) {
            default = default.and_then(mariadb_default);
        }
        let extra = row.filled("extra");
        let has = |words: &[&str]| {
            let mut extra = extra.iter().flat_map(|extra| extra.split_whitespace());
            extra.any(|word| words.iter().any(|other| word.eq_ignore_ascii_case(other)))
        };
        let data_type = row.text("column_type");
        Column {
            schema: None,
            table: row.text("table_name"),
            name: row.text("column_name"),
            nullable: row.flag("is_nullable"),
            has_default: default.is_some() || has(&["auto_increment", "default_generated"]),
            default,
            comment: row.filled("column_comment"),
            position: row.number("ordinal_position").unwrap_or(0),
            generated: has(&["generated", "persistent", "virtual"]),
            generation_expression: row.filled("generation_expression"),
            character_set: row.filled("character_set_name"),
            collation: row.filled("collation_name"),
            is_array: false,
            enum_values: enum_values(&data_type),
            binary: BINARY_TYPES.contains(&row.text("data_type").to_ascii_lowercase().as_str()),
            data_type,
            extra,
        }
    }

    /// Reads the text of a `SHOW CREATE` statement.
    async fn show_create(&self, kind: &str, name: &str) -> Result<String> {
        let sql = format!("SHOW CREATE {kind} {}", DIALECT.quote(name));
        let rows = self.read(&sql).await?;
        let script = text_rows(&rows)
            .next()
            .and_then(|row| row.get(&format!("Create {kind}")));
        script.ok_or_else(|| Error::other(format!("No permission to read {name}")))
    }

    async fn show_names(&self, sql: &str, column: &str) -> Result<Vec<String>> {
        let rows = self.read(sql).await?;
        let mut names = text_rows(&rows)
            .map(|row| row.text(column))
            .collect::<Vec<_>>();
        names.sort();
        Ok(names)
    }

    async fn sizes(&self, table: &TableRef) -> Result<Rows> {
        let name = DIALECT.text(&table.name);
        self.read(&format!(
            "SELECT table_type, table_comment, data_length, index_length, table_rows
            FROM information_schema.tables
            WHERE table_schema = database() AND table_name = {name}"
        ))
        .await
    }
}

#[async_trait]
impl Driver for Mysql {
    fn kind(&self) -> ConnectionKind {
        self.kind
    }

    fn dialect(&self) -> Option<Dialect> {
        Some(DIALECT)
    }

    fn read_only(&self) -> bool {
        self.read_only
    }

    fn version(&self) -> &str {
        &self.version
    }

    fn features(&self) -> Features {
        Features {
            routines: true,
            comments: true,
            properties: true,
            backups: true,
            restore: true,
            transactions: true,
            ..Features::default()
        }
    }

    async fn list_databases(&self, filter: &NameFilter) -> Result<Vec<String>> {
        let filter = name_filter(DIALECT, "schema_name", filter);
        let filter = filter
            .map(|filter| format!("WHERE {filter}"))
            .unwrap_or_default();
        let sql = format!(
            "SELECT schema_name FROM information_schema.schemata {filter} ORDER BY schema_name"
        );
        Ok(first_column(&self.read(&sql).await?))
    }

    async fn list_tables(&self, _filter: &NameFilter) -> Result<Vec<Table>> {
        let sql = "SELECT table_name FROM information_schema.tables
            WHERE table_schema = database() AND table_type NOT LIKE '%VIEW%' ORDER BY table_name";
        let names = first_column(&self.read(sql).await?).into_iter();
        Ok(names
            .map(|name| Table::new(None, &name, TableKind::Table))
            .collect())
    }

    async fn list_views(&self, _filter: &NameFilter) -> Result<Vec<Table>> {
        let sql = "SELECT table_name FROM information_schema.views
            WHERE table_schema = database() ORDER BY table_name";
        let names = first_column(&self.read(sql).await?).into_iter();
        Ok(names
            .map(|name| Table::new(None, &name, TableKind::View))
            .collect())
    }

    async fn list_routines(&self, _filter: &NameFilter) -> Result<Vec<Routine>> {
        // Before 5.5 there is no table of parameters.
        let has_params = self.version_number >= (5, 5, 0);
        let details = match has_params {
            true => "data_type, character_maximum_length AS length",
            false => "NULL AS data_type, NULL AS length",
        };
        let routines = format!(
            "SELECT specific_name, routine_type, {details} FROM information_schema.routines
            WHERE routine_schema = database() ORDER BY specific_name"
        );
        let routines = self.read(&routines).await?;
        let mut params: HashMap<String, Vec<RoutineParam>> = HashMap::new();
        if has_params {
            // The row without a mode is the return value of a function.
            let sql = "SELECT specific_name, routine_type, parameter_name, data_type,
                    character_maximum_length AS length
                FROM information_schema.parameters
                WHERE specific_schema = database() AND parameter_mode IS NOT NULL
                ORDER BY specific_name, ordinal_position";
            for row in text_rows(&self.read(sql).await?) {
                let routine = row.text("routine_type") + &row.text("specific_name");
                params.entry(routine).or_default().push(RoutineParam {
                    name: row.text("parameter_name"),
                    data_type: row.text("data_type"),
                    length: row.number("length"),
                });
            }
        }
        let routine = |row: TextRow| {
            let name = row.text("specific_name");
            let kind = row.text("routine_type");
            let params = params.remove(&(kind.clone() + &name)).unwrap_or_default();
            Routine {
                id: name.clone(),
                schema: None,
                name,
                kind: match kind.as_str() {
                    "PROCEDURE" => RoutineKind::Procedure,
                    _ => RoutineKind::Function,
                },
                return_type: row.filled("data_type"),
                return_length: row.number("length"),
                params: has_params.then_some(params),
            }
        };
        Ok(text_rows(&routines).map(routine).collect())
    }

    async fn list_columns(&self, table: Option<&TableRef>) -> Result<Vec<Column>> {
        let expression = match self.has_generated_columns() {
            true => "generation_expression,",
            false => "",
        };
        let filter = table.map(|table| format!("AND table_name = {}", DIALECT.text(&table.name)));
        let sql = format!(
            "SELECT table_name, column_name, column_type, data_type, is_nullable, column_default,
                ordinal_position, column_comment, character_set_name, collation_name, {expression} extra
            FROM information_schema.columns
            WHERE table_schema = database() {} ORDER BY table_name, ordinal_position",
            filter.unwrap_or_default()
        );
        let rows = self.read(&sql).await?;
        Ok(text_rows(&rows).map(|row| self.column(row)).collect())
    }

    async fn list_indexes(&self, table: &TableRef) -> Result<Vec<Index>> {
        let sql = format!("SHOW INDEX FROM {}", DIALECT.quote(&table.name));
        let rows = self.read(&sql).await?;
        let mut indexes: Vec<Index> = Vec::new();
        for row in text_rows(&rows) {
            let name = row.text("Key_name");
            let column = IndexColumn {
                // An index on an expression has no column.
                name: row
                    .get("Column_name")
                    .unwrap_or_else(|| row.text("Expression")),
                direction: match row.text("Collation").as_str() {
                    "D" => Direction::Desc,
                    _ => Direction::Asc,
                },
                prefix: row.number("Sub_part"),
            };
            if let Some(index) = indexes.iter_mut().find(|index| index.name == name) {
                index.columns.push(column);
                continue;
            }
            indexes.push(Index {
                id: indexes.len().to_string(),
                primary: name == "PRIMARY",
                name,
                columns: vec![column],
                unique: row.text("Non_unique") == "0",
                nulls_not_distinct: false,
            });
        }
        Ok(indexes)
    }

    async fn list_triggers(&self, table: &TableRef) -> Result<Vec<Trigger>> {
        let sql = format!(
            "SELECT trigger_name, action_timing, event_manipulation, action_statement, action_condition
            FROM information_schema.triggers
            WHERE event_object_schema = database() AND event_object_table = {}",
            DIALECT.text(&table.name)
        );
        let rows = self.read(&sql).await?;
        let trigger = |row: TextRow| Trigger {
            name: row.text("trigger_name"),
            timing: row.get("action_timing"),
            manipulation: row.get("event_manipulation"),
            action: row.get("action_statement"),
            condition: row.get("action_condition"),
            sql: None,
        };
        Ok(text_rows(&rows).map(trigger).collect())
    }

    async fn primary_keys(&self, table: &TableRef) -> Result<Vec<PrimaryKeyColumn>> {
        let table = DIALECT.quote(&table.name);
        let sql = format!("SHOW KEYS FROM {table} WHERE Key_name = 'PRIMARY'");
        let rows = self.read(&sql).await?;
        let key = |row: TextRow| PrimaryKeyColumn {
            name: row.text("Column_name"),
            position: row.number("Seq_in_index").unwrap_or(0),
        };
        Ok(text_rows(&rows).map(key).collect())
    }

    async fn outgoing_keys(&self, table: &TableRef) -> Result<Vec<ForeignKey>> {
        let sql = format!(
            "{FOREIGN_KEYS} AND cu.table_name = {} AND cu.referenced_table_name IS NOT NULL
            ORDER BY cu.constraint_name, cu.ordinal_position",
            DIALECT.text(&table.name)
        );
        Ok(foreign_keys(&self.read(&sql).await?))
    }

    async fn incoming_keys(&self, table: &TableRef) -> Result<Vec<ForeignKey>> {
        let sql = format!(
            "{FOREIGN_KEYS} AND cu.referenced_table_name = {}
            ORDER BY cu.constraint_name, cu.table_name, cu.ordinal_position",
            DIALECT.text(&table.name)
        );
        Ok(foreign_keys(&self.read(&sql).await?))
    }

    async fn table_properties(&self, table: &TableRef) -> Result<TableProperties> {
        let (sizes, relations, triggers, indexes) = tokio::try_join!(
            self.sizes(table),
            self.outgoing_keys(table),
            self.list_triggers(table),
            self.list_indexes(table),
        )?;
        let row = text_rows(&sizes).next();
        let number = |column| row.and_then(|row| row.number(column)).unwrap_or(0);
        Ok(TableProperties {
            description: row.and_then(|row| row.filled("table_comment")),
            size: number("data_length"),
            index_size: number("index_length"),
            indexes,
            relations,
            triggers,
            ..TableProperties::default()
        })
    }

    async fn table_length(&self, table: &TableRef) -> Result<u64> {
        let sizes = self.sizes(table).await?;
        let row = text_rows(&sizes).next();
        let row = row.filter(|row| row.text("table_type") == "BASE TABLE");
        match row.and_then(|row| row.number("table_rows")) {
            Some(rows) => Ok(rows),
            None => self.count(table, &Filter::default()).await,
        }
    }

    async fn table_script(&self, table: &TableRef) -> Result<String> {
        self.show_create("Table", &table.name).await
    }

    async fn view_script(&self, view: &TableRef, _kind: TableKind) -> Result<String> {
        self.show_create("View", &view.name).await
    }

    async fn routine_script(&self, routine: &Routine) -> Result<String> {
        let kind = match routine.kind {
            RoutineKind::Procedure => "Procedure",
            _ => "Function",
        };
        self.show_create(kind, &routine.name).await
    }

    async fn list_charsets(&self) -> Result<Vec<String>> {
        self.show_names("SHOW CHARACTER SET", "Charset").await
    }

    async fn default_charset(&self) -> Result<Option<String>> {
        let rows = self.read("SELECT @@character_set_server").await?;
        Ok(first_column(&rows).pop())
    }

    async fn list_collations(&self, charset: &str) -> Result<Vec<String>> {
        let sql = format!("SHOW COLLATION WHERE Charset = {}", DIALECT.text(charset));
        self.show_names(&sql, "Collation").await
    }

    async fn run(&self, sql: &str, options: &QueryOptions) -> Result<Vec<QueryResult>> {
        self.run_script(sql, options).await
    }

    async fn run_in_transaction(&self, sql: &str, tab: Option<TabId>) -> Result<Vec<QueryResult>> {
        self.run_atomic(sql, tab).await
    }

    async fn run_stream(&self, sql: &str, chunk: usize) -> Result<RowStream> {
        self.open_stream(sql, chunk).await
    }

    async fn reserve(&self, tab: TabId) -> Result<()> {
        self.server.reserved.add(tab, self.server.open()).await
    }

    async fn release(&self, tab: TabId) -> Result<()> {
        self.release_tab(tab).await
    }

    async fn has_reserved(&self, tab: TabId) -> bool {
        self.server.reserved.has(tab)
    }

    async fn create_database(&self, name: &str, charset: &str, collation: &str) -> Result<String> {
        self.check_write()?;
        let mut sql = format!("CREATE DATABASE {}", DIALECT.quote(name));
        for (option, value) in [("CHARACTER SET", charset), ("COLLATE", collation)] {
            if !value.is_empty() {
                sql.push_str(&format!(" {option} {}", DIALECT.quote(value)));
            }
        }
        self.run_script(&sql, &QueryOptions::default()).await?;
        Ok(name.into())
    }

    async fn set_description(&self, table: &TableRef, description: &str) -> Result<()> {
        self.check_write()?;
        let (table, comment) = (DIALECT.quote(&table.name), DIALECT.text(description));
        self.read(&format!("ALTER TABLE {table} COMMENT = {comment}"))
            .await
            .map(drop)
    }

    async fn truncate_all(&self, _schema: Option<&str>) -> Result<()> {
        self.check_write()?;
        let tables = self.list_tables(&NameFilter::default()).await?;
        let truncate = |table: &Table| format!("TRUNCATE TABLE {};", DIALECT.quote(&table.name));
        let truncates = tables.iter().map(truncate).collect::<String>();
        self.run_apart(&format!("SET FOREIGN_KEY_CHECKS = 0; {truncates}"))
            .await
    }

    async fn disconnect(&self) {
        self.server.reserved.clear();
        self.server.permits.close();
        let _ = self.server.pool.clone().disconnect().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_enum_values() {
        let values = enum_values("enum('a','it''s','x,y','')").unwrap();
        assert_eq!(values, ["a", "it's", "x,y", ""]);
        assert_eq!(enum_values("set('a')"), None);
        assert_eq!(enum_values("int"), None);
    }

    #[test]
    fn reads_mariadb_defaults() {
        let read = |default: &str| mariadb_default(default.into());
        assert_eq!(read("NULL"), None);
        assert_eq!(read("'it''s'").unwrap(), "it's");
        assert_eq!(read("'NULL'").unwrap(), "NULL");
        assert_eq!(read("1.50").unwrap(), "1.50");
        assert_eq!(read("current_timestamp()").unwrap(), "current_timestamp()");
        assert_eq!(read("uuid()").unwrap(), "(uuid())");
    }
}
