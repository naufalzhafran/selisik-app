//! Reads the results of queries on a database's own tables.

use crate::{ForeignKey, Rows, TableRef, Value};
use std::str::FromStr;

/// A row where every value is read by its column name, whatever its type.
/// Letter case is ignored, because it differs between versions of MySQL.
#[derive(Clone, Copy)]
pub(crate) struct TextRow<'a> {
    rows: &'a Rows,
    index: usize,
}

pub(crate) fn text_rows(rows: &Rows) -> impl Iterator<Item = TextRow<'_>> {
    (0..rows.rows.len()).map(move |index| TextRow { rows, index })
}

impl TextRow<'_> {
    pub fn get(&self, column: &str) -> Option<String> {
        let fields = &self.rows.fields;
        let same = |name: &str| name.eq_ignore_ascii_case(column);
        let at = fields.iter().position(|field| same(&field.name))?;
        match &self.rows.rows[self.index][at] {
            Value::Null => None,
            Value::Bytes(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
            value => Some(value.to_string()),
        }
    }

    /// Like `get`, but without empty text.
    pub fn filled(&self, column: &str) -> Option<String> {
        self.get(column).filter(|text| !text.is_empty())
    }

    pub fn text(&self, column: &str) -> String {
        self.get(column).unwrap_or_default()
    }

    pub fn number<T: FromStr>(&self, column: &str) -> Option<T> {
        self.get(column)?.parse().ok()
    }

    pub fn flag(&self, column: &str) -> bool {
        let text = self.text(column).to_ascii_lowercase();
        ["t", "true", "1", "yes"].contains(&text.as_str())
    }
}

/// The first column of every row.
pub(crate) fn first_column(rows: &Rows) -> Vec<String> {
    let Some(field) = rows.fields.first() else {
        return Vec::new();
    };
    text_rows(rows).map(|row| row.text(&field.name)).collect()
}

/// Joins the rows of a composite key. There must be one row per column, in order.
pub(crate) fn foreign_keys(rows: &Rows) -> Vec<ForeignKey> {
    let mut keys: Vec<ForeignKey> = Vec::new();
    for row in text_rows(rows) {
        let name = row.text("constraint_name");
        let table =
            |schema: &str, table: &str| TableRef::new(row.get(schema).as_deref(), &row.text(table));
        let from = table("from_schema", "from_table");
        let to = table("to_schema", "to_table");
        let from_column = row.text("from_column");
        let to_column = row.text("to_column");
        let same = |key: &&mut ForeignKey| key.name == name && key.from == from && key.to == to;
        if let Some(key) = keys.iter_mut().find(same) {
            key.from_columns.push(from_column);
            key.to_columns.push(to_column);
            continue;
        }
        keys.push(ForeignKey {
            name,
            from,
            from_columns: vec![from_column],
            to,
            to_columns: vec![to_column],
            on_update: row.get("on_update"),
            on_delete: row.get("on_delete"),
        });
    }
    keys
}
