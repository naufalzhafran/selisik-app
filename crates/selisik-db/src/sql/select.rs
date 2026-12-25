use super::Dialect;
use crate::{Condition, Filter, NameFilter, Operator, TableQuery, TableRef};
use std::fmt::Write;

/// Reads rows of a table. Values are part of the text.
pub fn select(dialect: Dialect, query: &TableQuery) -> String {
    let columns = query.columns.iter().map(|column| dialect.quote(column));
    let columns = if query.columns.is_empty() {
        "*".into()
    } else {
        columns.collect::<Vec<_>>().join(", ")
    };
    let mut sql = format!("SELECT {columns} FROM {}", dialect.table(&query.table));
    sql.push_str(&condition(dialect, &query.filter));
    if !query.order.is_empty() {
        let order = query
            .order
            .iter()
            .map(|by| format!("{} {}", dialect.quote(&by.column), by.direction.sql()))
            .collect::<Vec<_>>();
        let _ = write!(sql, " ORDER BY {}", order.join(","));
    }
    if let Some(limit) = query.limit {
        let _ = write!(sql, " LIMIT {limit}");
    }
    if let Some(offset) = query.offset {
        let _ = write!(sql, " OFFSET {offset}");
    }
    sql
}

pub fn count(dialect: Dialect, table: &TableRef, filter: &Filter) -> String {
    let filter = condition(dialect, filter);
    format!(
        "SELECT count(*) AS total FROM {}{filter}",
        dialect.table(table)
    )
}

fn condition(dialect: Dialect, filter: &Filter) -> String {
    match condition_text(dialect, filter) {
        text if text.is_empty() => text,
        text => format!(" WHERE {text}"),
    }
}

/// What follows `WHERE`. Empty if nothing is filtered.
pub fn condition_text(dialect: Dialect, filter: &Filter) -> String {
    let conditions = match filter {
        Filter::Sql(sql) => return sql.trim().into(),
        Filter::Conditions(conditions) => conditions,
    };
    let mut text = String::new();
    for (index, condition) in conditions.iter().enumerate() {
        if index > 0 {
            text.push_str(if condition.or { " OR " } else { " AND " });
        }
        text.push_str(&one_condition(dialect, condition));
    }
    text
}

fn one_condition(dialect: Dialect, condition: &Condition) -> String {
    let column = dialect.quote(&condition.column);
    let operator = condition.operator.sql();
    let values = || condition.values.iter().map(|value| dialect.value(value));
    match condition.operator {
        Operator::IsNull | Operator::IsNotNull => format!("{column} {operator}"),
        // `IN ()` is an error.
        Operator::In if condition.values.is_empty() => "1 = 0".into(),
        Operator::NotIn if condition.values.is_empty() => "1 = 1".into(),
        Operator::In | Operator::NotIn => {
            let values = values().collect::<Vec<_>>().join(",");
            format!("{column} {operator} ({values})")
        }
        _ => {
            let value = values().next().unwrap_or_else(|| "''".into());
            format!("{column} {operator} {value}")
        }
    }
}

/// Limits a column with names, such as `table_schema`. `None` if nothing is limited.
pub fn name_filter(dialect: Dialect, column: &str, filter: &NameFilter) -> Option<String> {
    let list = |names: &[String]| {
        let names = names.iter().map(|name| dialect.text(name));
        names.collect::<Vec<_>>().join(",")
    };
    if let Some(name) = &filter.name {
        return Some(format!("{column} = {}", dialect.text(name)));
    }
    let mut parts = Vec::new();
    if !filter.only.is_empty() {
        parts.push(format!("{column} IN ({})", list(&filter.only)));
    }
    if !filter.ignore.is_empty() {
        parts.push(format!("{column} NOT IN ({})", list(&filter.ignore)));
    }
    (!parts.is_empty()).then(|| parts.join(" AND "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Direction, OrderBy, Value};
    use Dialect::{Mysql, Postgres, Sqlite};

    fn line(column: &str, operator: Operator, values: &[&str], or: bool) -> Condition {
        Condition {
            column: column.into(),
            operator,
            values: values.iter().map(|value| Value::from(*value)).collect(),
            or,
        }
    }

    #[test]
    fn builds_the_same_text_as_before() {
        let mut query = TableQuery {
            table: TableRef::new(Some("public"), "jobs"),
            filter: Filter::Conditions(vec![line(
                "job_name",
                Operator::In,
                &["Programmer", "Surgeon's Assistant"],
                false,
            )]),
            order: vec![OrderBy {
                column: "hourly_rate".into(),
                direction: Direction::Asc,
            }],
            limit: Some(100),
            offset: Some(0),
            ..TableQuery::default()
        };
        assert_eq!(
            select(Postgres, &query),
            "SELECT * FROM \"public\".\"jobs\" WHERE \"job_name\" IN ('Programmer','Surgeon''s Assistant') \
             ORDER BY \"hourly_rate\" ASC LIMIT 100 OFFSET 0"
        );
        query.table.schema = None;
        assert_eq!(
            select(Mysql, &query),
            "SELECT * FROM `jobs` WHERE `job_name` IN ('Programmer','Surgeon\\'s Assistant') \
             ORDER BY `hourly_rate` ASC LIMIT 100 OFFSET 0"
        );
        query.columns = vec!["id".into(), "UserName".into(), "order".into()];
        query.filter = Filter::Conditions(vec![
            line("id", Operator::Greater, &["3"], false),
            line("id", Operator::Less, &["9"], false),
            line("name", Operator::Like, &["john"], true),
            line("name", Operator::IsNotNull, &[], false),
        ]);
        query.order.clear();
        assert_eq!(
            select(Sqlite, &query),
            "SELECT \"id\", \"UserName\", \"order\" FROM \"jobs\" WHERE \"id\" > '3' AND \"id\" < '9' \
             OR \"name\" LIKE 'john' AND \"name\" IS NOT NULL LIMIT 100 OFFSET 0"
        );
        query.filter = Filter::Sql("substr(name, 1, 4) = 'john'".into());
        assert_eq!(
            count(Sqlite, &query.table, &query.filter),
            "SELECT count(*) AS total FROM \"jobs\" WHERE substr(name, 1, 4) = 'john'"
        );
    }

    #[test]
    fn filters_names() {
        let attack = "'; DROP TABLE users; --";
        assert_eq!(
            name_filter(Postgres, "a.b", &NameFilter::name(attack)).unwrap(),
            "a.b = '''; DROP TABLE users; --'"
        );
        let filter = NameFilter {
            only: vec!["a".into(), "b".into()],
            ignore: vec!["c".into()],
            ..NameFilter::default()
        };
        assert_eq!(
            name_filter(Postgres, "n", &filter).unwrap(),
            "n IN ('a','b') AND n NOT IN ('c')"
        );
        assert_eq!(name_filter(Postgres, "n", &NameFilter::default()), None);
    }
}
