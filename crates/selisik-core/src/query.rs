//! Saving queries, their earlier versions, the history, and formatter presets.

use crate::Result;
use crate::database::Database;
use rusqlite::{OptionalExtension as _, named_params};
use serde_json::Value;

const NOW: &str = "strftime('%Y-%m-%d %H:%M:%f', 'now')";

/// A saved query with its text.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedQuery {
    pub id: i64,
    pub folder_id: Option<i64>,
    pub title: String,
    pub text: String,
    /// The local time of the last change, as `2026-01-31 13:05:09`.
    pub updated_at: String,
}

/// How a saved query was after a change.
#[derive(Clone, Debug, PartialEq)]
pub struct QueryVersion {
    pub id: i64,
    pub text: String,
    /// Only if it was changed.
    pub new_title: Option<String>,
    pub age_seconds: i64,
    /// In local time, as `2026-01-31 13:05:09`.
    pub created_at: String,
}

/// Named options for the SQL formatter.
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub id: i64,
    pub name: String,
    pub config: Value,
    /// Cannot be deleted.
    pub built_in: bool,
}

fn excerpt(text: &str) -> String {
    text.trim().chars().take(250).collect()
}

impl Database {
    /// Adds a query, or changes the one with the id. Returns its id. Each
    /// change of the title or text is kept as a version.
    pub fn save_query(
        &self,
        id: Option<i64>,
        title: &str,
        text: &str,
        folder: Option<i64>,
    ) -> Result<i64> {
        let id = self.sql.query_row(
            &format!(
                "INSERT INTO saved_query (id, title, text, excerpt, folder_id, position)
                 VALUES (:id, :title, :text, :excerpt, :folder,
                         (SELECT coalesce(max(position), 0) + 1 FROM saved_query))
                 ON CONFLICT (id) DO UPDATE SET
                   title = excluded.title, text = excluded.text, excerpt = excluded.excerpt,
                   folder_id = excluded.folder_id, updated_at = {NOW}
                 RETURNING id"
            ),
            named_params! {
                ":id": id, ":title": title, ":text": text, ":excerpt": excerpt(text),
                ":folder": folder,
            },
            |row| row.get(0),
        )?;
        Ok(id)
    }

    /// `None` if it was deleted.
    pub fn saved_query(&self, id: i64) -> Result<Option<SavedQuery>> {
        let query = self.sql.query_row(
            "SELECT id, folder_id, title, text, datetime(updated_at, 'localtime')
             FROM saved_query WHERE id = ?",
            [id],
            |row| {
                Ok(SavedQuery {
                    id: row.get(0)?,
                    folder_id: row.get(1)?,
                    title: row.get(2)?,
                    text: row.get(3)?,
                    updated_at: row.get::<_, Option<_>>(4)?.unwrap_or_default(),
                })
            },
        );
        Ok(query.optional()?)
    }

    pub fn move_query(&self, id: i64, folder: Option<i64>) -> Result<()> {
        let sql = "UPDATE saved_query SET folder_id = ? WHERE id = ?";
        self.sql.execute(sql, (folder, id))?;
        Ok(())
    }

    /// Deletes a query with its versions. Tabs that show it keep its text.
    pub fn delete_query(&self, id: i64) -> Result<()> {
        let sql = "DELETE FROM saved_query WHERE id = ?";
        self.sql.execute(sql, [id])?;
        Ok(())
    }

    /// The versions of a saved query, the last one first.
    pub fn query_versions(&self, query: i64) -> Result<Vec<QueryVersion>> {
        let mut statement = self.sql.prepare(
            "SELECT id, text, iif(action = 'update', title, NULL),
                    unixepoch('now') - unixepoch(created_at), datetime(created_at, 'localtime')
             FROM saved_query_edit WHERE query_id = ? ORDER BY id",
        )?;
        let mut rows = statement.query([query])?;
        let mut versions: Vec<QueryVersion> = Vec::new();
        while let Some(row) = rows.next()? {
            // Without a text, only the title was changed.
            let text = match row.get(1)? {
                Some(text) => text,
                None => versions
                    .last()
                    .map(|version| version.text.clone())
                    .unwrap_or_default(),
            };
            versions.push(QueryVersion {
                id: row.get(0)?,
                text,
                new_title: row.get(2)?,
                age_seconds: row.get::<_, Option<i64>>(3)?.unwrap_or(0).max(0),
                created_at: row.get::<_, Option<_>>(4)?.unwrap_or_default(),
            });
        }
        versions.reverse();
        Ok(versions)
    }

    /// Adds a query that was run to the history. Running the last one again
    /// only updates it.
    pub fn record_query(
        &self,
        connection: i64,
        database: Option<&str>,
        text: &str,
        rows: Option<u64>,
    ) -> Result<i64> {
        let last = self.sql.query_row(
            "SELECT id, text FROM query_history WHERE connection_id = ?
             ORDER BY created_at DESC, id DESC LIMIT 1",
            [connection],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        );
        let rows = rows.map(|rows| i64::try_from(rows).unwrap_or(i64::MAX));
        if let Some((id, _)) = last.optional()?.filter(|(_, last)| last == text) {
            let sql = format!(
                "UPDATE query_history SET record_count = ?, database = ?, created_at = {NOW},
                 updated_at = {NOW} WHERE id = ?"
            );
            self.sql.execute(&sql, (rows, database, id))?;
            return Ok(id);
        }
        self.sql.execute(
            "INSERT INTO query_history (connection_id, database, text, excerpt, status, record_count)
             VALUES (?, ?, ?, ?, 'completed', ?)",
            (connection, database, text, excerpt(text), rows),
        )?;
        Ok(self.sql.last_insert_rowid())
    }

    pub fn delete_history(&self, id: i64) -> Result<()> {
        let sql = "DELETE FROM query_history WHERE id = ?";
        self.sql.execute(sql, [id])?;
        Ok(())
    }

    pub fn presets(&self) -> Result<Vec<Preset>> {
        let sql = "SELECT id, name, config, built_in FROM formatter_preset ORDER BY id";
        let mut statement = self.sql.prepare(sql)?;
        let presets = statement.query_map([], |row| {
            let config: String = row.get(2)?;
            Ok(Preset {
                id: row.get(0)?,
                name: row.get(1)?,
                config: serde_json::from_str(&config).unwrap_or_default(),
                built_in: row.get(3)?,
            })
        })?;
        Ok(presets.collect::<rusqlite::Result<_>>()?)
    }

    pub fn add_preset(&self, name: &str, config: &Value) -> Result<i64> {
        let sql = "INSERT INTO formatter_preset (name, config) VALUES (?, ?)";
        self.sql.execute(sql, (name, config.to_string()))?;
        Ok(self.sql.last_insert_rowid())
    }

    pub fn update_preset(&self, id: i64, config: &Value) -> Result<()> {
        let sql =
            format!("UPDATE formatter_preset SET config = ?, updated_at = {NOW} WHERE id = ?");
        self.sql.execute(&sql, (config.to_string(), id))?;
        Ok(())
    }

    /// Does nothing to a built-in one.
    pub fn delete_preset(&self, id: i64) -> Result<()> {
        let sql = "DELETE FROM formatter_preset WHERE id = ? AND NOT built_in";
        self.sql.execute(sql, [id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::{ConnectionKind, SavedConnection};
    use crate::library::FolderKind;
    use serde_json::json;

    fn open() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let database = Database::open(dir.path()).unwrap();
        (dir, database)
    }

    #[test]
    fn keeps_versions_of_a_query() {
        let (_dir, database) = open();
        let id = database.save_query(None, "One", "select 1", None).unwrap();
        let save = |title, text| database.save_query(Some(id), title, text, None).unwrap();
        assert_eq!(save("One", "select 2"), id);
        save("Two", "select 2");
        // Changes nothing.
        save("Two", "select 2");
        let versions = database.query_versions(id).unwrap();
        let shown = versions
            .iter()
            .map(|version| (version.text.as_str(), version.new_title.as_deref()));
        assert_eq!(
            shown.collect::<Vec<_>>(),
            [
                ("select 2", Some("Two")),
                ("select 2", None),
                ("select 1", None)
            ]
        );
        assert_eq!(versions[0].created_at.len(), "2026-01-31 13:05:09".len());

        let folder = database.add_folder(FolderKind::Queries, "Mine", None);
        let folder = folder.unwrap();
        database.move_query(id, Some(folder)).unwrap();
        let query = database.saved_query(id).unwrap().unwrap();
        assert_eq!(
            (query.title.as_str(), query.folder_id),
            ("Two", Some(folder))
        );
        assert_eq!(database.query_versions(id).unwrap().len(), 3);
        database.delete_query(id).unwrap();
        assert_eq!(database.saved_query(id).unwrap(), None);
        assert!(database.query_versions(id).unwrap().is_empty());
    }

    #[test]
    fn records_history() {
        let (_dir, database) = open();
        let connection = SavedConnection::new(ConnectionKind::Sqlite);
        let connection = database.save_connection(&connection).unwrap();
        let record = |text, rows| database.record_query(connection, None, text, rows).unwrap();
        let first = record("select 1", Some(1));
        assert_eq!(record("select 1", Some(5)), first);
        let second = record("select 2", None);
        let history = database.query_history(connection, 9).unwrap();
        let shown = history.iter().map(|item| (item.id, item.record_count));
        assert_eq!(
            shown.collect::<Vec<_>>(),
            [(second, None), (first, Some(5))]
        );
        database.delete_history(second).unwrap();
        assert_eq!(database.query_history(connection, 9).unwrap().len(), 1);
    }

    #[test]
    fn keeps_presets() {
        let (_dir, database) = open();
        let presets = database.presets().unwrap();
        assert_eq!(presets[0].name, "bk-default");
        assert_eq!(presets[0].config["tabWidth"], 2);
        let id = database
            .add_preset("Mine", &json!({"tabWidth": 3}))
            .unwrap();
        assert!(database.add_preset("Mine", &json!({})).is_err());
        database.update_preset(id, &json!({"tabWidth": 8})).unwrap();
        let mine = database.presets().unwrap().pop().unwrap();
        assert_eq!(
            (mine.config["tabWidth"].as_i64(), mine.built_in),
            (Some(8), false)
        );
        for preset in [id, presets[0].id] {
            database.delete_preset(preset).unwrap();
        }
        assert_eq!(database.presets().unwrap(), presets);
    }
}
