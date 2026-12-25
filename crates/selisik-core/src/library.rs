//! What belongs to saved connections: folders, pins, recent use and hidden items.

use crate::Result;
use crate::connection::{ConnectionKind, SavedConnection};
use crate::database::Database;
use rusqlite::{OptionalExtension, Row, named_params, params};

/// Which folders a function works on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FolderKind {
    Connections,
    Queries,
}

impl FolderKind {
    fn table(self) -> &'static str {
        match self {
            Self::Connections => "connection_folder",
            Self::Queries => "query_folder",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub name: String,
    pub expanded: bool,
}

/// A connection that was used, saved or not.
#[derive(Clone, Debug, PartialEq)]
pub struct RecentConnection {
    pub id: i64,
    /// Has the id of the saved connection, if there is one. Never a password.
    pub connection: SavedConnection,
    /// How long ago it was used.
    pub age_seconds: i64,
}

/// A table, view or routine. `kind` is the stored name, such as `table`,
/// `view`, `materialized-view` or `routine`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct EntityName {
    pub schema: Option<String>,
    pub name: String,
    pub kind: String,
}

impl EntityName {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            schema: row.get("schema")?,
            name: row.get("name")?,
            kind: row.get("kind")?,
        })
    }
}

const SAME_ENTITY: &str = "connection_id = :connection AND database = :database \
     AND schema IS :schema AND name = :name AND kind = :kind";

impl Database {
    pub fn folders(&self, kind: FolderKind) -> Result<Vec<Folder>> {
        let sql = format!(
            "SELECT id, parent_id, name, expanded FROM {} ORDER BY name COLLATE NOCASE, id",
            kind.table()
        );
        let mut statement = self.sql.prepare(&sql)?;
        let folders = statement.query_map([], |row| {
            Ok(Folder {
                id: row.get(0)?,
                parent_id: row.get(1)?,
                name: row.get(2)?,
                expanded: row.get(3)?,
            })
        })?;
        Ok(folders.collect::<rusqlite::Result<_>>()?)
    }

    pub fn add_folder(&self, kind: FolderKind, name: &str, parent: Option<i64>) -> Result<i64> {
        let sql = format!(
            "INSERT INTO {} (name, parent_id) VALUES (?, ?)",
            kind.table()
        );
        self.sql.execute(&sql, params![name, parent])?;
        Ok(self.sql.last_insert_rowid())
    }

    pub fn rename_folder(&self, kind: FolderKind, id: i64, name: &str) -> Result<()> {
        let sql = format!("UPDATE {} SET name = ? WHERE id = ?", kind.table());
        self.sql.execute(&sql, params![name, id])?;
        Ok(())
    }

    pub fn expand_folder(&self, kind: FolderKind, id: i64, expanded: bool) -> Result<()> {
        let sql = format!("UPDATE {} SET expanded = ? WHERE id = ?", kind.table());
        self.sql.execute(&sql, params![expanded, id])?;
        Ok(())
    }

    /// Does nothing if the folder would end up inside itself.
    pub fn move_folder(&self, kind: FolderKind, id: i64, parent: Option<i64>) -> Result<()> {
        let table = kind.table();
        let sql = format!(
            "WITH RECURSIVE above (id) AS (
               SELECT :parent WHERE :parent IS NOT NULL
               UNION SELECT f.parent_id FROM {table} f JOIN above ON f.id = above.id
               WHERE f.parent_id IS NOT NULL
             )
             UPDATE {table} SET parent_id = :parent
             WHERE id = :id AND :id NOT IN (SELECT id FROM above)"
        );
        self.sql
            .execute(&sql, named_params! {":id": id, ":parent": parent})?;
        Ok(())
    }

    /// What was in the folder moves to the folder above it.
    pub fn delete_folder(&self, kind: FolderKind, id: i64) -> Result<()> {
        let table = kind.table();
        let items = match kind {
            FolderKind::Connections => "connection",
            FolderKind::Queries => "saved_query",
        };
        let above = format!("(SELECT parent_id FROM {table} WHERE id = ?1)");
        let transaction = self.sql.unchecked_transaction()?;
        for sql in [
            format!("UPDATE {items} SET folder_id = {above} WHERE folder_id = ?1"),
            format!("UPDATE {table} SET parent_id = {above} WHERE parent_id = ?1"),
            format!("DELETE FROM {table} WHERE id = ?1"),
        ] {
            transaction.execute(&sql, [id])?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Puts connections in a folder, or outside of all folders, in this order.
    pub fn place_connections(&self, ids: &[i64], folder: Option<i64>) -> Result<()> {
        let transaction = self.sql.unchecked_transaction()?;
        for (position, id) in ids.iter().enumerate() {
            transaction.execute(
                "UPDATE connection SET position = ?, folder_id = ? WHERE id = ?",
                params![position as f64, folder, id],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// The latest first, one for each connection.
    pub fn recent_connections(&self) -> Result<Vec<RecentConnection>> {
        let mut statement = self.sql.prepare(
            "SELECT *, unixepoch('now') - unixepoch(updated_at) AS age
             FROM recent_connection ORDER BY updated_at DESC, id DESC",
        )?;
        let mut rows = statement.query([])?;
        let mut recent = Vec::new();
        while let Some(row) = rows.next()? {
            let options: String = row.get("options")?;
            // Kinds of the Electron app that are no longer supported.
            let Ok(kind) = row.get::<_, ConnectionKind>("kind") else {
                continue;
            };
            recent.push(RecentConnection {
                id: row.get("id")?,
                age_seconds: row.get::<_, Option<i64>>("age")?.unwrap_or(0).max(0),
                connection: SavedConnection {
                    id: row.get("connection_id")?,
                    host: row.get("host")?,
                    port: row.get("port")?,
                    username: row.get("username")?,
                    database: row.get("database")?,
                    use_socket: row.get("use_socket")?,
                    socket_path: row.get("socket_path")?,
                    ssl: row.get("ssl")?,
                    ssl_ca_file: row.get("ssl_ca_file")?,
                    ssl_cert_file: row.get("ssl_cert_file")?,
                    ssl_key_file: row.get("ssl_key_file")?,
                    ssl_reject_unauthorized: row.get("ssl_reject_unauthorized")?,
                    read_only: row.get("read_only")?,
                    options: serde_json::from_str(&options).unwrap_or_default(),
                    ..SavedConnection::new(kind)
                },
            });
        }
        Ok(recent)
    }

    /// Remembers that a connection was used now.
    pub fn record_use(&self, connection: &SavedConnection) -> Result<()> {
        let transaction = self.sql.unchecked_transaction()?;
        let existing: Option<i64> = transaction
            .query_row(
                "SELECT id FROM recent_connection WHERE CASE
                   WHEN :connection_id IS NOT NULL THEN connection_id = :connection_id
                   ELSE connection_id IS NULL AND kind = :kind AND host IS :host
                     AND port IS :port AND username IS :username AND database IS :database
                     AND use_socket = :use_socket AND socket_path IS :socket_path
                 END",
                named_params! {
                    ":connection_id": connection.id,
                    ":kind": connection.kind.id(),
                    ":host": connection.host,
                    ":port": connection.port,
                    ":username": connection.username,
                    ":database": connection.database,
                    ":use_socket": connection.use_socket,
                    ":socket_path": connection.socket_path,
                },
                |row| row.get(0),
            )
            .optional()?;
        transaction.execute(
            "INSERT OR REPLACE INTO recent_connection (
               id, connection_id, kind, host, port, username, database, use_socket, socket_path,
               ssl, ssl_ca_file, ssl_cert_file, ssl_key_file, ssl_reject_unauthorized,
               read_only, options
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                existing,
                connection.id,
                connection.kind.id(),
                connection.host,
                connection.port,
                connection.username,
                connection.database,
                connection.use_socket,
                connection.socket_path,
                connection.ssl,
                connection.ssl_ca_file,
                connection.ssl_cert_file,
                connection.ssl_key_file,
                connection.ssl_reject_unauthorized,
                connection.read_only,
                connection.options.to_string(),
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn delete_recent(&self, id: i64) -> Result<()> {
        self.sql
            .execute("DELETE FROM recent_connection WHERE id = ?", [id])?;
        Ok(())
    }

    /// The ids of pinned connections, in order.
    pub fn pinned_connections(&self) -> Result<Vec<i64>> {
        let mut statement = self.sql.prepare(
            "SELECT connection_id FROM pinned_connection
             GROUP BY connection_id ORDER BY min(position), min(id)",
        )?;
        let ids = statement.query_map([], |row| row.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_pinned_connections(&self, ids: &[i64]) -> Result<()> {
        let transaction = self.sql.unchecked_transaction()?;
        transaction.execute("DELETE FROM pinned_connection", [])?;
        for (position, id) in ids.iter().enumerate() {
            transaction.execute(
                "INSERT INTO pinned_connection (connection_id, position) VALUES (?, ?)",
                params![id, position as f64],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// The pinned items of one database, in order.
    pub fn pinned_entities(&self, connection: i64, database: &str) -> Result<Vec<EntityName>> {
        let mut statement = self.sql.prepare(
            "SELECT schema, name, kind FROM pinned_entity
             WHERE connection_id = ? AND database = ? ORDER BY position, id",
        )?;
        let pins = statement.query_map(params![connection, database], EntityName::from_row)?;
        Ok(pins.collect::<rusqlite::Result<_>>()?)
    }

    /// Replaces the pinned items of one database.
    pub fn set_pinned_entities(
        &self,
        connection: i64,
        database: &str,
        pins: &[EntityName],
    ) -> Result<()> {
        let transaction = self.sql.unchecked_transaction()?;
        transaction.execute(
            "DELETE FROM pinned_entity WHERE connection_id = ? AND database = ?",
            params![connection, database],
        )?;
        for (position, pin) in pins.iter().enumerate() {
            transaction.execute(
                "INSERT INTO pinned_entity (connection_id, database, schema, name, kind, position)
                 VALUES (?, ?, ?, ?, ?, ?)",
                params![
                    connection,
                    database,
                    pin.schema,
                    pin.name,
                    pin.kind,
                    position as f64
                ],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn hidden_entities(&self, connection: i64, database: &str) -> Result<Vec<EntityName>> {
        let mut statement = self.sql.prepare(
            "SELECT schema, name, kind FROM hidden_entity
             WHERE connection_id = ? AND database = ? ORDER BY id",
        )?;
        let hidden = statement.query_map(params![connection, database], EntityName::from_row)?;
        Ok(hidden.collect::<rusqlite::Result<_>>()?)
    }

    pub fn hide_entity(
        &self,
        connection: i64,
        database: &str,
        entity: &EntityName,
        hide: bool,
    ) -> Result<()> {
        let sql = match hide {
            true => format!(
                "INSERT INTO hidden_entity (connection_id, database, schema, name, kind)
                 SELECT :connection, :database, :schema, :name, :kind
                 WHERE NOT EXISTS (SELECT 1 FROM hidden_entity WHERE {SAME_ENTITY})"
            ),
            false => format!("DELETE FROM hidden_entity WHERE {SAME_ENTITY}"),
        };
        self.sql.execute(
            &sql,
            named_params! {
                ":connection": connection,
                ":database": database,
                ":schema": entity.schema,
                ":name": entity.name,
                ":kind": entity.kind,
            },
        )?;
        Ok(())
    }

    pub fn hidden_schemas(&self, connection: i64, database: &str) -> Result<Vec<String>> {
        let mut statement = self.sql.prepare(
            "SELECT name FROM hidden_schema WHERE connection_id = ? AND database = ? ORDER BY id",
        )?;
        let hidden = statement.query_map(params![connection, database], |row| row.get(0))?;
        Ok(hidden.collect::<rusqlite::Result<_>>()?)
    }

    pub fn hide_schema(
        &self,
        connection: i64,
        database: &str,
        name: &str,
        hide: bool,
    ) -> Result<()> {
        let sql = match hide {
            true => {
                "INSERT INTO hidden_schema (connection_id, database, name) SELECT ?1, ?2, ?3
                 WHERE NOT EXISTS (SELECT 1 FROM hidden_schema
                   WHERE connection_id = ?1 AND database = ?2 AND name = ?3)"
            }
            false => {
                "DELETE FROM hidden_schema
                 WHERE connection_id = ?1 AND database = ?2 AND name = ?3"
            }
        };
        self.sql.execute(sql, params![connection, database, name])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let database = Database::open(dir.path()).unwrap();
        (dir, database)
    }

    fn save(database: &Database, name: &str, folder_id: Option<i64>) -> i64 {
        let connection = SavedConnection {
            name: name.into(),
            folder_id,
            ..SavedConnection::new(ConnectionKind::Postgres)
        };
        database.save_connection(&connection).unwrap()
    }

    #[test]
    fn folders_nest_without_loops_and_keep_what_is_in_them() {
        let kind = FolderKind::Connections;
        let (_dir, database) = database();
        let work = database.add_folder(kind, "Work", None).unwrap();
        let shop = database.add_folder(kind, "shop", Some(work)).unwrap();
        let old = database.add_folder(kind, "Old", Some(shop)).unwrap();
        let id = save(&database, "A", Some(shop));
        let parent = |id: i64| {
            let folders = database.folders(kind).unwrap();
            folders
                .iter()
                .find(|folder| folder.id == id)
                .unwrap()
                .parent_id
        };

        for inside in [work, shop, old] {
            database.move_folder(kind, work, Some(inside)).unwrap();
            assert_eq!(parent(work), None);
        }
        database.move_folder(kind, old, None).unwrap();
        assert_eq!(parent(old), None);
        database.move_folder(kind, old, Some(shop)).unwrap();

        database.rename_folder(kind, shop, "Shop").unwrap();
        database.expand_folder(kind, shop, false).unwrap();
        let folders = database.folders(kind).unwrap();
        assert!(folders.contains(&Folder {
            id: shop,
            parent_id: Some(work),
            name: "Shop".into(),
            expanded: false,
        }));

        database.delete_folder(kind, shop).unwrap();
        assert_eq!(parent(old), Some(work));
        let connection = database.connection(id).unwrap().unwrap();
        assert_eq!(connection.folder_id, Some(work));
        assert!(database.folders(FolderKind::Queries).unwrap().is_empty());
    }

    #[test]
    fn orders_and_pins_connections() {
        let (_dir, database) = database();
        let folder = database
            .add_folder(FolderKind::Connections, "F", None)
            .unwrap();
        let ids = ["A", "B", "C"].map(|name| save(&database, name, None));
        let [a, b, c] = ids;
        database.place_connections(&[c, a], Some(folder)).unwrap();
        let mut placed = database.connections().unwrap();
        placed.retain(|connection| connection.folder_id == Some(folder));
        assert_eq!(
            placed.iter().map(|x| x.id).collect::<Vec<_>>(),
            [Some(c), Some(a)]
        );

        database.set_pinned_connections(&[b, a]).unwrap();
        assert_eq!(database.pinned_connections().unwrap(), [b, a]);
        database.delete_connection(b).unwrap();
        assert_eq!(database.pinned_connections().unwrap(), [a]);
    }

    #[test]
    fn remembers_each_connection_once_and_no_passwords() {
        let (_dir, database) = database();
        let unsaved = SavedConnection {
            password: Some("secret".into()),
            ..SavedConnection::new(ConnectionKind::Mysql)
        };
        let saved = SavedConnection {
            id: Some(save(&database, "Shop", None)),
            ..SavedConnection::new(ConnectionKind::Postgres)
        };
        for connection in [&unsaved, &saved, &saved, &unsaved] {
            database.record_use(connection).unwrap();
            // The time decides the order, and has milliseconds.
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        let recent = database.recent_connections().unwrap();
        let kinds: Vec<_> = recent.iter().map(|recent| recent.connection.kind).collect();
        assert_eq!(kinds, [ConnectionKind::Mysql, ConnectionKind::Postgres]);
        assert_eq!(recent[0].connection.password, None);
        assert_eq!(recent[1].connection.id, saved.id);
        assert!(recent[0].age_seconds < 60);
        database.delete_recent(recent[0].id).unwrap();
        assert_eq!(database.recent_connections().unwrap().len(), 1);
    }

    #[test]
    fn pins_and_hides_items_per_database() {
        let (_dir, database) = database();
        let id = save(&database, "Shop", None);
        let entity = |name: &str, schema: Option<&str>| EntityName {
            schema: schema.map(Into::into),
            name: name.into(),
            kind: "table".into(),
        };
        let items = [entity("b", None), entity("a", Some("public"))];
        database.set_pinned_entities(id, "shop", &items).unwrap();
        assert_eq!(database.pinned_entities(id, "shop").unwrap(), items);
        assert!(database.pinned_entities(id, "other").unwrap().is_empty());

        for item in items.iter().chain(&items) {
            database.hide_entity(id, "shop", item, true).unwrap();
        }
        assert_eq!(database.hidden_entities(id, "shop").unwrap(), items);
        database.hide_entity(id, "shop", &items[0], false).unwrap();
        assert_eq!(database.hidden_entities(id, "shop").unwrap(), items[1..]);

        database.hide_schema(id, "shop", "audit", true).unwrap();
        database.hide_schema(id, "shop", "audit", true).unwrap();
        assert_eq!(database.hidden_schemas(id, "shop").unwrap(), ["audit"]);
        database.hide_schema(id, "shop", "audit", false).unwrap();
        assert!(database.hidden_schemas(id, "shop").unwrap().is_empty());
    }
}
