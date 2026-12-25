use crate::Result;
use crate::database::Database;
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use rusqlite::{OptionalExtension, Row, named_params};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConnectionKind {
    Postgres,
    Mysql,
    Mariadb,
    Sqlite,
    Redis,
}

impl ConnectionKind {
    pub const ALL: [Self; 5] = [
        Self::Postgres,
        Self::Mysql,
        Self::Mariadb,
        Self::Sqlite,
        Self::Redis,
    ];

    /// How the kind is stored. Same names as the Electron app.
    pub fn id(self) -> &'static str {
        match self {
            Self::Postgres => "postgresql",
            Self::Mysql => "mysql",
            Self::Mariadb => "mariadb",
            Self::Sqlite => "sqlite",
            Self::Redis => "redis",
        }
    }

    pub fn default_port(self) -> Option<u16> {
        match self {
            Self::Postgres => Some(5432),
            Self::Mysql | Self::Mariadb => Some(3306),
            Self::Redis => Some(6379),
            Self::Sqlite => None,
        }
    }
}

impl FromSql for ConnectionKind {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let id = value.as_str()?;
        Self::ALL
            .into_iter()
            .find(|kind| kind.id() == id)
            .ok_or_else(|| FromSqlError::Other(format!("unknown connection type {id}").into()))
    }
}

/// A connection in the sidebar.
#[derive(Clone, PartialEq)]
pub struct SavedConnection {
    /// `None` until saved.
    pub id: Option<i64>,
    pub folder_id: Option<i64>,
    pub position: f64,
    pub name: String,
    pub kind: ConnectionKind,
    pub label_color: String,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub username: Option<String>,
    /// Kept in memory only, unless `remember_password` is on.
    pub password: Option<String>,
    pub remember_password: bool,
    /// The file path, for SQLite.
    pub database: Option<String>,
    pub use_socket: bool,
    pub socket_path: Option<String>,
    pub ssl: bool,
    pub ssl_ca_file: Option<String>,
    pub ssl_cert_file: Option<String>,
    pub ssl_key_file: Option<String>,
    pub ssl_reject_unauthorized: bool,
    pub read_only: bool,
    /// Settings only some databases have.
    pub options: serde_json::Value,
}

impl SavedConnection {
    pub fn new(kind: ConnectionKind) -> Self {
        let server = kind != ConnectionKind::Sqlite;
        Self {
            id: None,
            folder_id: None,
            position: 0.,
            name: String::new(),
            kind,
            label_color: "default".into(),
            host: server.then(|| "localhost".into()),
            port: kind.default_port(),
            username: None,
            password: None,
            remember_password: true,
            database: None,
            use_socket: false,
            socket_path: None,
            ssl: false,
            ssl_ca_file: None,
            ssl_cert_file: None,
            ssl_key_file: None,
            ssl_reject_unauthorized: true,
            read_only: false,
            options: serde_json::json!({}),
        }
    }
}

/// Keeps the password out of logs.
impl std::fmt::Debug for SavedConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SavedConnection")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl Database {
    pub fn connections(&self) -> Result<Vec<SavedConnection>> {
        let mut statement = self
            .sql
            .prepare("SELECT * FROM connection ORDER BY position, id")?;
        let rows = statement.query_map([], |row| self.connection_from_row(row))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn connection(&self, id: i64) -> Result<Option<SavedConnection>> {
        let row = self
            .sql
            .query_row("SELECT * FROM connection WHERE id = ?", [id], |row| {
                self.connection_from_row(row)
            });
        Ok(row.optional()?)
    }

    /// Adds or updates a connection, and returns its id.
    pub fn save_connection(&self, connection: &SavedConnection) -> Result<i64> {
        let password = connection
            .password
            .as_ref()
            .filter(|password| connection.remember_password && !password.is_empty())
            .map(|password| self.encryptor.encrypt(password));
        let id = self.sql.query_row(
            include_str!("save_connection.sql"),
            named_params! {
                ":id": connection.id,
                ":folder_id": connection.folder_id,
                ":position": connection.position,
                ":name": connection.name,
                ":kind": connection.kind.id(),
                ":label_color": connection.label_color,
                ":host": connection.host,
                ":port": connection.port,
                ":username": connection.username,
                ":password": password,
                ":remember_password": connection.remember_password,
                ":database": connection.database,
                ":use_socket": connection.use_socket,
                ":socket_path": connection.socket_path,
                ":ssl": connection.ssl,
                ":ssl_ca_file": connection.ssl_ca_file,
                ":ssl_cert_file": connection.ssl_cert_file,
                ":ssl_key_file": connection.ssl_key_file,
                ":ssl_reject_unauthorized": connection.ssl_reject_unauthorized,
                ":read_only": connection.read_only,
                ":options": connection.options.to_string(),
            },
            |row| row.get(0),
        )?;
        Ok(id)
    }

    /// Also deletes the connection's pins, hidden items, tabs and grid layouts.
    pub fn delete_connection(&self, id: i64) -> Result<()> {
        self.sql
            .execute("DELETE FROM connection WHERE id = ?", [id])?;
        Ok(())
    }

    fn connection_from_row(&self, row: &Row) -> rusqlite::Result<SavedConnection> {
        let id: i64 = row.get("id")?;
        let password: Option<String> = row.get("password")?;
        let options: String = row.get("options")?;
        Ok(SavedConnection {
            id: Some(id),
            folder_id: row.get("folder_id")?,
            position: row.get("position")?,
            name: row.get("name")?,
            kind: row.get("kind")?,
            label_color: row.get("label_color")?,
            host: row.get("host")?,
            port: row.get("port")?,
            username: row.get("username")?,
            // An unreadable password is asked for again, not a reason to fail.
            password: password.and_then(|password| {
                let password = self.encryptor.decrypt(&password);
                password
                    .inspect_err(|error| tracing::warn!("Password of connection {id}: {error}"))
                    .ok()
            }),
            remember_password: row.get("remember_password")?,
            database: row.get("database")?,
            use_socket: row.get("use_socket")?,
            socket_path: row.get("socket_path")?,
            ssl: row.get("ssl")?,
            ssl_ca_file: row.get("ssl_ca_file")?,
            ssl_cert_file: row.get("ssl_cert_file")?,
            ssl_key_file: row.get("ssl_key_file")?,
            ssl_reject_unauthorized: row.get("ssl_reject_unauthorized")?,
            read_only: row.get("read_only")?,
            options: serde_json::from_str(&options).unwrap_or_else(|_| serde_json::json!({})),
        })
    }
}
