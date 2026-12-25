//! Open tabs, and the saved queries and history they can show.

use crate::Result;
use crate::database::Database;
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use rusqlite::{OptionalExtension as _, Row, named_params};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TabKind {
    Query,
    Shell,
    Table,
    TableProperties,
    TableBuilder,
    Backup,
    Restore,
    ImportExport,
    ImportTable,
    ErDiagram,
    Settings,
}

impl TabKind {
    const ALL: [Self; 11] = [
        Self::Query,
        Self::Shell,
        Self::Table,
        Self::TableProperties,
        Self::TableBuilder,
        Self::Backup,
        Self::Restore,
        Self::ImportExport,
        Self::ImportTable,
        Self::ErDiagram,
        Self::Settings,
    ];

    /// How the kind is stored. Same names as the Electron app.
    pub fn id(self) -> &'static str {
        match self {
            Self::Query => "query",
            Self::Shell => "shell",
            Self::Table => "table",
            Self::TableProperties => "table-properties",
            Self::TableBuilder => "table-builder",
            Self::Backup => "backup",
            Self::Restore => "restore",
            Self::ImportExport => "import-export-database",
            Self::ImportTable => "import-table",
            Self::ErDiagram => "er-diagram",
            Self::Settings => "settings",
        }
    }
}

impl FromSql for TabKind {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let id = value.as_str()?;
        Self::ALL
            .into_iter()
            .find(|kind| kind.id() == id)
            .ok_or_else(|| FromSqlError::Other(format!("unknown tab type {id}").into()))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    /// Negative for a tab that is not saved, because its connection is not.
    pub id: i64,
    pub kind: TabKind,
    pub title: String,
    /// Shown after the title, such as `all`.
    pub title_scope: Option<String>,
    pub position: f64,
    pub active: bool,
    pub saved_query_id: Option<i64>,
    pub history_id: Option<i64>,
    pub unsaved_changes: bool,
    pub unsaved_text: Option<String>,
    pub schema: Option<String>,
    pub entity: Option<String>,
    pub entity_kind: Option<String>,
    pub filters: Option<Value>,
    pub context: Option<Value>,
}

impl Tab {
    pub fn new(kind: TabKind, title: impl Into<String>) -> Self {
        Self {
            id: 0,
            kind,
            title: title.into(),
            title_scope: None,
            position: 0.,
            active: false,
            saved_query_id: None,
            history_id: None,
            unsaved_changes: false,
            unsaved_text: None,
            schema: None,
            entity: None,
            entity_kind: None,
            filters: None,
            context: None,
        }
    }

    /// Whether both show the same thing, so that only one should be open.
    /// The rows and the structure of a table are two views of one tab.
    pub fn same_content(&self, other: &Self) -> bool {
        let views = [TabKind::Table, TabKind::TableProperties];
        let both = views.contains(&self.kind) && views.contains(&other.kind);
        (both || self.kind == other.kind)
            && match self.kind {
                TabKind::Table
                | TabKind::TableProperties
                | TabKind::ImportTable
                | TabKind::ErDiagram => {
                    (&self.schema, &self.entity) == (&other.schema, &other.entity)
                }
                TabKind::Query => {
                    (self.saved_query_id.is_some() && self.saved_query_id == other.saved_query_id)
                        || (self.history_id.is_some() && self.history_id == other.history_id)
                }
                TabKind::Backup
                | TabKind::Restore
                | TabKind::ImportExport
                | TabKind::Settings
                | TabKind::TableBuilder => true,
                TabKind::Shell => false,
            }
    }

    /// Changes to another view of the same thing.
    pub fn show_as(&mut self, kind: TabKind) {
        if self.kind != kind {
            self.kind = kind;
            // So that it is written, although it did not move.
            self.position = 0.;
        }
    }

    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        let json = |name| -> rusqlite::Result<Option<Value>> {
            let text: Option<String> = row.get(name)?;
            Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
        };
        Ok(Self {
            id: row.get("id")?,
            kind: row.get("kind")?,
            title: row.get("title")?,
            title_scope: row.get("title_scope")?,
            position: row.get("position")?,
            active: row.get("active")?,
            saved_query_id: row.get("saved_query_id")?,
            history_id: row.get("history_id")?,
            unsaved_changes: row.get("unsaved_changes")?,
            unsaved_text: row.get("unsaved_text")?,
            schema: row.get("schema")?,
            entity: row.get("entity")?,
            entity_kind: row.get("entity_kind")?,
            filters: json("filters")?,
            context: json("context")?,
        })
    }
}

/// A saved query or an entry of the history, without its whole text.
#[derive(Clone, Debug, PartialEq)]
pub struct QueryItem {
    pub id: i64,
    pub folder_id: Option<i64>,
    /// The title, or the start of the text.
    pub title: String,
    pub age_seconds: i64,
    /// How many rows the query returned. History only.
    pub record_count: Option<i64>,
}

const EXCERPT: &str = "trim(coalesce(excerpt, substr(text, 1, 250)))";

impl Database {
    /// The open tabs of a connection, in order.
    pub fn tabs(&self, connection: i64) -> Result<Vec<Tab>> {
        let mut statement = self.sql.prepare(
            "SELECT * FROM tab WHERE connection_id = ? AND closed_at IS NULL
             ORDER BY position, id",
        )?;
        let tabs = statement.query_map([connection], Tab::from_row)?;
        Ok(tabs.collect::<rusqlite::Result<_>>()?)
    }

    /// Adds or updates an open tab, and returns its id.
    pub fn save_tab(&self, connection: i64, tab: &Tab) -> Result<i64> {
        let json = |value: &Option<Value>| value.as_ref().map(Value::to_string);
        let id = self.sql.query_row(
            "INSERT INTO tab (
               id, connection_id, kind, title, title_scope, position, active, saved_query_id,
               history_id, unsaved_changes, unsaved_text, schema, entity, entity_kind,
               filters, context, last_active_at
             ) VALUES (
               :id, :connection_id, :kind, :title, :title_scope, :position, :active,
               :saved_query_id, :history_id, :unsaved_changes, :unsaved_text, :schema, :entity,
               :entity_kind, :filters, :context,
               iif(:active, strftime('%Y-%m-%d %H:%M:%f', 'now'), NULL)
             ) ON CONFLICT (id) DO UPDATE SET
               kind = excluded.kind, title = excluded.title, title_scope = excluded.title_scope,
               position = excluded.position, active = excluded.active,
               saved_query_id = excluded.saved_query_id, history_id = excluded.history_id,
               unsaved_changes = excluded.unsaved_changes, unsaved_text = excluded.unsaved_text,
               schema = excluded.schema, entity = excluded.entity,
               entity_kind = excluded.entity_kind, filters = excluded.filters,
               context = excluded.context, closed_at = NULL,
               last_active_at = coalesce(excluded.last_active_at, last_active_at),
               updated_at = strftime('%Y-%m-%d %H:%M:%f', 'now')
             RETURNING id",
            named_params! {
                ":id": (tab.id > 0).then_some(tab.id),
                ":connection_id": connection,
                ":kind": tab.kind.id(),
                ":title": tab.title,
                ":title_scope": tab.title_scope,
                ":position": tab.position,
                ":active": tab.active,
                ":saved_query_id": tab.saved_query_id,
                ":history_id": tab.history_id,
                ":unsaved_changes": tab.unsaved_changes,
                ":unsaved_text": tab.unsaved_text,
                ":schema": tab.schema,
                ":entity": tab.entity,
                ":entity_kind": tab.entity_kind,
                ":filters": json(&tab.filters),
                ":context": json(&tab.context),
            },
            |row| row.get(0),
        )?;
        Ok(id)
    }

    /// Closes tabs. They can be reopened.
    pub fn close_tabs(&self, ids: &[i64]) -> Result<()> {
        let transaction = self.sql.unchecked_transaction()?;
        // One time for all, so that their order does not depend on how fast it goes.
        let now: String =
            transaction.query_row("SELECT strftime('%Y-%m-%d %H:%M:%f', 'now')", [], |row| {
                row.get(0)
            })?;
        for id in ids {
            transaction.execute(
                "UPDATE tab SET active = 0, closed_at = ? WHERE id = ?",
                (&now, id),
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Closed tabs of a connection, the last one first.
    pub fn closed_tabs(&self, connection: i64, limit: usize) -> Result<Vec<Tab>> {
        let mut statement = self.sql.prepare(
            "SELECT * FROM tab WHERE connection_id = ? AND closed_at IS NOT NULL
             ORDER BY closed_at DESC, id DESC LIMIT ?",
        )?;
        let tabs = statement.query_map((connection, limit), Tab::from_row)?;
        Ok(tabs.collect::<rusqlite::Result<_>>()?)
    }

    /// How the columns of a grid are laid out. `grid` names the grid, such as
    /// `db-shop.schema-public.table-orders`.
    pub fn grid_layout(&self, connection: i64, grid: &str) -> Result<Option<Value>> {
        let sql = "SELECT data FROM grid_layout
                   WHERE connection_id = ? AND grid = ? AND kind = 'columns'";
        let data = self
            .sql
            .query_row(sql, (connection, grid), |row| row.get::<_, String>(0));
        Ok(data
            .optional()?
            .and_then(|data| serde_json::from_str(&data).ok()))
    }

    pub fn save_grid_layout(&self, connection: i64, grid: &str, layout: &Value) -> Result<()> {
        self.sql.execute(
            "INSERT INTO grid_layout (connection_id, grid, kind, data) VALUES (?, ?, 'columns', ?)
             ON CONFLICT DO UPDATE SET data = excluded.data",
            (connection, grid, layout.to_string()),
        )?;
        Ok(())
    }

    pub fn saved_queries(&self) -> Result<Vec<QueryItem>> {
        self.query_items(
            "SELECT id, folder_id, title, unixepoch('now') - unixepoch(created_at), NULL
             FROM saved_query ORDER BY position, id",
            [],
        )
    }

    pub fn saved_query_text(&self, id: i64) -> Result<String> {
        let sql = "SELECT text FROM saved_query WHERE id = ?";
        Ok(self.sql.query_row(sql, [id], |row| row.get(0))?)
    }

    /// The latest queries of a connection, the last one first.
    pub fn query_history(&self, connection: i64, limit: usize) -> Result<Vec<QueryItem>> {
        self.query_items(
            &format!(
                "SELECT id, NULL, {EXCERPT}, unixepoch('now') - unixepoch(created_at), record_count
                 FROM query_history WHERE connection_id = ? ORDER BY created_at DESC, id DESC
                 LIMIT ?"
            ),
            (connection, limit),
        )
    }

    pub fn history_text(&self, id: i64) -> Result<String> {
        let sql = "SELECT text FROM query_history WHERE id = ?";
        Ok(self.sql.query_row(sql, [id], |row| row.get(0))?)
    }

    fn query_items(&self, sql: &str, params: impl rusqlite::Params) -> Result<Vec<QueryItem>> {
        let mut statement = self.sql.prepare(sql)?;
        let items = statement.query_map(params, |row| {
            Ok(QueryItem {
                id: row.get(0)?,
                folder_id: row.get(1)?,
                title: row.get(2)?,
                age_seconds: row.get::<_, Option<i64>>(3)?.unwrap_or(0).max(0),
                record_count: row.get(4)?,
            })
        })?;
        Ok(items.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::{ConnectionKind, SavedConnection};
    use serde_json::json;

    #[test]
    fn keeps_tabs_and_reopens_closed_ones() {
        let dir = tempfile::tempdir().unwrap();
        let database = Database::open(dir.path()).unwrap();
        let connection = SavedConnection::new(ConnectionKind::Sqlite);
        let connection = database.save_connection(&connection).unwrap();
        let mut query = Tab {
            unsaved_text: Some("select 1".into()),
            position: 2.,
            ..Tab::new(TabKind::Query, "Query #1")
        };
        let mut table = Tab {
            entity: Some("orders".into()),
            filters: Some(json!([{"field": "id"}])),
            active: true,
            ..Tab::new(TabKind::Table, "orders")
        };
        query.id = database.save_tab(connection, &query).unwrap();
        table.id = database.save_tab(connection, &table).unwrap();
        assert_eq!(
            database.tabs(connection).unwrap(),
            [table.clone(), query.clone()]
        );

        table.active = false;
        database.close_tabs(&[table.id, query.id]).unwrap();
        assert!(database.tabs(connection).unwrap().is_empty());
        let closed = database.closed_tabs(connection, 9).unwrap();
        assert_eq!(closed, [table.clone(), query]);
        assert_eq!(database.save_tab(connection, &table).unwrap(), table.id);
        assert_eq!(database.tabs(connection).unwrap(), [table.clone()]);

        // Another view of the table is kept as well.
        table.show_as(TabKind::TableProperties);
        database.save_tab(connection, &table).unwrap();
        assert_eq!(database.tabs(connection).unwrap(), [table]);
    }

    #[test]
    fn keeps_grid_layouts() {
        let dir = tempfile::tempdir().unwrap();
        let database = Database::open(dir.path()).unwrap();
        let connection = SavedConnection::new(ConnectionKind::Sqlite);
        let connection = database.save_connection(&connection).unwrap();
        assert_eq!(database.grid_layout(connection, "orders").unwrap(), None);
        for width in [100, 200] {
            let layout = json!([{"field": "id", "width": width}]);
            let saved = database.save_grid_layout(connection, "orders", &layout);
            saved.unwrap();
            let read = database.grid_layout(connection, "orders").unwrap();
            assert_eq!(read, Some(layout));
        }
    }

    #[test]
    fn finds_tabs_with_the_same_content() {
        let table = |name: &str| Tab {
            entity: Some(name.into()),
            ..Tab::new(TabKind::Table, name)
        };
        assert!(table("a").same_content(&table("a")));
        assert!(!table("a").same_content(&table("b")));
        let mut structure = table("a");
        structure.kind = TabKind::TableProperties;
        assert!(table("a").same_content(&structure));
        assert!(!table("b").same_content(&structure));
        let query = Tab::new(TabKind::Query, "Query #1");
        assert!(!query.same_content(&query));
    }

    #[test]
    fn lists_queries() {
        let dir = tempfile::tempdir().unwrap();
        let database = Database::open(dir.path()).unwrap();
        let connection = SavedConnection::new(ConnectionKind::Sqlite);
        let connection = database.save_connection(&connection).unwrap();
        database
            .sql
            .execute_batch(
                "INSERT INTO saved_query (title, text) VALUES ('Orders', 'select 1');
                 INSERT INTO query_history (connection_id, text, status, record_count)
                 VALUES (1, ' select 2', 'completed', 5), (NULL, 'select 3', 'completed', 1);",
            )
            .unwrap();
        let saved = database.saved_queries().unwrap();
        assert_eq!(saved[0].title, "Orders");
        assert_eq!(database.saved_query_text(saved[0].id).unwrap(), "select 1");
        let history = database.query_history(connection, 10).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(
            (history[0].title.as_str(), history[0].record_count),
            ("select 2", Some(5))
        );
        assert_eq!(database.history_text(history[0].id).unwrap(), " select 2");
    }
}
