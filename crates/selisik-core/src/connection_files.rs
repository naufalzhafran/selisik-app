//! Connections in JSON files, as Beekeeper Studio Cloud exports them.

use crate::Result;
use crate::connection::{ConnectionKind, SavedConnection};
use crate::database::Database;
use crate::library::FolderKind;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// What is in a directory.
#[derive(Debug, Default)]
pub struct ConnectionFolder {
    pub name: String,
    pub connections: Vec<SavedConnection>,
    pub folders: Vec<ConnectionFolder>,
}

#[derive(Debug, Default, PartialEq)]
pub struct ImportStats {
    pub directories: usize,
    pub connections: usize,
}

/// Reads files, or everything in one directory. What cannot be used is told in
/// `warnings`.
pub fn read_connection_files(paths: &[PathBuf], warnings: &mut Vec<String>) -> ConnectionFolder {
    let connections = paths.iter().filter_map(|path| read_file(path, warnings));
    ConnectionFolder {
        connections: connections.collect(),
        ..ConnectionFolder::default()
    }
}

pub fn read_connection_directory(
    path: &Path,
    warnings: &mut Vec<String>,
) -> std::io::Result<ConnectionFolder> {
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        // Links are not followed, because they can go in circles.
        paths.push((entry.path(), entry.file_type()?));
    }
    paths.sort_by(|(one, _), (other, _)| one.cmp(other));
    let name = path.file_name().unwrap_or(path.as_os_str());
    let mut folder = ConnectionFolder {
        name: name.to_string_lossy().into_owned(),
        ..ConnectionFolder::default()
    };
    for (path, kind) in paths {
        if path.file_name().is_some_and(|name| name == ".git") {
            warnings.push("Skipping folder: .git".into());
        } else if kind.is_dir() {
            match read_connection_directory(&path, warnings) {
                Ok(child) => folder.folders.push(child),
                Err(error) => warnings.push(format!("Skipping {}. {error}", path.display())),
            }
        } else if kind.is_file() {
            folder.connections.extend(read_file(&path, warnings));
        } else {
            warnings.push(format!("Skipping {}, is not a file", path.display()));
        }
    }
    Ok(folder)
}

fn read_file(path: &Path, warnings: &mut Vec<String>) -> Option<SavedConnection> {
    let shown = path.display();
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    if !extension.eq_ignore_ascii_case("json") {
        let extension = match extension.is_empty() {
            true => "(none)".into(),
            false => format!(".{extension}"),
        };
        warnings.push(format!(
            "Skipping {shown}, only .json files are allowed for connection import. \
             Got \"{extension}\""
        ));
        return None;
    }
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => {
            warnings.push(format!("Skipping {shown}. {error}"));
            return None;
        }
    };
    let object: Map<String, Value> = match serde_json::from_str(&text) {
        Ok(object) => object,
        Err(error) => {
            warnings.push(format!("Failed to parse json for {shown}. {error}"));
            return None;
        }
    };
    let object = object
        .into_iter()
        .map(|(key, value)| (camel_case(&key), value));
    let object: Map<_, _> = object.collect();
    match connection(&object) {
        Ok(connection) => {
            if is_on(&object, "sshEnabled", false) {
                warnings.push(format!(
                    "{shown} uses an SSH tunnel, which is not supported. Imported without it"
                ));
            }
            Some(connection)
        }
        Err(problem) => {
            warnings.push(format!("Skipping {shown}, {problem}"));
            None
        }
    }
}

fn camel_case(key: &str) -> String {
    let mut words = key.split('_');
    let first = words.next().unwrap_or_default().to_string();
    words.fold(first, |mut text, word| {
        let mut letters = word.chars();
        text.extend(letters.next().into_iter().flat_map(char::to_uppercase));
        text + letters.as_str()
    })
}

fn is_on(object: &Map<String, Value>, key: &str, default: bool) -> bool {
    match object.get(key) {
        Some(Value::Bool(on)) => *on,
        Some(Value::Number(number)) => number.as_f64() != Some(0.),
        _ => default,
    }
}

fn connection(object: &Map<String, Value>) -> std::result::Result<SavedConnection, String> {
    let text = |key: &str| match object.get(key) {
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        Some(Value::Number(number)) => Some(number.to_string()),
        _ => None,
    };
    let kind = text("connectionType").ok_or("it has no connection type")?;
    let known = match kind.as_str() {
        "postgres" | "psql" => "postgresql",
        other => other,
    };
    let known = ConnectionKind::ALL
        .into_iter()
        .find(|kind| kind.id() == known);
    let kind = known.ok_or(format!("{kind} is not supported"))?;
    let new = SavedConnection::new(kind);
    let database = text("defaultDatabase");
    Ok(SavedConnection {
        name: text("name")
            .or(text("host"))
            .unwrap_or_else(|| kind.id().into()),
        label_color: text("labelColor").unwrap_or(new.label_color),
        host: text("host").or(new.host),
        port: text("port").and_then(|port| port.parse().ok()).or(new.port),
        username: text("username"),
        password: text("password"),
        remember_password: is_on(object, "rememberPassword", true),
        database,
        use_socket: is_on(object, "socketPathEnabled", false),
        socket_path: text("socketPath"),
        ssl: is_on(object, "ssl", false),
        ssl_ca_file: text("sslCaFile"),
        ssl_cert_file: text("sslCertFile"),
        ssl_key_file: text("sslKeyFile"),
        ssl_reject_unauthorized: is_on(object, "sslRejectUnauthorized", true),
        read_only: is_on(object, "readOnlyMode", false),
        options: match object.get("options") {
            Some(options) if options.is_object() => options.clone(),
            _ => new.options,
        },
        ..new
    })
}

impl Database {
    /// Saves the connections in a folder that was read, all or none. `keep`
    /// also makes the folder itself.
    pub fn import_connections(
        &self,
        folder: &ConnectionFolder,
        parent: Option<i64>,
        keep: bool,
    ) -> Result<ImportStats> {
        let transaction = self.sql.unchecked_transaction()?;
        let mut stats = ImportStats::default();
        self.import_folder(folder, parent, keep, &mut stats)?;
        transaction.commit()?;
        Ok(stats)
    }

    fn import_folder(
        &self,
        folder: &ConnectionFolder,
        mut parent: Option<i64>,
        keep: bool,
        stats: &mut ImportStats,
    ) -> Result<()> {
        if keep {
            parent = Some(self.add_folder(FolderKind::Connections, &folder.name, parent)?);
            stats.directories += 1;
        }
        for connection in &folder.connections {
            self.save_connection(&SavedConnection {
                folder_id: parent,
                ..connection.clone()
            })?;
            stats.connections += 1;
        }
        for child in &folder.folders {
            self.import_folder(child, parent, true, stats)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_directories() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("team");
        std::fs::create_dir_all(root.join("shop")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        let write = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
        write(
            "a.json",
            r#"{"id": 7, "name": "Shop", "connection_type": "psql", "host": "db.test", "port": "5433",
                "username": "ada", "default_database": "shop", "ssl": true, "ssh_enabled": 1}"#,
        );
        write("b.json", r#"{"connectionType": "sqlserver"}"#);
        write("broken.json", "{");
        write("note.txt", "");
        write(
            "shop/c.JSON",
            r#"{"connectionType": "sqlite", "name": "File", "defaultDatabase": "/tmp/a.db"}"#,
        );
        let mut warnings = Vec::new();
        let folder = read_connection_directory(&root, &mut warnings).unwrap();
        assert_eq!(warnings.len(), 5, "{warnings:?}");

        let data = tempfile::tempdir().unwrap();
        let database = Database::open(data.path()).unwrap();
        let stats = database.import_connections(&folder, None, true).unwrap();
        let wanted = |directories| ImportStats {
            directories,
            connections: 2,
        };
        assert_eq!(stats, wanted(2));
        let connections = database.connections().unwrap();
        let shop = &connections[0];
        assert_eq!(
            (shop.kind, shop.port),
            (ConnectionKind::Postgres, Some(5433))
        );
        assert_eq!(shop.database.as_deref(), Some("shop"));
        assert!(shop.ssl && shop.folder_id.is_some());
        let folders = database.folders(FolderKind::Connections).unwrap();
        assert_eq!(folders.len(), 2);

        // Without the directory itself, in another folder.
        let stats = database.import_connections(&folder, shop.folder_id, false);
        assert_eq!(stats.unwrap(), wanted(1));

        let files = [root.join("a.json"), root.join("gone.json")];
        let mut warnings = Vec::new();
        let folder = read_connection_files(&files, &mut warnings);
        assert_eq!((folder.connections.len(), warnings.len()), (1, 2));
    }
}
