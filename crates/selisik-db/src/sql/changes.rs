//! `INSERT`, `UPDATE` and `DELETE` for edits made in the grid.

use super::{Dialect, script};
use crate::{Changes, Delete, Insert, TableRef, Update, Value};
use std::collections::BTreeSet;

/// Adds rows. `None` if there are none.
pub fn insert(dialect: Dialect, insert: &Insert) -> Option<String> {
    if insert.rows.is_empty() {
        return None;
    }
    let table = dialect.table(&insert.table);
    let columns = insert.rows.iter().flat_map(|row| row.keys());
    let columns = columns.collect::<BTreeSet<_>>();
    if columns.is_empty() {
        let row = match dialect {
            Dialect::Mysql => "() values ()",
            Dialect::Postgres | Dialect::Sqlite => "default values",
        };
        let one = format!("insert into {table} {row}");
        return Some(vec![one; insert.rows.len()].join(";"));
    }
    let rows = insert.rows.iter().map(|row| {
        let values = columns.iter().map(|column| match row.get(*column) {
            Some(value) => dialect.value(value),
            // SQLite has no keyword for the default.
            None if dialect == Dialect::Sqlite => "NULL".into(),
            None => "DEFAULT".into(),
        });
        format!("({})", values.collect::<Vec<_>>().join(", "))
    });
    let names = columns.iter().map(|column| dialect.quote(column));
    Some(format!(
        "insert into {table} ({}) values {}",
        names.collect::<Vec<_>>().join(", "),
        rows.collect::<Vec<_>>().join(", ")
    ))
}

/// Adds rows, or updates those with the same primary key. Only adds them if
/// the first row does not have the whole key.
pub fn upsert(dialect: Dialect, rows: &Insert, keys: &[String]) -> Option<String> {
    let sql = insert(dialect, rows)?;
    let first = rows.rows.first()?;
    if keys.is_empty() || !keys.iter().all(|key| first.contains_key(key)) {
        return Some(sql);
    }
    let columns = rows.rows.iter().flat_map(|row| row.keys());
    let columns = columns.collect::<BTreeSet<_>>().into_iter();
    let columns = columns.map(|column| dialect.quote(column));
    let list = |items: Vec<String>| items.join(", ");
    Some(match dialect {
        Dialect::Mysql => {
            let sets = columns.map(|column| format!("{column} = values({column})"));
            format!("{sql} on duplicate key update {}", list(sets.collect()))
        }
        Dialect::Postgres | Dialect::Sqlite => {
            let sets = columns.map(|column| format!("{column} = excluded.{column}"));
            let keys = keys.iter().map(|key| dialect.quote(key));
            format!(
                "{sql} on conflict ({}) do update set {}",
                list(keys.collect()),
                list(sets.collect())
            )
        }
    })
}

pub fn update(dialect: Dialect, update: &Update) -> String {
    format!(
        "update {} set {} = {}{}",
        dialect.table(&update.table),
        dialect.quote(&update.column),
        dialect.value(&update.value),
        by_key(dialect, &update.keys)
    )
}

/// Reads the row an update changed.
pub fn select_updated(dialect: Dialect, update: &Update) -> String {
    // The update may have changed the key itself.
    let key = |(column, value): &(String, Value)| {
        let changed = *column == update.column;
        let value = if changed { &update.value } else { value };
        (column.clone(), value.clone())
    };
    row(
        dialect,
        &update.table,
        &update.keys.iter().map(key).collect::<Vec<_>>(),
    )
}

fn row(dialect: Dialect, table: &TableRef, keys: &[(String, Value)]) -> String {
    format!(
        "select * from {}{}",
        dialect.table(table),
        by_key(dialect, keys)
    )
}

pub fn delete(dialect: Dialect, delete: &Delete) -> String {
    format!(
        "delete from {}{}",
        dialect.table(&delete.table),
        by_key(dialect, &delete.keys)
    )
}

fn by_key(dialect: Dialect, keys: &[(String, Value)]) -> String {
    let parts = keys.iter().map(|(column, value)| {
        let column = dialect.quote(column);
        match value {
            Value::Null => format!("{column} is null"),
            value => format!("{column} = {}", dialect.value(value)),
        }
    });
    // Without a key this must not touch the whole table.
    let parts = parts.collect::<Vec<_>>();
    match parts.is_empty() {
        true => " where 1 = 0".into(),
        false => format!(" where {}", parts.join(" and ")),
    }
}

/// All edits as one script. `None` if there are none.
pub fn changes(dialect: Dialect, changes: &Changes) -> Option<String> {
    let inserts = changes
        .inserts
        .iter()
        .filter_map(|item| insert(dialect, item));
    let updates = changes.updates.iter().map(|item| update(dialect, item));
    let deletes = changes.deletes.iter().map(|item| delete(dialect, item));
    script(inserts.chain(updates).chain(deletes).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RowData;
    use Dialect::{Mysql, Postgres, Sqlite};

    fn data<const N: usize>(values: [(&str, Value); N]) -> RowData {
        values.map(|(name, value)| (name.into(), value)).into()
    }

    fn jobs(schema: Option<&str>, rows: Vec<RowData>) -> Insert {
        Insert {
            table: TableRef::new(schema, "jobs"),
            rows,
        }
    }

    #[test]
    fn builds_the_same_text_as_before() {
        let row = data([
            ("job_name", "Programmer".into()),
            ("hourly_rate", 41.into()),
        ]);
        assert_eq!(
            insert(Postgres, &jobs(Some("public"), vec![row.clone()])).unwrap(),
            "insert into \"public\".\"jobs\" (\"hourly_rate\", \"job_name\") values (41, 'Programmer')"
        );
        let keys = ["id".to_string()];
        assert_eq!(
            upsert(Mysql, &jobs(None, vec![row.clone()]), &keys).unwrap(),
            "insert into `jobs` (`hourly_rate`, `job_name`) values (41, 'Programmer')"
        );
        let mut first = row;
        first.insert("id".into(), 1.into());
        let second = data([
            ("id", 2.into()),
            ("job_name", "Blerk".into()),
            ("hourly_rate", 40.into()),
        ]);
        let rows = vec![first, second];
        assert_eq!(
            upsert(Postgres, &jobs(Some("public"), rows.clone()), &keys).unwrap(),
            "insert into \"public\".\"jobs\" (\"hourly_rate\", \"id\", \"job_name\") \
             values (41, 1, 'Programmer'), (40, 2, 'Blerk') on conflict (\"id\") do update set \
             \"hourly_rate\" = excluded.\"hourly_rate\", \"id\" = excluded.\"id\", \
             \"job_name\" = excluded.\"job_name\""
        );
        assert_eq!(
            upsert(Mysql, &jobs(None, rows), &keys).unwrap(),
            "insert into `jobs` (`hourly_rate`, `id`, `job_name`) \
             values (41, 1, 'Programmer'), (40, 2, 'Blerk') on duplicate key update \
             `hourly_rate` = values(`hourly_rate`), `id` = values(`id`), `job_name` = values(`job_name`)"
        );
    }

    #[test]
    fn fills_in_missing_columns() {
        let rows = vec![data([("a", 1.into())]), data([("b", 2.into())])];
        assert_eq!(
            insert(Postgres, &jobs(None, rows.clone())).unwrap(),
            "insert into \"jobs\" (\"a\", \"b\") values (1, DEFAULT), (DEFAULT, 2)"
        );
        assert_eq!(
            insert(Sqlite, &jobs(None, rows)).unwrap(),
            "insert into \"jobs\" (\"a\", \"b\") values (1, NULL), (NULL, 2)"
        );
        assert_eq!(
            insert(Sqlite, &jobs(None, vec![RowData::new()])).unwrap(),
            "insert into \"jobs\" default values"
        );
    }

    #[test]
    fn joins_all_edits() {
        let all = Changes {
            inserts: vec![jobs(None, vec![data([("id", 1.into())])])],
            updates: vec![Update {
                table: "jobs".into(),
                keys: vec![("id".into(), 1.into()), ("b".into(), Value::Null)],
                column: "a?".into(),
                value: "x".into(),
            }],
            deletes: vec![Delete {
                table: "jobs".into(),
                keys: Vec::new(),
            }],
        };
        assert_eq!(
            changes(Sqlite, &all).unwrap(),
            "insert into \"jobs\" (\"id\") values (1);\
             update \"jobs\" set \"a?\" = 'x' where \"id\" = 1 and \"b\" is null;\
             delete from \"jobs\" where 1 = 0;"
        );
        assert_eq!(changes(Sqlite, &Changes::default()), None);
    }
}
