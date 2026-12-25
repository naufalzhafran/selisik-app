//! `CREATE` and `ALTER` for the table structure screens.

use super::{Dialect, script};
use crate::{
    AlterIndexes, AlterPartitions, AlterRelations, AlterTable, Column, ColumnChange, Error,
    NewColumn, NewIndex, NewRelation, Result, TableRef,
};

/// Alters a table. `existing` has its columns now, which only MySQL needs,
/// because there a change repeats the whole definition of the column.
pub fn alter_table(
    dialect: Dialect,
    spec: &AlterTable,
    existing: &[Column],
) -> Result<Option<String>> {
    let table = dialect.table(&spec.table);
    let start = format!("ALTER TABLE {table}");
    let mut parts = Vec::new();
    for column in &spec.adds {
        parts.push(format!("ADD COLUMN {}", new_column(dialect, column)?));
    }
    for column in &spec.drops {
        parts.push(format!("DROP COLUMN {}", dialect.quote(column)));
    }
    // Renames and comments are statements of their own, after the changes that
    // use the old names. In MySQL everything about a column is one change.
    let mut renames = Vec::new();
    let mut comments = Vec::new();
    if dialect == Dialect::Mysql {
        parts.extend(mysql_changes(spec, existing)?);
    } else {
        for (column, change) in &spec.changes {
            let name = dialect.quote(column);
            match change {
                ColumnChange::Rename(new) => renames.push(format!(
                    "{start} RENAME COLUMN {name} TO {}",
                    dialect.quote(new)
                )),
                _ if dialect == Dialect::Sqlite => return Err(Error::NotSupported),
                ColumnChange::DataType(data_type) => {
                    parts.push(format!("ALTER COLUMN {name} TYPE {data_type}"));
                }
                ColumnChange::Default(Some(default)) => {
                    parts.push(format!("ALTER COLUMN {name} SET DEFAULT {default}"));
                }
                ColumnChange::Default(None) => {
                    parts.push(format!("ALTER COLUMN {name} DROP DEFAULT"));
                }
                ColumnChange::Nullable(nullable) => {
                    let action = if *nullable { "DROP" } else { "SET" };
                    parts.push(format!("ALTER COLUMN {name} {action} NOT NULL"));
                }
                ColumnChange::Comment(comment) => {
                    let comment = comment.as_ref().map(|comment| dialect.text(comment));
                    let comment = comment.unwrap_or_else(|| "NULL".into());
                    comments.push(format!("COMMENT ON COLUMN {table}.{name} IS {comment}"));
                }
                ColumnChange::Extra(_) => return Err(Error::NotSupported),
            }
        }
        for column in &spec.adds {
            if let (Dialect::Postgres, Some(comment)) = (dialect, &column.comment) {
                let name = dialect.quote(&column.name);
                let comment = dialect.text(comment);
                comments.push(format!("COMMENT ON COLUMN {table}.{name} IS {comment}"));
            }
        }
    }
    let mut statements = match dialect {
        _ if parts.is_empty() => Vec::new(),
        Dialect::Postgres => vec![format!("{start} {}", parts.join(", "))],
        // SQLite takes one change per statement.
        Dialect::Sqlite | Dialect::Mysql => {
            let one = |part| format!("{start} {part}");
            parts.iter().map(one).collect()
        }
    };
    statements.extend(renames);
    statements.extend(comments);
    if let Some(order) = &spec.reorder {
        if dialect != Dialect::Mysql {
            return Err(Error::NotSupported);
        }
        let moves = mysql_reorder(order, existing)?;
        if !moves.is_empty() {
            statements.push(format!("{start} {}", moves.join(",")));
        }
    }
    Ok(script(statements))
}

fn new_column(dialect: Dialect, column: &NewColumn) -> Result<String> {
    if column.name.is_empty() || column.data_type.is_empty() {
        return Err(Error::other("A column needs a name and a data type"));
    }
    let mut sql = format!("{} {}", dialect.quote(&column.name), column.data_type);
    if let Some(default) = column
        .default
        .as_ref()
        .filter(|default| !default.is_empty())
    {
        sql.push_str(&format!(" DEFAULT {default}"));
    }
    sql.push_str(if column.nullable {
        " NULL"
    } else {
        " NOT NULL"
    });
    if let Some(extra) = &column.extra {
        sql.push_str(&format!(" {extra}"));
    }
    if let (Dialect::Mysql, Some(comment)) = (dialect, &column.comment) {
        sql.push_str(&format!(" COMMENT {}", dialect.text(comment)));
    }
    Ok(sql)
}

fn find<'a>(existing: &'a [Column], name: &str) -> Result<&'a Column> {
    let found = existing.iter().find(|column| column.name == name);
    found.ok_or_else(|| Error::other(format!("The table has no column {name}")))
}

fn mysql_changes(spec: &AlterTable, existing: &[Column]) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for (name, _) in &spec.changes {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let mut parts = Vec::new();
    for name in names {
        let mut column = find(existing, name)?.clone();
        for (_, change) in spec.changes.iter().filter(|(changed, _)| changed == name) {
            match change.clone() {
                ColumnChange::Rename(new) => column.name = new,
                ColumnChange::DataType(data_type) => column.data_type = data_type,
                ColumnChange::Default(default) => {
                    let is_null = |text: &String| text.trim().eq_ignore_ascii_case("null");
                    column.default = default.filter(|default| !is_null(default));
                }
                ColumnChange::Nullable(nullable) => column.nullable = nullable,
                ColumnChange::Comment(comment) => column.comment = comment,
                ColumnChange::Extra(extra) => column.extra = Some(extra),
            }
        }
        let old = Dialect::Mysql.quote(name);
        let definition = mysql_column(&column);
        parts.push(if column.name == *name {
            format!("MODIFY {definition}")
        } else {
            format!("CHANGE {old} {definition}")
        });
    }
    Ok(parts)
}

/// Moves each column that has another one in its place now.
fn mysql_reorder(order: &[String], existing: &[Column]) -> Result<Vec<String>> {
    let mut moves = Vec::new();
    for (index, name) in order.iter().enumerate().take(existing.len()) {
        if existing[index].name == *name {
            continue;
        }
        let definition = mysql_column(find(existing, name)?);
        let place = match index.checked_sub(1) {
            Some(previous) => format!("AFTER {}", Dialect::Mysql.quote(&order[previous])),
            None => "FIRST".into(),
        };
        moves.push(format!("MODIFY {definition} {place}"));
    }
    Ok(moves)
}

/// The whole definition of a column, as `MODIFY` needs it.
fn mysql_column(column: &Column) -> String {
    let dialect = Dialect::Mysql;
    let mut parts = vec![dialect.quote(&column.name), column.data_type.clone()];
    if mysql_has_charset(&column.data_type) {
        if let Some(charset) = &column.character_set {
            parts.push(format!("CHARACTER SET {charset}"));
        }
        if let Some(collation) = &column.collation {
            parts.push(format!("COLLATE {collation}"));
        }
    }
    let extra = column.extra.as_deref().unwrap_or_default();
    if let (true, Some(expression)) = (column.generated, &column.generation_expression) {
        let stored = extra.to_ascii_uppercase().contains("STORED")
            // MariaDB before 10.2.
            || extra.to_ascii_uppercase().contains("PERSISTENT");
        let kind = if stored { "STORED" } else { "VIRTUAL" };
        // MySQL returns the expression with its quotes escaped.
        let expression = expression.replace("\\'", "'");
        parts.push(format!("GENERATED ALWAYS AS ({expression}) {kind}"));
    } else {
        let words = extra.split_whitespace();
        let (generated, extra): (Vec<_>, Vec<_>) =
            words.partition(|word| word.eq_ignore_ascii_case("DEFAULT_GENERATED"));
        if let Some(default) = &column.default {
            let default = mysql_default(default, !generated.is_empty());
            parts.push(format!("DEFAULT {default}"));
        }
        parts.push(if column.nullable { "NULL" } else { "NOT NULL" }.into());
        if !extra.is_empty() {
            parts.push(extra.join(" "));
        }
    }
    if let Some(comment) = column
        .comment
        .as_ref()
        .filter(|comment| !comment.is_empty())
    {
        parts.push(format!("COMMENT {}", dialect.text(comment)));
    }
    parts.join(" ")
}

/// MySQL returns the default of a column without telling text from expressions.
fn mysql_default(default: &str, generated: bool) -> String {
    let lower = default.to_ascii_lowercase();
    let is_expression = lower.starts_with("current_timestamp")
        || lower.starts_with("b'")
        || default.starts_with('(')
        // Text that is already in quotes.
        || default.len() > 1 && default.starts_with('\'') && default.ends_with('\'');
    if is_expression {
        default.into()
    } else if generated {
        format!("({})", default.replace("\\'", "'"))
    } else {
        Dialect::Mysql.text(default)
    }
}

fn mysql_has_charset(data_type: &str) -> bool {
    let lower = data_type.to_ascii_lowercase();
    let name = lower
        .split(['(', ' '])
        .find(|word| !word.is_empty() && *word != "national");
    [
        "char",
        "varchar",
        "tinytext",
        "text",
        "mediumtext",
        "longtext",
        "enum",
        "set",
        "nchar",
        "nvarchar",
    ]
    .contains(&name.unwrap_or_default())
}

pub fn alter_indexes(dialect: Dialect, spec: &AlterIndexes) -> Result<Option<String>> {
    let table = dialect.table(&spec.table);
    let mut statements = Vec::new();
    for index in &spec.adds {
        statements.push(new_index(dialect, &table, index)?);
    }
    let names = spec.drops.iter().map(|name| match dialect {
        // An index is in the schema of its table.
        Dialect::Postgres => dialect.table(&TableRef {
            schema: spec.table.schema.clone(),
            name: name.clone(),
        }),
        _ => dialect.quote(name),
    });
    match dialect {
        Dialect::Postgres if !spec.drops.is_empty() => {
            let names = names.collect::<Vec<_>>().join(",");
            statements.push(format!("DROP INDEX {names}"));
        }
        Dialect::Mysql => {
            statements.extend(names.map(|name| format!("DROP INDEX {name} ON {table}")));
        }
        _ => statements.extend(names.map(|name| format!("DROP INDEX {name}"))),
    }
    Ok(script(statements))
}

fn new_index(dialect: Dialect, table: &str, index: &NewIndex) -> Result<String> {
    if index.columns.is_empty() {
        return Err(Error::other("An index needs at least one column"));
    }
    let columns = index.columns.iter().map(|column| {
        let name = dialect.quote(&column.name);
        let prefix = column.prefix.filter(|_| dialect == Dialect::Mysql);
        let prefix = prefix
            .map(|prefix| format!(" ({prefix})"))
            .unwrap_or_default();
        format!("{name}{prefix} {}", column.direction.sql())
    });
    let unique = if index.unique { "UNIQUE " } else { "" };
    let name = index.name.as_ref().map(|name| dialect.quote(name) + " ");
    Ok(format!(
        "CREATE {unique}INDEX {}ON {table} ({})",
        name.unwrap_or_default(),
        columns.collect::<Vec<_>>().join(", ")
    ))
}

pub fn alter_relations(dialect: Dialect, spec: &AlterRelations) -> Result<Option<String>> {
    if dialect == Dialect::Sqlite {
        return Err(Error::NotSupported);
    }
    let start = format!("ALTER TABLE {}", dialect.table(&spec.table));
    let adds = spec.adds.iter().map(|relation| {
        let name = relation.name.as_ref().filter(|name| !name.is_empty());
        let name = name.map(|name| format!("CONSTRAINT {} ", dialect.quote(name)));
        format!(
            "{start} ADD {}{}",
            name.unwrap_or_default(),
            new_relation(dialect, relation)
        )
    });
    let kind = match dialect {
        Dialect::Mysql => "FOREIGN KEY",
        _ => "CONSTRAINT",
    };
    let drops = spec
        .drops
        .iter()
        .map(|name| format!("{start} DROP {kind} {}", dialect.quote(name)));
    Ok(script(adds.chain(drops).collect()))
}

fn new_relation(dialect: Dialect, relation: &NewRelation) -> String {
    let mut sql = format!(
        "FOREIGN KEY ({}) REFERENCES {} ({})",
        dialect.quote(&relation.from_column),
        dialect.table(&relation.to),
        dialect.quote(&relation.to_column)
    );
    for (event, action) in [
        ("UPDATE", &relation.on_update),
        ("DELETE", &relation.on_delete),
    ] {
        if let Some(action) = action.as_ref().filter(|action| !action.is_empty()) {
            sql.push_str(&format!(" ON {event} {action}"));
        }
    }
    sql
}

pub fn alter_partitions(dialect: Dialect, spec: &AlterPartitions) -> Result<Option<String>> {
    if dialect != Dialect::Postgres {
        return Err(Error::NotSupported);
    }
    let table = dialect.table(&spec.table);
    let name = |name: &String| {
        dialect.table(&TableRef {
            schema: spec.table.schema.clone(),
            name: name.clone(),
        })
    };
    let detach = |partition| format!("ALTER TABLE {table} DETACH PARTITION {}", name(partition));
    let adds = spec.adds.iter().map(|(partition, expression)| {
        format!(
            "CREATE TABLE {} PARTITION OF {table} {expression}",
            name(partition)
        )
    });
    let changes = spec.changes.iter().flat_map(|(partition, expression)| {
        let name = name(partition);
        let attach = format!("ALTER TABLE {table} ATTACH PARTITION {name} {expression}");
        [detach(partition), attach]
    });
    let detaches = spec.detaches.iter().map(detach);
    Ok(script(adds.chain(changes).chain(detaches).collect()))
}

/// Creates a table. The data type `autoincrement` numbers the rows.
pub fn create_table(dialect: Dialect, table: &TableRef, columns: &[NewColumn]) -> Result<String> {
    let mut keys = columns
        .iter()
        .filter(|column| column.primary_key)
        .map(|column| dialect.quote(&column.name))
        .collect::<Vec<_>>();
    let mut parts = Vec::new();
    for column in columns {
        let mut column = column.clone();
        if column
            .data_type
            .to_ascii_lowercase()
            .contains("autoincrement")
        {
            match dialect {
                Dialect::Postgres => column.data_type = "serial".into(),
                Dialect::Mysql => {
                    column.data_type = "int unsigned".into();
                    column.extra = Some("auto_increment".into());
                }
                Dialect::Sqlite => {
                    column.data_type = "integer".into();
                    // Here numbering is part of a primary key of one column.
                    if keys.len() == 1 && column.primary_key {
                        column.extra = Some("PRIMARY KEY AUTOINCREMENT".into());
                        keys.clear();
                    }
                }
            }
        }
        parts.push(new_column(dialect, &column)?);
    }
    if !keys.is_empty() {
        let keys = keys.join(", ");
        parts.push(match dialect {
            Dialect::Postgres => {
                let name = dialect.quote(&format!("{}_pkey", table.name));
                format!("CONSTRAINT {name} PRIMARY KEY ({keys})")
            }
            _ => format!("PRIMARY KEY ({keys})"),
        });
    }
    let name = dialect.table(table);
    let mut sql = format!("CREATE TABLE {name} ({})", parts.join(", "));
    if dialect == Dialect::Postgres {
        for column in columns {
            if let Some(comment) = &column.comment {
                let column = dialect.quote(&column.name);
                let comment = dialect.text(comment);
                sql.push_str(&format!("; COMMENT ON COLUMN {name}.{column} IS {comment}"));
            }
        }
    }
    Ok(sql)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Direction, IndexColumn};
    use Dialect::{Mysql, Postgres, Sqlite};

    fn change(table: TableRef, changes: Vec<(&str, ColumnChange)>) -> AlterTable {
        let changes = changes.into_iter();
        AlterTable {
            table,
            changes: changes
                .map(|(name, change)| (name.into(), change))
                .collect(),
            ..AlterTable::default()
        }
    }

    fn foo() -> TableRef {
        TableRef::new(Some("public"), "foo")
    }

    fn postgres(spec: &AlterTable) -> String {
        alter_table(Postgres, spec, &[]).unwrap().unwrap()
    }

    #[test]
    fn alters_a_postgres_table() {
        let rename = change(foo(), vec![("bar", ColumnChange::Rename("baz".into()))]);
        assert_eq!(
            postgres(&rename),
            "ALTER TABLE \"public\".\"foo\" RENAME COLUMN \"bar\" TO \"baz\";"
        );
        let mut spec = change(
            foo(),
            vec![
                ("b", ColumnChange::DataType("char".into())),
                ("d", ColumnChange::Comment(Some("comment!".into()))),
            ],
        );
        spec.adds = vec![NewColumn {
            name: "a".into(),
            data_type: "int".into(),
            ..NewColumn::default()
        }];
        spec.drops = vec!["c".into()];
        assert_eq!(
            postgres(&spec),
            "ALTER TABLE \"public\".\"foo\" ADD COLUMN \"a\" int NOT NULL, DROP COLUMN \"c\", \
             ALTER COLUMN \"b\" TYPE char;COMMENT ON COLUMN \"public\".\"foo\".\"d\" IS 'comment!';"
        );
        spec = AlterTable {
            table: foo(),
            adds: vec![NewColumn {
                name: "bar".into(),
                data_type: "varchar(255)".into(),
                nullable: true,
                default: Some("'Hello Fella'".into()),
                ..NewColumn::default()
            }],
            ..AlterTable::default()
        };
        assert_eq!(
            postgres(&spec),
            "ALTER TABLE \"public\".\"foo\" ADD COLUMN \"bar\" varchar(255) DEFAULT 'Hello Fella' NULL;"
        );
        spec = AlterTable::default();
        assert_eq!(alter_table(Postgres, &spec, &[]).unwrap(), None);
    }

    #[test]
    fn clears_a_comment() {
        for (comment, sql) in [(None, "NULL"), (Some(""), "''"), (Some("null"), "'null'")] {
            let comment = ColumnChange::Comment(comment.map(Into::into));
            assert_eq!(
                postgres(&change(foo(), vec![("d", comment)])),
                format!("COMMENT ON COLUMN \"public\".\"foo\".\"d\" IS {sql};")
            );
        }
    }

    #[test]
    fn alters_a_sqlite_table() {
        let mut spec = change(
            "foo".into(),
            vec![
                ("a", ColumnChange::Rename("b".into())),
                ("c", ColumnChange::Rename("d".into())),
            ],
        );
        assert_eq!(
            alter_table(Sqlite, &spec, &[]).unwrap().unwrap(),
            "ALTER TABLE \"foo\" RENAME COLUMN \"a\" TO \"b\";ALTER TABLE \"foo\" RENAME COLUMN \"c\" TO \"d\";"
        );
        spec.changes = vec![("a".into(), ColumnChange::Nullable(true))];
        assert!(alter_table(Sqlite, &spec, &[]).is_err());
    }

    fn mysql_text(data_type: &str) -> Column {
        Column {
            name: "my_field".into(),
            data_type: data_type.into(),
            nullable: true,
            character_set: Some("utf8mb4".into()),
            collation: Some("utf8mb4_general_ci".into()),
            ..Column::default()
        }
    }

    #[test]
    fn keeps_the_character_set_of_mysql_text_only() {
        for data_type in [
            "INT UNSIGNED",
            "DATETIME",
            "DECIMAL(10,2)",
            "JSON",
            "BLOB",
            "VARBINARY(255)",
        ] {
            let sql = mysql_column(&mysql_text(data_type));
            assert_eq!(sql, format!("`my_field` {data_type} NULL"));
        }
        for data_type in [
            "varchar(100)",
            "TEXT",
            "ENUM('a','b')",
            "SET('a','b')",
            "national char(2)",
        ] {
            let sql = mysql_column(&mysql_text(data_type));
            assert_eq!(
                sql,
                format!(
                    "`my_field` {data_type} CHARACTER SET utf8mb4 COLLATE utf8mb4_general_ci NULL"
                )
            );
        }
    }

    #[test]
    fn writes_mysql_defaults() {
        for (default, generated, sql) in [
            ("active", false, "'active'"),
            ("0", false, "'0'"),
            ("'quoted'", false, "'quoted'"),
            ("CURRENT_TIMESTAMP", false, "CURRENT_TIMESTAMP"),
            ("current_timestamp()", false, "current_timestamp()"),
            ("b'101'", false, "b'101'"),
            ("(1 + 1)", false, "(1 + 1)"),
            ("concat(\\'a\\')", true, "(concat('a'))"),
        ] {
            assert_eq!(mysql_default(default, generated), sql);
        }
    }

    #[test]
    fn groups_mysql_changes_by_column() {
        let existing = [mysql_text("varchar(4)")];
        let spec = change(
            "beans".into(),
            vec![
                ("my_field", ColumnChange::Rename("b".into())),
                ("my_field", ColumnChange::DataType("int".into())),
                ("my_field", ColumnChange::Nullable(false)),
                ("my_field", ColumnChange::Default(Some("1".into()))),
                ("my_field", ColumnChange::Comment(Some("it's".into()))),
            ],
        );
        assert_eq!(
            alter_table(Mysql, &spec, &existing).unwrap().unwrap(),
            "ALTER TABLE `beans` CHANGE `my_field` `b` int DEFAULT '1' NOT NULL COMMENT 'it\\'s';"
        );
    }

    #[test]
    fn reorders_mysql_columns() {
        let columns = |names: &str| names.chars().map(String::from).collect::<Vec<_>>();
        let existing = columns("abcdefghi").into_iter().map(|name| Column {
            name,
            data_type: "something".into(),
            nullable: true,
            ..Column::default()
        });
        let spec = AlterTable {
            table: "beans".into(),
            reorder: Some(columns("dbcafehgi")),
            ..AlterTable::default()
        };
        let sql = alter_table(Mysql, &spec, &existing.collect::<Vec<_>>());
        let moves = [
            "MODIFY `d` something NULL FIRST",
            "MODIFY `a` something NULL AFTER `c`",
            "MODIFY `f` something NULL AFTER `a`",
            "MODIFY `e` something NULL AFTER `f`",
            "MODIFY `h` something NULL AFTER `e`",
            "MODIFY `g` something NULL AFTER `h`",
        ];
        assert_eq!(
            sql.unwrap().unwrap(),
            format!("ALTER TABLE `beans` {};", moves.join(","))
        );
    }

    #[test]
    fn alters_indexes_and_relations() {
        let column = IndexColumn {
            name: "a".into(),
            direction: Direction::Desc,
            prefix: Some(5),
        };
        let mut spec = AlterIndexes {
            table: foo(),
            adds: vec![NewIndex {
                name: Some("i".into()),
                columns: vec![column],
                unique: true,
            }],
            drops: vec!["x".into(), "y".into()],
        };
        assert_eq!(
            alter_indexes(Postgres, &spec).unwrap().unwrap(),
            "CREATE UNIQUE INDEX \"i\" ON \"public\".\"foo\" (\"a\" DESC);\
             DROP INDEX \"public\".\"x\",\"public\".\"y\";"
        );
        spec.table.schema = None;
        assert_eq!(
            alter_indexes(Mysql, &spec).unwrap().unwrap(),
            "CREATE UNIQUE INDEX `i` ON `foo` (`a` (5) DESC);\
             DROP INDEX `x` ON `foo`;DROP INDEX `y` ON `foo`;"
        );
        let mut spec = AlterRelations {
            table: "a".into(),
            adds: vec![NewRelation {
                name: Some("fk".into()),
                from_column: "b".into(),
                to: "c".into(),
                to_column: "d".into(),
                on_delete: Some("CASCADE".into()),
                ..NewRelation::default()
            }],
            drops: vec!["old".into()],
        };
        assert_eq!(
            alter_relations(Mysql, &spec).unwrap().unwrap(),
            "ALTER TABLE `a` ADD CONSTRAINT `fk` FOREIGN KEY (`b`) REFERENCES `c` (`d`) ON DELETE CASCADE;\
             ALTER TABLE `a` DROP FOREIGN KEY `old`;"
        );
        spec.adds.clear();
        assert_eq!(
            alter_relations(Postgres, &spec).unwrap().unwrap(),
            "ALTER TABLE \"a\" DROP CONSTRAINT \"old\";"
        );
    }

    #[test]
    fn creates_a_table() {
        let id = NewColumn {
            name: "id".into(),
            data_type: "autoincrement".into(),
            primary_key: true,
            ..NewColumn::default()
        };
        let sql = |dialect| create_table(dialect, &"t".into(), std::slice::from_ref(&id)).unwrap();
        assert_eq!(
            sql(Postgres),
            "CREATE TABLE \"t\" (\"id\" serial NOT NULL, CONSTRAINT \"t_pkey\" PRIMARY KEY (\"id\"))"
        );
        assert_eq!(
            sql(Mysql),
            "CREATE TABLE `t` (`id` int unsigned NOT NULL auto_increment, PRIMARY KEY (`id`))"
        );
        assert_eq!(
            sql(Sqlite),
            "CREATE TABLE \"t\" (\"id\" integer NOT NULL PRIMARY KEY AUTOINCREMENT)"
        );
    }
}
