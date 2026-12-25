//! Builds SQL text. Nothing here needs a connection.

mod alter;
mod changes;
mod dialect;
mod select;

pub use alter::{alter_indexes, alter_partitions, alter_relations, alter_table, create_table};
pub use changes::{changes, delete, insert, select_updated, update, upsert};
pub use dialect::Dialect;
pub use select::{condition_text, count, name_filter, select};

/// Statements as one script, or `None` if there are none.
pub(crate) fn script(statements: Vec<String>) -> Option<String> {
    if statements.is_empty() {
        return None;
    }
    let mut script = statements.join(";");
    script.push(';');
    Some(script)
}
