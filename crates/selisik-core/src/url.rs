//! Connections as text: reading a pasted URL, and naming one that has no name.

use crate::connection::{ConnectionKind, SavedConnection};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum UrlError {
    #[error("Unable to determine database type from the URL")]
    UnknownKind,
    #[error("Unable to parse url")]
    Invalid,
}

const SQLITE_ENDINGS: [&str; 3] = [".db", ".sqlite", ".sqlite3"];

/// Whether a file looks like a SQLite database, by its name.
pub fn is_sqlite_path(path: &str) -> bool {
    let path = path.to_lowercase();
    SQLITE_ENDINGS.iter().any(|ending| path.ends_with(ending))
}

impl ConnectionKind {
    fn from_scheme(scheme: &str) -> Option<Self> {
        Some(match scheme {
            "postgresql" | "postgres" | "psql" => Self::Postgres,
            "mysql" => Self::Mysql,
            "mariadb" => Self::Mariadb,
            "sqlite" | "sqlite3" => Self::Sqlite,
            "redis" | "rediss" => Self::Redis,
            _ => return None,
        })
    }
}

impl SavedConnection {
    /// Reads `kind://user:password@host:port/database?options`, or the path of
    /// a SQLite file. Without a kind, it is PostgreSQL.
    pub fn from_url(url: &str) -> Result<Self, UrlError> {
        let url = url.trim();
        if url.is_empty() {
            return Err(UrlError::Invalid);
        }
        let (kind, scheme, rest) = match url.split_once("://") {
            Some((scheme, rest)) => {
                let scheme = scheme.to_lowercase();
                let kind = ConnectionKind::from_scheme(&scheme).ok_or(UrlError::UnknownKind)?;
                (kind, scheme, rest)
            }
            None if is_sqlite_path(url) => (ConnectionKind::Sqlite, String::new(), url),
            None => (ConnectionKind::Postgres, String::new(), url),
        };
        let mut connection = Self::new(kind);
        if kind == ConnectionKind::Sqlite {
            connection.database = Some(match scheme.is_empty() {
                true => rest.into(),
                false => decode(rest)?,
            });
            return Ok(connection);
        }

        // Passwords are often pasted without encoding, so the last `@` counts.
        let (login, rest) = match rest.rsplit_once('@') {
            Some((login, rest)) => (Some(login), rest),
            None => (None, rest),
        };
        if let Some(login) = login {
            let (user, password) = login.split_once(':').unwrap_or((login, ""));
            connection.username = Some(decode(user)?).filter(|user| !user.is_empty());
            connection.password = Some(decode(password)?).filter(|text| !text.is_empty());
        }
        let (rest, params) = rest.split_once('?').unwrap_or((rest, ""));
        let (address, database) = rest.split_once('/').unwrap_or((rest, ""));
        connection.database = Some(decode(database)?).filter(|name| !name.is_empty());
        let (host, port) = match address.strip_prefix('[') {
            Some(rest) => {
                let (host, port) = rest.split_once(']').ok_or(UrlError::Invalid)?;
                (host, port.strip_prefix(':'))
            }
            None => match address.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (address, None),
            },
        };
        if host.contains(char::is_whitespace) {
            return Err(UrlError::Invalid);
        }
        if !host.is_empty() {
            connection.host = Some(decode(host)?);
        }
        if let Some(port) = port.filter(|port| !port.is_empty()) {
            connection.port = Some(port.parse().map_err(|_| UrlError::Invalid)?);
        }

        connection.ssl = scheme == "rediss";
        for param in params.split('&') {
            let (name, value) = param.split_once('=').unwrap_or((param, ""));
            let value = decode(value)?;
            match name.to_lowercase().as_str() {
                "sslmode" | "ssl-mode" => {
                    connection.ssl =
                        !matches!(value.to_lowercase().as_str(), "disable" | "disabled")
                }
                "ssl" => connection.ssl = value != "false" && value != "0",
                "sslcafile" | "sslrootcert" => connection.ssl_ca_file = Some(value),
                "sslcertfile" | "sslcert" => connection.ssl_cert_file = Some(value),
                "sslkeyfile" | "sslkey" => connection.ssl_key_file = Some(value),
                _ => {}
            }
        }
        Ok(connection)
    }

    fn socket(&self) -> Option<&str> {
        let path = self.use_socket.then_some(self.socket_path.as_deref());
        path.map(Option::unwrap_or_default)
    }

    fn database_name(&self) -> Option<&str> {
        self.database.as_deref().filter(|name| !name.is_empty())
    }

    fn file(&self) -> &str {
        self.database_name().unwrap_or("./unknown.db")
    }

    fn address(&self) -> String {
        let host = self.host.as_deref().unwrap_or_default();
        let port = self.port.map(|port| port.to_string()).unwrap_or_default();
        let database = self.database_name().map(|name| format!("/{name}"));
        format!("{host}:{port}{}", database.unwrap_or_default())
    }

    /// Such as `ada@localhost:5432/shop`, or the whole path of a file.
    pub fn connection_string(&self) -> String {
        if let Some(path) = self.socket() {
            return path.into();
        }
        if self.kind == ConnectionKind::Sqlite {
            return self.file().into();
        }
        let user = self.username.as_deref().filter(|user| !user.is_empty());
        format!("{}@{}", user.unwrap_or("user"), self.address())
    }

    /// Such as `localhost:5432/shop`, or the name of a file.
    pub fn short_string(&self) -> String {
        if let Some(path) = self.socket() {
            return path.into();
        }
        if self.kind == ConnectionKind::Sqlite {
            let name = Path::new(self.file()).file_name();
            return name.unwrap_or_default().to_string_lossy().into();
        }
        self.address()
    }

    /// The name, or a short text if there is none.
    pub fn display_name(&self) -> String {
        match self.name.is_empty() {
            true => self.short_string(),
            false => self.name.clone(),
        }
    }

    /// The name, with the database that is open.
    pub fn title(&self, database: Option<&str>) -> String {
        let database = database.filter(|name| !name.is_empty());
        if self.name.is_empty() {
            let mut open = self.clone();
            open.database = database.map(Into::into);
            let title = open.short_string();
            return match database {
                Some(name) if self.use_socket => format!("{title} ({name})"),
                _ => title,
            };
        }
        match database {
            Some(name) if self.kind != ConnectionKind::Sqlite => format!("{} ({name})", self.name),
            _ => self.name.clone(),
        }
    }
}

/// Decodes `%20` and the like. A `%` that is not followed by two digits stays,
/// because passwords contain them.
fn decode(text: &str) -> Result<String, UrlError> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let digits = bytes
            .get(index + 1..index + 3)
            .filter(|digits| bytes[index] == b'%' && digits.iter().all(u8::is_ascii_hexdigit));
        let value = digits
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        decoded.push(value.unwrap_or(bytes[index]));
        index += if value.is_some() { 3 } else { 1 };
    }
    String::from_utf8(decoded).map_err(|_| UrlError::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(url: &str) -> SavedConnection {
        SavedConnection::from_url(url).unwrap()
    }

    #[test]
    fn reads_urls() {
        let shop = parse("postgres://ada:p%40ss@db.example.com:5433/shop?sslmode=require");
        assert_eq!(shop.kind, ConnectionKind::Postgres);
        assert_eq!(shop.host.as_deref(), Some("db.example.com"));
        assert_eq!(shop.port, Some(5433));
        assert_eq!(shop.username.as_deref(), Some("ada"));
        assert_eq!(shop.password.as_deref(), Some("p@ss"));
        assert_eq!(shop.database.as_deref(), Some("shop"));
        assert!(shop.ssl);
        assert!(!parse("postgresql://localhost/a?sslmode=disable").ssl);

        // Not encoded, as people paste them.
        let odd = parse("mysql://root:a@b:c%@localhost");
        assert_eq!(odd.password.as_deref(), Some("a@b:c%"));
        assert_eq!((odd.port, odd.database), (Some(3306), None));

        let redis = parse("rediss://:secret@cache:6380/2");
        assert_eq!((redis.username.as_deref(), redis.ssl), (None, true));
        assert_eq!(redis.database.as_deref(), Some("2"));
        assert_eq!(parse("mariadb://[::1]:3307/x").host.as_deref(), Some("::1"));
        assert_eq!(parse("ada@localhost:5432/x").kind, ConnectionKind::Postgres);
        assert_eq!(
            parse("/data/a%20b.sqlite3").database.as_deref(),
            Some("/data/a%20b.sqlite3")
        );
        assert_eq!(
            parse("sqlite:///data/a%20b.db").database.as_deref(),
            Some("/data/a b.db")
        );
    }

    #[test]
    fn refuses_other_urls() {
        let error = |url| SavedConnection::from_url(url).unwrap_err();
        assert_eq!(error("oracle://localhost"), UrlError::UnknownKind);
        assert_eq!(error("mysql://localhost:port"), UrlError::Invalid);
        assert_eq!(error("not a url"), UrlError::Invalid);
        assert_eq!(error("  "), UrlError::Invalid);
    }

    #[test]
    fn names_connections() {
        let mut shop = parse("mysql://ada@localhost/shop");
        assert_eq!(shop.connection_string(), "ada@localhost:3306/shop");
        assert_eq!(shop.display_name(), "localhost:3306/shop");
        assert_eq!(shop.title(Some("test")), "localhost:3306/test");
        shop.name = "Shop".into();
        assert_eq!(shop.display_name(), "Shop");
        assert_eq!(shop.title(Some("test")), "Shop (test)");
        shop.use_socket = true;
        shop.socket_path = Some("/tmp/mysql.sock".into());
        assert_eq!(shop.connection_string(), "/tmp/mysql.sock");

        let mut file = parse("/data/shop.db");
        assert_eq!(file.display_name(), "shop.db");
        file.name = "Shop".into();
        assert_eq!(file.title(Some("/data/shop.db")), "Shop");
    }
}
