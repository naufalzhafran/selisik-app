//! Selisik's own database, `selisik.db`.

use crate::crypto::Encryptor;
use crate::{Error, Result, paths};
use rusqlite::{Connection, OptionalExtension as _, TransactionBehavior};
use std::path::Path;
use std::time::Duration;

pub const FILE: &str = "selisik.db";
pub(crate) const KEY_FILE: &str = "key";

/// Run in order, once each. Never change one that has been released.
const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/001_initial.sql"),
    include_str!("../migrations/002_diagram.sql"),
];

#[derive(Debug)]
pub struct Database {
    pub(crate) sql: Connection,
    pub(crate) encryptor: Encryptor,
}

impl Database {
    /// Where the tables of a diagram are, as JSON.
    pub fn diagram(&self, connection: i64, view: &str) -> Result<Option<String>> {
        let sql = "SELECT state FROM diagram WHERE connection_id = ? AND view = ?";
        let state = self
            .sql
            .query_row(sql, (connection, view), |row| row.get(0));
        Ok(state.optional()?)
    }

    pub fn save_diagram(&self, connection: i64, view: &str, state: &str) -> Result<()> {
        let sql = "INSERT INTO diagram (connection_id, view, state) VALUES (?, ?, ?)
                   ON CONFLICT DO UPDATE SET state = excluded.state";
        self.sql.execute(sql, (connection, view, state))?;
        Ok(())
    }

    /// The time where the user is, for the names of files.
    pub fn local_time(&self) -> Result<String> {
        let sql = "SELECT strftime('%Y-%m-%d_%H%M%S', 'now', 'localtime')";
        Ok(self.sql.query_row(sql, [], |row| row.get(0))?)
    }

    /// Opens the database in the data folder, creating or upgrading it if needed.
    pub fn open(data_dir: &Path) -> Result<Self> {
        paths::create_private_dir(data_dir)?;
        let encryptor = Encryptor::open(&data_dir.join(KEY_FILE))?;
        Self::open_file(&data_dir.join(FILE), encryptor)
    }

    pub(crate) fn open_file(path: &Path, encryptor: Encryptor) -> Result<Self> {
        let mut sql = Connection::open(path)?;
        sql.busy_timeout(Duration::from_secs(5))?;
        sql.pragma_update(None, "foreign_keys", true)?;
        migrate(&mut sql)?;
        Ok(Self { sql, encryptor })
    }
}

fn migrate(sql: &mut Connection) -> Result<()> {
    // Locks first, so two windows starting together don't both migrate.
    let transaction = sql.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: usize = transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > MIGRATIONS.len() {
        return Err(Error::NewerDatabase);
    }
    for (index, migration) in MIGRATIONS.iter().enumerate().skip(version) {
        transaction.execute_batch(migration)?;
        transaction.pragma_update(None, "user_version", index + 1)?;
        tracing::info!("Database upgraded to version {}", index + 1);
    }
    transaction.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::{ConnectionKind, SavedConnection};
    use serde_json::json;

    fn database() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let database = Database::open(dir.path()).unwrap();
        (dir, database)
    }

    #[test]
    fn reopens_without_changes_and_refuses_newer_files() {
        let (dir, database) = database();
        database
            .sql
            .execute_batch("PRAGMA user_version = 99")
            .unwrap();
        drop(database);
        let error = Database::open(dir.path()).unwrap_err();
        assert!(matches!(error, Error::NewerDatabase));
        let sql = Connection::open(dir.path().join(FILE)).unwrap();
        sql.pragma_update(None, "user_version", MIGRATIONS.len())
            .unwrap();
        Database::open(dir.path()).unwrap();
    }

    #[test]
    fn saves_connections_with_encrypted_passwords() {
        let (dir, database) = database();
        let mut connection = SavedConnection {
            name: "Shop".into(),
            username: Some("ada".into()),
            password: Some("secret".into()),
            options: json!({"a": 1}),
            ..SavedConnection::new(ConnectionKind::Postgres)
        };
        connection.id = Some(database.save_connection(&connection).unwrap());
        assert_eq!(database.connections().unwrap(), [connection.clone()]);
        let stored: String = database
            .sql
            .query_row("SELECT password FROM connection", [], |row| row.get(0))
            .unwrap();
        assert!(!stored.contains("secret"));

        // The key on disk still opens it after a restart.
        drop(database);
        let database = Database::open(dir.path()).unwrap();
        let id = connection.id.unwrap();
        assert_eq!(database.connection(id).unwrap(), Some(connection.clone()));

        connection.remember_password = false;
        assert_eq!(database.save_connection(&connection).unwrap(), id);
        let saved = database.connection(id).unwrap().unwrap();
        assert_eq!(saved.password, None);

        database.delete_connection(id).unwrap();
        assert_eq!(database.connection(id).unwrap(), None);
    }

    #[test]
    fn records_edits_of_saved_queries() {
        let (_dir, database) = database();
        let sql = &database.sql;
        sql.execute_batch(
            "INSERT INTO saved_query (title, text) VALUES ('A', 'select 1');
             UPDATE saved_query SET text = 'select 2';
             UPDATE saved_query SET position = 3;",
        )
        .unwrap();
        let mut statement = sql
            .prepare("SELECT action, title, text, previous_id FROM saved_query_edit ORDER BY id")
            .unwrap();
        let edits: Vec<(String, Option<String>, String, Option<i64>)> = statement
            .query_map([], |row| row.try_into())
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            edits,
            [
                ("create".into(), Some("A".into()), "select 1".into(), None),
                ("update".into(), None, "select 2".into(), Some(1)),
            ]
        );
    }
}
