//! Finds the table column behind each column of a result, so that the result of
//! a query can be edited.

use crate::sql::Dialect;
use crate::statement::{self, Kind, Token, TokenKind};
use crate::{Column, Driver, Field, Result, TableRef};

/// Why a column of a result cannot be edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    NoTable,
    /// The result does not have the whole primary key of the table.
    NoPrimaryKey,
    /// Not a plain column of a table.
    NoColumn,
}

impl Problem {
    pub fn message(self) -> &'static str {
        match self {
            Self::NoTable => "Could not find a table to link this column to within the query",
            Self::NoPrimaryKey => "Could not find all primary keys for this column's linked table",
            Self::NoColumn => "Could not map field to an existing table column",
        }
    }
}

/// The table column behind a column of a result.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub table: TableRef,
    pub column: Column,
    pub primary_key: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResultColumn {
    pub source: Option<Source>,
    pub problem: Option<Problem>,
}

impl ResultColumn {
    pub fn is_editable(&self) -> bool {
        let writable = |source: &Source| !source.primary_key && !source.column.generated;
        self.problem.is_none() && self.source.as_ref().is_some_and(writable)
    }
}

/// Looks up each column of a result. Empty if the text is not a single query.
pub async fn result_columns(
    driver: &dyn Driver,
    sql: &str,
    fields: &[Field],
) -> Result<Vec<ResultColumn>> {
    let Some(dialect) = driver.dialect() else {
        return Ok(Vec::new());
    };
    let statements = statement::split(dialect, sql);
    if statements.len() != 1 || statements[0].kind != Kind::Listing {
        return Ok(Vec::new());
    }
    let select = parse(dialect, sql).unwrap_or_default();
    let mut tables = Vec::new();
    for from in &select.tables {
        let (columns, keys) = match &from.table {
            Some(table) => (
                driver.list_columns(Some(table)).await?,
                driver.primary_keys(table).await?,
            ),
            None => Default::default(),
        };
        tables.push(Known {
            from,
            columns,
            keys: keys.into_iter().map(|key| key.name).collect(),
        });
    }
    Ok(link(&select, &tables, fields))
}

struct Known<'a> {
    from: &'a From,
    columns: Vec<Column>,
    keys: Vec<String>,
}

fn link(select: &Select, tables: &[Known], fields: &[Field]) -> Vec<ResultColumn> {
    let items = expand(select, tables);
    let output = |item: &Item| match item {
        Item::Column { name, alias, .. } => Some(alias.as_ref().unwrap_or(name).clone()),
        _ => None,
    };
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    // The columns of the result are usually those of the query, in order. They
    // are not after `*` on a join that merges columns.
    let in_order = items.len() == fields.len()
        && items
            .iter()
            .zip(fields)
            .all(|(item, field)| output(item).is_none_or(|name| same(&name, &field.name)));
    let mut seen: Vec<&str> = Vec::new();
    let sources = fields.iter().enumerate().map(|(index, field)| {
        let item = if in_order {
            items.get(index)
        } else {
            let before = seen.iter().filter(|name| **name == field.name).count();
            seen.push(&field.name);
            let named = |item: &&Item| output(item).is_some_and(|name| same(&name, &field.name));
            items.iter().filter(named).nth(before)
        };
        find(item, tables)
    });
    let sources = sources.collect::<Vec<_>>();
    let has_key = |table: usize| {
        let keys = &tables[table].keys;
        let selected = |key: &String| {
            sources
                .iter()
                .flatten()
                .any(|(source, column)| *source == table && column.name == *key)
        };
        !keys.is_empty() && keys.iter().all(selected)
    };
    let result = sources.iter().map(|source| match source {
        Err(problem) => ResultColumn {
            source: None,
            problem: Some(*problem),
        },
        Ok((index, column)) => ResultColumn {
            source: Some(Source {
                table: tables[*index].from.table.clone().unwrap_or_default(),
                primary_key: tables[*index].keys.contains(&column.name),
                column: column.clone(),
            }),
            problem: (!has_key(*index)).then_some(Problem::NoPrimaryKey),
        },
    });
    result.collect()
}

fn find(item: Option<&Item>, tables: &[Known]) -> Result<(usize, Column), Problem> {
    let Some(Item::Column { table, name, .. }) = item else {
        return Err(Problem::NoColumn);
    };
    let column = |known: &Known| {
        let exact = known.columns.iter().find(|column| column.name == *name);
        let any_case = || {
            let same = |column: &&Column| column.name.eq_ignore_ascii_case(name);
            known.columns.iter().find(same)
        };
        exact.or_else(any_case).cloned()
    };
    if table.is_empty() {
        let found = tables.iter().enumerate();
        let mut found = found.filter_map(|(index, known)| Some((index, column(known)?)));
        return found.next().ok_or(Problem::NoTable);
    }
    let index = tables.iter().position(|known| known.from.is_named(table));
    let index = index.ok_or(Problem::NoTable)?;
    match column(&tables[index]) {
        Some(column) => Ok((index, column)),
        None => Err(Problem::NoColumn),
    }
}

/// Puts the columns of the tables in place of `*`.
fn expand(select: &Select, tables: &[Known]) -> Vec<Item> {
    let mut items = Vec::new();
    for item in &select.items {
        let Item::All(table) = item else {
            items.push(item.clone());
            continue;
        };
        for known in tables {
            if !table.is_empty() && !known.from.is_named(table) {
                continue;
            }
            if known.from.table.is_none() {
                // A part of the query with unknown columns.
                items.push(Item::Other);
            }
            items.extend(known.columns.iter().map(|column| Item::Column {
                table: known.from.names(),
                name: column.name.clone(),
                alias: None,
            }));
        }
    }
    items
}

#[derive(Debug, Default)]
struct Select {
    items: Vec<Item>,
    tables: Vec<From>,
}

#[derive(Clone, Debug, PartialEq)]
enum Item {
    /// `*` or `table.*`.
    All(Vec<String>),
    Column {
        /// The table or its alias, with the schema if it is written.
        table: Vec<String>,
        name: String,
        alias: Option<String>,
    },
    Other,
}

#[derive(Debug, PartialEq)]
struct From {
    /// `None` for a subquery and the like.
    table: Option<TableRef>,
    alias: Option<String>,
}

impl From {
    fn names(&self) -> Vec<String> {
        match (&self.alias, &self.table) {
            (Some(alias), _) => vec![alias.clone()],
            (None, Some(table)) => table.schema.iter().chain([&table.name]).cloned().collect(),
            (None, None) => Vec::new(),
        }
    }

    fn is_named(&self, name: &[String]) -> bool {
        let names = self.names();
        // A table with a schema can be named without it.
        names.len() >= name.len()
            && std::iter::zip(names.iter().rev(), name.iter().rev())
                .all(|(a, b)| a.eq_ignore_ascii_case(b))
    }
}

const AFTER_FROM: &[&str] = &[
    "WHERE", "GROUP", "HAVING", "ORDER", "LIMIT", "OFFSET", "FETCH", "FOR", "WINDOW", "INTO",
];
const JOINS: &[&str] = &[
    "JOIN",
    "INNER",
    "LEFT",
    "RIGHT",
    "FULL",
    "OUTER",
    "CROSS",
    "NATURAL",
    "ON",
    "USING",
    "AS",
    "STRAIGHT_JOIN",
    "USE",
    "FORCE",
    "IGNORE",
    "TABLESAMPLE",
    "INDEXED",
    "NOT",
    "PARTITION",
];

/// Reads the columns and tables of a query. `None` if they cannot be edited.
fn parse(dialect: Dialect, sql: &str) -> Option<Select> {
    let tokens = statement::tokens(dialect, sql);
    let end = tokens.iter().position(|token| token.is_symbol(";"));
    let tokens = &tokens[..end.unwrap_or(tokens.len())];
    let mut depth = 0_usize;
    // The tokens outside of parentheses. What is inside becomes one `(`.
    let mut outer = Vec::new();
    for token in tokens {
        if token.is_symbol("(") || token.is_symbol("[") {
            if depth == 0 {
                outer.push(token);
            }
            depth += 1;
        } else if token.is_symbol(")") || token.is_symbol("]") {
            depth = depth.saturating_sub(1);
        } else if depth == 0 {
            outer.push(token);
        }
    }
    if outer
        .iter()
        .any(|token| token.is_any(&["UNION", "INTERSECT", "EXCEPT"]))
    {
        return None;
    }
    let start = outer.iter().position(|token| token.is("SELECT"))?;
    // Names from `WITH` hide tables.
    let with = outer[..start].iter().filter_map(|token| token.name());
    let with = with.collect::<Vec<_>>();
    let body = &outer[start + 1..];
    let from = body.iter().position(|token| token.is("FROM"));
    let list = &body[..from.unwrap_or(body.len())];
    let items = list.split(|token| token.is_symbol(",")).map(item).collect();
    let mut tables = from.map_or_else(Vec::new, |from| from_tables(&body[from + 1..]));
    for from in &mut tables {
        let hidden = |table: &TableRef| {
            table.schema.is_none()
                && with
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&table.name))
        };
        if from.table.as_ref().is_some_and(hidden) {
            let table = from.table.take().map(|table| table.name);
            from.alias = from.alias.take().or(table);
        }
    }
    Some(Select { items, tables })
}

fn item(mut tokens: &[&Token]) -> Item {
    while tokens
        .first()
        .is_some_and(|token| token.is_any(&["DISTINCT", "ALL", "SQL_CALC_FOUND_ROWS"]))
    {
        tokens = &tokens[1..];
    }
    let (mut path, mut rest) = path(tokens);
    if let [star] = rest
        && star.is_symbol("*")
        && (path.is_empty() || tokens[tokens.len() - 2].is_symbol("."))
    {
        return Item::All(path);
    }
    if rest.first().is_some_and(|token| token.is("AS")) {
        rest = &rest[1..];
    }
    let alias = match rest {
        [] => None,
        // MySQL takes text as an alias.
        [alias] if alias.kind == TokenKind::Text => {
            Some(alias.text[1..alias.text.len() - 1].into())
        }
        [alias] => match alias.name() {
            Some(alias) => Some(alias),
            None => return Item::Other,
        },
        _ => return Item::Other,
    };
    match path.pop() {
        Some(name) => Item::Column {
            table: path,
            name,
            alias,
        },
        None => Item::Other,
    }
}

/// A name with dots. A dot at the end is skipped.
fn path<'a, 'b>(mut tokens: &'a [&'b Token<'b>]) -> (Vec<String>, &'a [&'b Token<'b>]) {
    let mut path = Vec::new();
    while let Some(name) = tokens.first().and_then(|token| token.name()) {
        path.push(name);
        tokens = &tokens[1..];
        match tokens.first() {
            Some(token) if token.is_symbol(".") => tokens = &tokens[1..],
            _ => break,
        }
    }
    (path, tokens)
}

fn from_tables<'a>(mut tokens: &[&'a Token<'a>]) -> Vec<From> {
    let end = tokens.iter().position(|token| token.is_any(AFTER_FROM));
    tokens = &tokens[..end.unwrap_or(tokens.len())];
    let mut tables = Vec::new();
    let mut expected = true;
    while let Some(token) = tokens.first() {
        if !expected {
            expected = token.is_symbol(",") || token.is_any(&["JOIN", "STRAIGHT_JOIN"]);
            tokens = &tokens[1..];
            continue;
        }
        if token.is_any(&["LATERAL", "ONLY"]) {
            tokens = &tokens[1..];
            continue;
        }
        expected = false;
        let (mut names, rest) = path(tokens);
        tokens = rest;
        let is_call = tokens.first().is_some_and(|token| token.is_symbol("("));
        if is_call {
            tokens = &tokens[1..];
        } else if names.is_empty() {
            tokens = &tokens[1..];
            continue;
        }
        let table = names.pop().filter(|_| !is_call);
        let table = table.map(|name| TableRef::new(names.last().map(String::as_str), &name));
        if tokens.first().is_some_and(|token| token.is("AS")) {
            tokens = &tokens[1..];
        }
        let alias = tokens.first().filter(|token| !token.is_any(JOINS));
        let alias = alias.and_then(|token| token.name());
        tables.push(From { table, alias });
    }
    tables
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str) -> Column {
        Column {
            name: name.into(),
            ..Column::default()
        }
    }

    /// Describes each result column as `table.column`, with `*` if editable.
    fn check(sql: &str, fields: &[&str]) -> Vec<String> {
        let select = parse(Dialect::Postgres, sql).unwrap_or_default();
        let tables = select.tables.iter().map(|from| {
            let names: &[&str] = match &from.table {
                Some(table) if table.name == "people" => &["id", "name", "updated"],
                Some(table) if table.name == "jobs" => &["id", "title", "updated"],
                _ => &[],
            };
            Known {
                from,
                columns: names.iter().map(|name| column(name)).collect(),
                keys: names
                    .first()
                    .map(|name| name.to_string())
                    .into_iter()
                    .collect(),
            }
        });
        let fields = fields.iter().map(|name| Field {
            name: name.to_string(),
            ..Field::default()
        });
        let columns = link(
            &select,
            &tables.collect::<Vec<_>>(),
            &fields.collect::<Vec<_>>(),
        );
        let describe = |column: ResultColumn| {
            let editable = if column.is_editable() { "*" } else { "" };
            match (column.source, column.problem) {
                (Some(source), _) => {
                    format!("{}.{}{editable}", source.table.name, source.column.name)
                }
                (None, problem) => format!("{:?}", problem.unwrap()),
            }
        };
        columns.into_iter().map(describe).collect()
    }

    #[test]
    fn links_columns_of_one_table() {
        assert_eq!(
            check(
                "select * from people where id = 1;",
                &["id", "name", "updated"]
            ),
            ["people.id", "people.name*", "people.updated*"]
        );
        assert_eq!(
            check(
                "select \"id\", \"name\" as n from public.\"people\"",
                &["id", "n"]
            ),
            ["people.id", "people.name*"]
        );
        assert_eq!(check("select name from people", &["name"]), ["people.name"]);
        assert_eq!(
            check(
                "select id, upper(name) as name, name from people",
                &["id", "name", "name"]
            ),
            ["people.id", "NoColumn", "people.name*"]
        );
        assert_eq!(
            check(
                "select id, count(*), 1 + 1 from people",
                &["id", "count", "?column?"]
            ),
            ["people.id", "NoColumn", "NoColumn"]
        );
    }

    #[test]
    fn links_columns_of_a_join() {
        let sql = "select p.*, j.id, j.updated from people p left join jobs as j on j.id = p.id";
        assert_eq!(
            check(sql, &["id", "name", "updated", "id", "updated"]),
            [
                "people.id",
                "people.name*",
                "people.updated*",
                "jobs.id",
                "jobs.updated*"
            ]
        );
        // `USING` returns one `id`, so names decide.
        let sql = "select * from people join jobs using (id)";
        assert_eq!(
            check(sql, &["id", "name", "updated", "title", "updated"]),
            [
                "people.id",
                "people.name*",
                "people.updated*",
                "jobs.title",
                "jobs.updated"
            ]
        );
    }

    #[test]
    fn does_not_link_other_queries() {
        for sql in [
            "select id, name from people union select id, title from jobs",
            "with people as (select 1 as id, 2 as name) select id, name from people",
            "select id, name from (select * from people) x",
            "select id, name from people(1)",
        ] {
            assert_eq!(
                check(sql, &["id", "name"])
                    .join(" ")
                    .replace("NoColumn", "NoTable"),
                "NoTable NoTable",
                "{sql}"
            );
        }
    }
}
