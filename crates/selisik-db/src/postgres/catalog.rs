use super::{DIALECT, Postgres};
use crate::driver::{Driver, QueryOptions, TabId};
use crate::sql::{Dialect, name_filter};
use crate::text::{first_column, foreign_keys, text_rows};
use crate::{
    Column, Direction, Error, Features, ForeignKey, Index, IndexColumn, NameFilter, Partition,
    PrimaryKeyColumn, QueryResult, Result, Routine, RoutineKind, RoutineParam, RowStream, Table,
    TableKind, TableProperties, TableRef, Trigger,
};
use async_trait::async_trait;
use selisik_core::connection::ConnectionKind;
use std::collections::HashMap;

const CHARSETS: [&str; 42] = [
    "BIG5",
    "EUC_CN",
    "EUC_JP",
    "EUC_JIS_2004",
    "EUC_KR",
    "EUC_TW",
    "GB18030",
    "GBK",
    "ISO_8859_5",
    "ISO_8859_6",
    "ISO_8859_7",
    "ISO_8859_8",
    "JOHAB",
    "KOI8R",
    "KOI8U",
    "LATIN1",
    "LATIN2",
    "LATIN3",
    "LATIN4",
    "LATIN5",
    "LATIN6",
    "LATIN7",
    "LATIN8",
    "LATIN9",
    "LATIN10",
    "MULE_INTERNAL",
    "SJIS",
    "SHIFT_JIS_2004",
    "SQL_ASCII",
    "UHC",
    "UTF8",
    "WIN866",
    "WIN874",
    "WIN1250",
    "WIN1251",
    "WIN1252",
    "WIN1253",
    "WIN1254",
    "WIN1255",
    "WIN1256",
    "WIN1257",
    "WIN1258",
];

const FOREIGN_KEYS: &str = "
    SELECT c.conname AS constraint_name, n.nspname AS from_schema, t.relname AS from_table,
        a.attname AS from_column, nf.nspname AS to_schema, tf.relname AS to_table,
        af.attname AS to_column,
        CASE c.confupdtype WHEN 'a' THEN 'NO ACTION' WHEN 'r' THEN 'RESTRICT'
            WHEN 'c' THEN 'CASCADE' WHEN 'n' THEN 'SET NULL' WHEN 'd' THEN 'SET DEFAULT'
        END AS on_update,
        CASE c.confdeltype WHEN 'a' THEN 'NO ACTION' WHEN 'r' THEN 'RESTRICT'
            WHEN 'c' THEN 'CASCADE' WHEN 'n' THEN 'SET NULL' WHEN 'd' THEN 'SET DEFAULT'
        END AS on_delete
    FROM pg_constraint c
    JOIN pg_class t ON c.conrelid = t.oid
    JOIN pg_namespace n ON t.relnamespace = n.oid
    JOIN generate_subscripts(c.conkey, 1) pos ON true
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = c.conkey[pos]
    JOIN pg_class tf ON c.confrelid = tf.oid
    JOIN pg_namespace nf ON tf.relnamespace = nf.oid
    JOIN pg_attribute af ON af.attrelid = tf.oid AND af.attnum = c.confkey[pos]";

fn and(filter: Option<String>) -> String {
    filter
        .map(|filter| format!("AND {filter}"))
        .unwrap_or_default()
}

impl Postgres {
    fn schema_of<'a>(&'a self, table: &'a TableRef) -> &'a str {
        table.schema.as_deref().unwrap_or(&self.schema)
    }

    /// The table as text, for a cast to `regclass`.
    fn quoted_name(&self, table: &TableRef) -> String {
        DIALECT.text(&DIALECT.table(&self.resolve(table)))
    }

    /// `column = name AND column = schema`, for one table.
    fn is_table(&self, schema: &str, name: &str, table: &TableRef) -> String {
        let schema_name = DIALECT.text(self.schema_of(table));
        format!(
            "{schema} = {schema_name} AND {name} = {}",
            DIALECT.text(&table.name)
        )
    }

    /// The values of enum types, by schema and name.
    async fn enum_values(&self) -> HashMap<(String, String), Vec<String>> {
        let sql = "SELECT n.nspname AS schema, t.typname AS name, e.enumlabel AS label
            FROM pg_enum e JOIN pg_type t ON t.oid = e.enumtypid
            JOIN pg_namespace n ON n.oid = t.typnamespace
            ORDER BY n.nspname, t.typname, e.enumsortorder";
        let mut values: HashMap<_, Vec<_>> = HashMap::new();
        match self.read(sql).await {
            Ok(rows) => {
                for row in text_rows(&rows) {
                    let key = (row.text("schema"), row.text("name"));
                    values.entry(key).or_default().push(row.text("label"));
                }
            }
            // The columns are still useful without the values.
            Err(error) => tracing::warn!("could not read enum values: {error}"),
        }
        values
    }

    /// `information_schema` does not have these.
    async fn materialized_columns(&self, table: Option<&TableRef>) -> Result<Vec<Column>> {
        let sql = format!(
            "SELECT s.nspname AS schema, t.relname AS name, a.attname AS column_name,
                format_type(a.atttypid, a.atttypmod) AS data_type, a.attnum AS position
            FROM pg_attribute a JOIN pg_class t ON a.attrelid = t.oid
            JOIN pg_namespace s ON t.relnamespace = s.oid
            WHERE a.attnum > 0 AND NOT a.attisdropped AND t.relkind = 'm' {}
            ORDER BY s.nspname, t.relname, a.attnum",
            and(table.map(|table| self.is_table("s.nspname", "t.relname", table)))
        );
        let rows = self.read(&sql).await?;
        let column = |row: crate::text::TextRow| {
            let data_type = row.text("data_type");
            Column {
                schema: row.get("schema"),
                table: row.text("name"),
                name: row.text("column_name"),
                nullable: true,
                position: row.number("position").unwrap_or(0),
                is_array: data_type.ends_with("[]"),
                binary: data_type == "bytea",
                data_type,
                ..Column::default()
            }
        };
        Ok(text_rows(&rows).map(column).collect())
    }

    async fn sizes(&self, table: &TableRef) -> Result<TableProperties> {
        let name = self.quoted_name(table);
        let rows = self
            .read(&format!(
                "SELECT pg_indexes_size({name}) AS index_size, pg_relation_size({name}) AS size,
                    obj_description({name}::regclass) AS description"
            ))
            .await?;
        let mut properties = TableProperties::default();
        if let Some(row) = text_rows(&rows).next() {
            properties.index_size = row.number("index_size").unwrap_or(0);
            properties.size = row.number("size").unwrap_or(0);
            properties.description = row.get("description");
        }
        Ok(properties)
    }

    async fn owner(&self, table: &TableRef) -> Result<Option<String>> {
        let filter = self.is_table("schemaname", "tablename", table);
        let sql = format!("SELECT tableowner FROM pg_catalog.pg_tables WHERE {filter}");
        Ok(first_column(&self.read(&sql).await?).into_iter().next())
    }

    async fn first_text(&self, sql: &str, missing: &str) -> Result<String> {
        let text = first_column(&self.read(sql).await?).into_iter().next();
        text.ok_or_else(|| Error::other(format!("{missing} not found")))
    }
}

#[async_trait]
impl Driver for Postgres {
    fn kind(&self) -> ConnectionKind {
        ConnectionKind::Postgres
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
        let partitions = self.version_number >= 100_000;
        Features {
            routines: true,
            comments: true,
            properties: true,
            partitions,
            edit_partitions: partitions,
            backups: true,
            backup_to_directory: true,
            restore: true,
            nulls_not_distinct: self.version_number >= 150_000,
            transactions: true,
            ilike: true,
        }
    }

    fn default_schema(&self) -> Option<&str> {
        Some(&self.schema)
    }

    async fn list_databases(&self, filter: &NameFilter) -> Result<Vec<String>> {
        let filter = and(name_filter(DIALECT, "datname", filter));
        let sql = format!(
            "SELECT datname FROM pg_database WHERE NOT datistemplate {filter} ORDER BY datname"
        );
        Ok(first_column(&self.read(&sql).await?))
    }

    async fn list_schemas(&self, filter: &NameFilter) -> Result<Vec<String>> {
        let filter = and(name_filter(DIALECT, "schema_name", filter));
        let sql = format!(
            "SELECT schema_name FROM information_schema.schemata WHERE true {filter} ORDER BY schema_name"
        );
        Ok(first_column(&self.read(&sql).await?))
    }

    async fn list_tables(&self, filter: &NameFilter) -> Result<Vec<Table>> {
        let filter = and(name_filter(DIALECT, "t.table_schema", filter));
        let sql = if self.version_number >= 100_000 {
            // A table that inherits from several others has a row for each of them.
            format!(
                "SELECT DISTINCT t.table_schema AS schema, t.table_name AS name,
                    c.relkind = 'p' AS partitioned, coalesce(p.relkind = 'p', false) AS is_partition
                FROM information_schema.tables t
                JOIN pg_namespace n ON n.nspname = t.table_schema
                JOIN pg_class c ON c.relname = t.table_name AND c.relnamespace = n.oid
                LEFT JOIN pg_inherits i ON c.oid = i.inhrelid
                LEFT JOIN pg_class p ON p.oid = i.inhparent
                WHERE t.table_type NOT LIKE '%VIEW%' {filter}
                ORDER BY 1, 2"
            )
        } else {
            format!(
                "SELECT t.table_schema AS schema, t.table_name AS name
                FROM information_schema.tables t
                WHERE t.table_type NOT LIKE '%VIEW%' {filter}
                ORDER BY 1, 2"
            )
        };
        let rows = self.read(&sql).await?;
        let table = |row: crate::text::TextRow| Table {
            schema: row.get("schema"),
            name: row.text("name"),
            kind: TableKind::Table,
            partitioned: row.flag("partitioned"),
            is_partition: row.flag("is_partition"),
        };
        Ok(text_rows(&rows).map(table).collect())
    }

    async fn list_views(&self, filter: &NameFilter) -> Result<Vec<Table>> {
        let views = and(name_filter(DIALECT, "table_schema", filter));
        let materialized = and(name_filter(DIALECT, "schemaname", filter));
        let sql = format!(
            "SELECT table_schema::text AS schema, table_name::text AS name, false AS materialized
            FROM information_schema.views WHERE true {views}
            UNION ALL
            SELECT schemaname::text, matviewname::text, true FROM pg_matviews WHERE true {materialized}
            ORDER BY 1, 2"
        );
        let rows = self.read(&sql).await?;
        let view = |row: crate::text::TextRow| {
            let kind = match row.flag("materialized") {
                true => TableKind::MaterializedView,
                false => TableKind::View,
            };
            Table::new(row.get("schema").as_deref(), &row.text("name"), kind)
        };
        Ok(text_rows(&rows).map(view).collect())
    }

    async fn list_routines(&self, filter: &NameFilter) -> Result<Vec<Routine>> {
        let filter = and(name_filter(DIALECT, "r.routine_schema", filter));
        let own = "r.routine_schema NOT IN ('sys', 'information_schema', 'pg_catalog', 'performance_schema')";
        let routines = format!(
            "SELECT r.specific_name, r.routine_schema, r.routine_name, r.routine_type, r.data_type,
                p.oid AS oid
            FROM information_schema.routines r
            LEFT JOIN pg_catalog.pg_proc p ON r.specific_name::text = p.proname || '_' || p.oid::text
            WHERE {own} {filter} ORDER BY r.routine_schema, r.routine_name"
        );
        let params = format!(
            "SELECT p.specific_name, p.parameter_name, p.character_maximum_length, p.data_type
            FROM information_schema.routines r
            JOIN information_schema.parameters p
                ON p.specific_schema = r.routine_schema AND p.specific_name = r.specific_name
            WHERE {own} {filter} AND p.parameter_mode = 'IN'
            ORDER BY p.specific_name, p.ordinal_position"
        );
        let (routines, params) = tokio::try_join!(self.read(&routines), self.read(&params))?;
        let mut by_routine: HashMap<String, Vec<RoutineParam>> = HashMap::new();
        for row in text_rows(&params) {
            let params = by_routine.entry(row.text("specific_name")).or_default();
            let unnamed = format!("arg{}", params.len() + 1);
            params.push(RoutineParam {
                name: row.filled("parameter_name").unwrap_or(unnamed),
                data_type: row.text("data_type"),
                length: row.number("character_maximum_length"),
            });
        }
        let routine = |row: crate::text::TextRow| {
            let name = row.text("specific_name");
            Routine {
                params: Some(by_routine.remove(&name).unwrap_or_default()),
                id: row.get("oid").unwrap_or(name),
                schema: row.get("routine_schema"),
                name: row.text("routine_name"),
                kind: match row.text("routine_type").as_str() {
                    "PROCEDURE" => RoutineKind::Procedure,
                    _ => RoutineKind::Function,
                },
                return_type: row.get("data_type"),
                return_length: None,
            }
        };
        Ok(text_rows(&routines).map(routine).collect())
    }

    async fn list_columns(&self, table: Option<&TableRef>) -> Result<Vec<Column>> {
        let generated = match self.version_number >= 120_000 {
            true => "is_generated = 'ALWAYS'",
            false => "false",
        };
        let sql = format!(
            "SELECT table_schema, table_name, column_name, is_nullable, {generated} AS generated,
                ordinal_position, column_default,
                CASE
                    WHEN character_maximum_length IS NOT NULL AND udt_name != 'text'
                        THEN udt_name || '(' || character_maximum_length || ')'
                    WHEN numeric_precision IS NOT NULL AND numeric_scale IS NOT NULL
                        THEN udt_name || '(' || numeric_precision || ',' || numeric_scale || ')'
                    WHEN numeric_precision IS NOT NULL
                        THEN udt_name || '(' || numeric_precision || ')'
                    WHEN datetime_precision IS NOT NULL AND udt_name != 'date'
                        THEN udt_name || '(' || datetime_precision || ')'
                    ELSE udt_name
                END AS data_type,
                udt_schema, data_type = 'ARRAY' AS is_array,
                col_description(format('%I.%I', table_schema, table_name)::regclass, ordinal_position::int)
                    AS comment
            FROM information_schema.columns
            WHERE true {}
            ORDER BY table_schema, table_name, ordinal_position",
            and(table.map(|table| self.is_table("table_schema", "table_name", table)))
        );
        let (rows, enums) = tokio::join!(self.read(&sql), self.enum_values());
        let rows = rows?;
        let columns = text_rows(&rows).map(|row| {
            let data_type = row.text("data_type");
            let default = row.get("column_default");
            Column {
                schema: row.get("table_schema"),
                table: row.text("table_name"),
                name: row.text("column_name"),
                nullable: row.flag("is_nullable"),
                has_default: default.is_some(),
                default,
                comment: row.filled("comment"),
                position: row.number("ordinal_position").unwrap_or(0),
                generated: row.flag("generated"),
                is_array: row.flag("is_array"),
                enum_values: enums
                    .get(&(row.text("udt_schema"), data_type.clone()))
                    .cloned(),
                binary: data_type == "bytea",
                data_type,
                ..Column::default()
            }
        });
        let mut columns = columns.collect::<Vec<_>>();
        if table.is_none() || columns.is_empty() {
            columns.extend(self.materialized_columns(table).await?);
        }
        Ok(columns)
    }

    async fn list_indexes(&self, table: &TableRef) -> Result<Vec<Index>> {
        let nulls = match self.features().nulls_not_distinct {
            true => "i.indnullsnotdistinct",
            false => "false",
        };
        let sql = format!(
            "SELECT i.indexrelid AS id, x.relname AS name, i.indisunique, i.indisprimary,
                {nulls} AS nulls_not_distinct,
                coalesce(a.attname, pg_get_indexdef(i.indexrelid, k.i, false)) AS column_name,
                i.indoption[k.i - 1] & 1 = 1 AS descending
            FROM pg_index i
            CROSS JOIN LATERAL (
                SELECT unnest(i.indkey), generate_subscripts(i.indkey, 1) + 1
            ) AS k(attnum, i)
            LEFT JOIN pg_attribute a ON i.indrelid = a.attrelid AND k.attnum = a.attnum
            JOIN pg_class x ON x.oid = i.indexrelid
            JOIN pg_class t ON t.oid = i.indrelid
            JOIN pg_namespace n ON n.oid = t.relnamespace
            WHERE {} ORDER BY i.indexrelid, k.i",
            self.is_table("n.nspname", "t.relname", table)
        );
        let rows = self.read(&sql).await?;
        let mut indexes: Vec<Index> = Vec::new();
        for row in text_rows(&rows) {
            let id = row.text("id");
            if indexes.last().is_none_or(|index| index.id != id) {
                indexes.push(Index {
                    id,
                    name: row.text("name"),
                    columns: Vec::new(),
                    unique: row.flag("indisunique"),
                    primary: row.flag("indisprimary"),
                    nulls_not_distinct: row.flag("nulls_not_distinct"),
                });
            }
            if let Some(index) = indexes.last_mut() {
                index.columns.push(IndexColumn {
                    name: row.text("column_name"),
                    direction: match row.flag("descending") {
                        true => Direction::Desc,
                        false => Direction::Asc,
                    },
                    prefix: None,
                });
            }
        }
        Ok(indexes)
    }

    async fn list_triggers(&self, table: &TableRef) -> Result<Vec<Trigger>> {
        let sql = format!(
            "SELECT trigger_name, action_timing, event_manipulation, action_statement, action_condition
            FROM information_schema.triggers WHERE {}",
            self.is_table("event_object_schema", "event_object_table", table)
        );
        let rows = self.read(&sql).await?;
        let trigger = |row: crate::text::TextRow| Trigger {
            name: row.text("trigger_name"),
            timing: row.get("action_timing"),
            manipulation: row.get("event_manipulation"),
            action: row.get("action_statement"),
            condition: row.get("action_condition"),
            sql: None,
        };
        Ok(text_rows(&rows).map(trigger).collect())
    }

    async fn list_partitions(&self, table: &TableRef) -> Result<Vec<Partition>> {
        if !self.features().partitions {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT pn.nspname AS schema, p.relname AS name,
                pg_get_expr(p.relpartbound, p.oid, true) AS expression
            FROM pg_class t JOIN pg_namespace n ON n.oid = t.relnamespace
            JOIN pg_inherits i ON i.inhparent = t.oid
            JOIN pg_class p ON p.oid = i.inhrelid
            JOIN pg_namespace pn ON pn.oid = p.relnamespace
            WHERE {} AND t.relkind = 'p' ORDER BY 1, 2",
            self.is_table("n.nspname", "t.relname", table)
        );
        let rows = self.read(&sql).await?;
        let partition = |row: crate::text::TextRow| Partition {
            schema: row.get("schema"),
            name: row.text("name"),
            expression: row.text("expression"),
        };
        Ok(text_rows(&rows).map(partition).collect())
    }

    async fn primary_keys(&self, table: &TableRef) -> Result<Vec<PrimaryKeyColumn>> {
        let sql = format!(
            "SELECT a.attname AS name, a.attnum AS position FROM pg_index i
            JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = ANY(i.indkey)
            WHERE i.indrelid = {}::regclass AND i.indisprimary ORDER BY a.attnum",
            self.quoted_name(table)
        );
        let rows = self.read(&sql).await?;
        let key = |row: crate::text::TextRow| PrimaryKeyColumn {
            name: row.text("name"),
            position: row.number("position").unwrap_or(0),
        };
        Ok(text_rows(&rows).map(key).collect())
    }

    async fn outgoing_keys(&self, table: &TableRef) -> Result<Vec<ForeignKey>> {
        let filter = self.is_table("n.nspname", "t.relname", table);
        let sql =
            format!("{FOREIGN_KEYS} WHERE c.contype = 'f' AND {filter} ORDER BY c.conname, pos");
        Ok(foreign_keys(&self.read(&sql).await?))
    }

    async fn incoming_keys(&self, table: &TableRef) -> Result<Vec<ForeignKey>> {
        let filter = self.is_table("nf.nspname", "tf.relname", table);
        let sql = format!(
            "{FOREIGN_KEYS} WHERE c.contype = 'f' AND {filter}
            ORDER BY n.nspname, t.relname, c.conname, pos"
        );
        Ok(foreign_keys(&self.read(&sql).await?))
    }

    /// Reads what the user may read, and tells what is missing.
    async fn table_properties(&self, table: &TableRef) -> Result<TableProperties> {
        let (sizes, indexes, relations, triggers, partitions, owner) = tokio::join!(
            self.sizes(table),
            self.list_indexes(table),
            self.outgoing_keys(table),
            self.list_triggers(table),
            self.list_partitions(table),
            self.owner(table),
        );
        let mut warnings = Vec::new();
        fn known<T: Default>(warnings: &mut Vec<String>, what: &str, result: Result<T>) -> T {
            result.unwrap_or_else(|error| {
                tracing::warn!("could not read the table's {what}: {error}");
                warnings.push(format!(
                    "Unable to retrieve table {what} due to insufficient permissions"
                ));
                T::default()
            })
        }
        let sizes = known(&mut warnings, "size and description", sizes);
        Ok(TableProperties {
            indexes: known(&mut warnings, "indexes", indexes),
            relations: known(&mut warnings, "relations", relations),
            triggers: known(&mut warnings, "triggers", triggers),
            partitions: known(&mut warnings, "partitions", partitions),
            owner: known(&mut warnings, "owner", owner),
            warnings,
            ..sizes
        })
    }

    async fn table_script(&self, table: &TableRef) -> Result<String> {
        let identity = match self.version_number >= 100_000 {
            true => {
                "CASE a.attidentity WHEN 'a' THEN ' GENERATED ALWAYS AS IDENTITY'
                    WHEN 'd' THEN ' GENERATED BY DEFAULT AS IDENTITY' ELSE '' END"
            }
            false => "''::text",
        };
        let generated = match self.version_number >= 120_000 {
            true => "a.attgenerated::text",
            false => "''::text",
        };
        let sql = format!(
            "SELECT 'CREATE TABLE ' || quote_ident(t.schema) || '.' || quote_ident(t.name) || E' (\\n'
                || string_agg(t.line, E',\\n' ORDER BY t.position) || E'\\n);\\n'
                || coalesce((
                    SELECT E'\\nALTER TABLE ' || quote_ident(t.schema) || '.' || quote_ident(t.name)
                        || ' ADD CONSTRAINT ' || quote_ident(c.conname) || ' ' || pg_get_constraintdef(c.oid)
                    FROM pg_constraint c WHERE c.conrelid = t.oid AND c.contype = 'p'
                ), '') AS script
            FROM (
                SELECT oid, schema, name, position, '  ' || quote_ident(column_name) || ' '
                    || CASE WHEN serial AND type = 'integer' THEN 'serial'
                        WHEN serial AND type = 'smallint' THEN 'smallserial'
                        WHEN serial AND type = 'bigint' THEN 'bigserial'
                        ELSE type END
                    || not_null
                    || CASE WHEN default_value IS NULL THEN ''
                        WHEN serial AND type IN ('integer', 'smallint', 'bigint') THEN ''
                        WHEN generated = 's' THEN ' GENERATED ALWAYS AS (' || default_value || ') STORED'
                        WHEN generated = 'v' THEN ' GENERATED ALWAYS AS (' || default_value || ')'
                        ELSE ' DEFAULT ' || default_value END
                    || identity AS line
                FROM (
                    SELECT c.oid, n.nspname AS schema, c.relname AS name, a.attnum AS position,
                        a.attname AS column_name, format_type(a.atttypid, a.atttypmod) AS type,
                        CASE WHEN a.attnotnull THEN ' NOT NULL' ELSE ' NULL' END AS not_null,
                        pg_get_expr(d.adbin, d.adrelid) AS default_value,
                        coalesce(pg_get_expr(d.adbin, d.adrelid) LIKE 'nextval(%_seq%', false) AS serial,
                        {generated} AS generated, {identity} AS identity
                    FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
                    JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
                    LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
                    WHERE {}
                ) AS columns
            ) AS t GROUP BY t.oid, t.schema, t.name",
            self.is_table("n.nspname", "c.relname", table)
        );
        self.first_text(&sql, "Table").await
    }

    async fn view_script(&self, view: &TableRef, kind: TableKind) -> Result<String> {
        let sql = format!(
            "SELECT pg_get_viewdef({}::regclass, true)",
            self.quoted_name(view)
        );
        let definition = self.first_text(&sql, "View").await?;
        let name = DIALECT.table(&self.resolve(view));
        // `OR REPLACE` does not exist for materialized views.
        let create = match kind {
            TableKind::MaterializedView => "CREATE MATERIALIZED VIEW",
            _ => "CREATE OR REPLACE VIEW",
        };
        Ok(format!("{create} {name} AS\n{definition}"))
    }

    async fn routine_script(&self, routine: &Routine) -> Result<String> {
        let filter = match routine.id.parse::<u32>() {
            Ok(oid) => format!("p.oid = {oid}"),
            Err(_) => {
                let name = TableRef::new(routine.schema.as_deref(), &routine.name);
                self.is_table("n.nspname", "p.proname", &name)
            }
        };
        let sql = format!(
            "SELECT pg_get_functiondef(p.oid) FROM pg_proc p
            JOIN pg_namespace n ON n.oid = p.pronamespace WHERE {filter}"
        );
        self.first_text(&sql, "Routine").await
    }

    async fn list_charsets(&self) -> Result<Vec<String>> {
        Ok(CHARSETS.map(Into::into).into())
    }

    async fn default_charset(&self) -> Result<Option<String>> {
        Ok(Some("UTF8".into()))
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
        self.server.reserved.add(tab, self.server.client()).await
    }

    async fn release(&self, tab: TabId) -> Result<()> {
        self.release_tab(tab).await
    }

    async fn has_reserved(&self, tab: TabId) -> bool {
        self.server.reserved.has(tab)
    }

    async fn create_database(&self, name: &str, charset: &str, _: &str) -> Result<String> {
        self.check_write()?;
        let mut sql = format!(
            "CREATE DATABASE {} ENCODING {}",
            DIALECT.quote(name),
            DIALECT.text(charset)
        );
        // Old servers only take another encoding with this template.
        if self.version_number < 100_000 {
            sql.push_str(" TEMPLATE template0");
        }
        self.run(&sql, &QueryOptions::default()).await?;
        Ok(name.into())
    }

    async fn set_description(&self, table: &TableRef, description: &str) -> Result<()> {
        self.check_write()?;
        let table = DIALECT.table(&self.resolve(table));
        let sql = format!("COMMENT ON TABLE {table} IS {}", DIALECT.text(description));
        self.run(&sql, &QueryOptions::default()).await.map(drop)
    }

    async fn truncate_all(&self, schema: Option<&str>) -> Result<()> {
        self.check_write()?;
        let schema = schema.unwrap_or(&self.schema);
        let tables = self.list_tables(&NameFilter::name(schema)).await?;
        let tables = tables.iter().map(|table| DIALECT.table(&table.table_ref()));
        let tables = tables.collect::<Vec<_>>().join(", ");
        if tables.is_empty() {
            return Ok(());
        }
        let sql = format!("TRUNCATE TABLE {tables} RESTART IDENTITY CASCADE");
        self.run_atomic(&sql, None).await.map(drop)
    }

    async fn disconnect(&self) {
        self.server.reserved.clear();
        self.server.pool.close();
    }
}
