//! Copies saved data from the Electron app into a new `selisik.db`.
//!
//! The old files are only ever copied, never opened in place. Data from
//! removed features is left out, and the report counts every row left out.

use crate::config::USER_FILE;
use crate::crypto::Encryptor;
use crate::database::{Database, FILE, KEY_FILE};
use crate::settings::Settings;
use crate::{Error, IoContext, Result, paths};
use rusqlite::types::Value as Sql;
use rusqlite::{Connection, Transaction, params_from_iter};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

const OLD_FILE: &str = "app.db";
const OLD_KEY_FILE: &str = ".key";
/// Hand-written files, and their names here.
const TEXT_FILES: [(&str, &str); 2] = [(USER_FILE, USER_FILE), (".beekeeper.vimrc", "vimrc")];

const THEMES: [&str; 4] = ["default", "dracula", "github", "solarized"];

#[derive(Debug, Default)]
pub struct Report {
    pub items: Vec<Imported>,
    /// Things to tell the user, in full sentences. They can name connections.
    pub notes: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub struct Imported {
    pub name: &'static str,
    pub found: usize,
    pub imported: usize,
    /// Reason, and number of rows left out for it.
    pub skipped: BTreeMap<String, usize>,
}

/// One table to copy. Expressions are SQL over the old table.
struct Table {
    name: &'static str,
    from: &'static str,
    into: &'static str,
    columns: &'static [(&'static str, &'static str)],
    /// Rows to leave out: condition and reason. The first match counts.
    skip: &'static [(&'static str, &'static str)],
}

/// Old connections that stay supported.
const KEPT: &str = "CREATE TEMP VIEW kept AS SELECT id FROM saved_connection
    WHERE connectionType IN ('postgresql', 'postgres', 'psql', 'mysql', 'mariadb', 'sqlite', 'redis')";

const REMOVED_DATABASE: (&str, &str) = (
    "connectionType NOT IN ('postgresql', 'postgres', 'psql', 'mysql', 'mariadb', 'sqlite', 'redis')",
    "database type no longer supported",
);
const CLOUD: (&str, &str) = ("workspaceId <> -1", "belongs to a cloud workspace");
const NO_CONNECTION: (&str, &str) = (
    "connectionId IS NULL OR connectionId NOT IN kept",
    "connection deleted or no longer supported",
);
const KIND: &str =
    "CASE WHEN connectionType IN ('postgres', 'psql') THEN 'postgresql' ELSE connectionType END";
const PORT: &str = "CASE WHEN typeof(port) = 'integer' AND port BETWEEN 1 AND 65535 THEN port END";
const OPTIONS: &str = "CASE WHEN json_valid(options) THEN options ELSE '{}' END";
const FOLDERS: &[(&str, &str)] = &[
    ("id", "id"),
    ("name", "name"),
    ("description", "description"),
    ("expanded", "expanded"),
    ("createdAt", "created_at"),
    ("updatedAt", "updated_at"),
];

const CONNECTION_FOLDERS: Table = Table {
    name: "Connection folders",
    from: "connection_folder",
    into: "connection_folder",
    columns: FOLDERS,
    skip: &[],
};
const CONNECTIONS: Table = Table {
    name: "Connections",
    from: "saved_connection",
    into: "connection",
    columns: &[
        ("id", "id"),
        (
            "(SELECT f.id FROM connection_folder f WHERE f.id = t.connectionFolderId)",
            "folder_id",
        ),
        ("position", "position"),
        ("name", "name"),
        (KIND, "kind"),
        ("coalesce(labelColor, 'default')", "label_color"),
        ("host", "host"),
        (PORT, "port"),
        ("username", "username"),
        ("rememberPassword", "remember_password"),
        ("defaultDatabase", "database"),
        ("socketPathEnabled", "use_socket"),
        ("socketPath", "socket_path"),
        ("ssl", "ssl"),
        ("sslCaFile", "ssl_ca_file"),
        ("sslCertFile", "ssl_cert_file"),
        ("sslKeyFile", "ssl_key_file"),
        ("sslRejectUnauthorized", "ssl_reject_unauthorized"),
        ("readOnlyMode", "read_only"),
        (OPTIONS, "options"),
        ("createdAt", "created_at"),
        ("updatedAt", "updated_at"),
    ],
    skip: &[REMOVED_DATABASE],
};
const TABLES: &[Table] = &[
    Table {
        name: "Recent connections",
        from: "used_connection",
        into: "recent_connection",
        columns: &[
            ("id", "id"),
            (
                "(SELECT k.id FROM kept k WHERE k.id = t.connectionId)",
                "connection_id",
            ),
            (KIND, "kind"),
            ("host", "host"),
            (PORT, "port"),
            ("username", "username"),
            ("defaultDatabase", "database"),
            ("socketPathEnabled", "use_socket"),
            ("socketPath", "socket_path"),
            ("ssl", "ssl"),
            ("sslCaFile", "ssl_ca_file"),
            ("sslCertFile", "ssl_cert_file"),
            ("sslKeyFile", "ssl_key_file"),
            ("sslRejectUnauthorized", "ssl_reject_unauthorized"),
            ("readOnlyMode", "read_only"),
            (OPTIONS, "options"),
            ("createdAt", "created_at"),
            ("updatedAt", "updated_at"),
        ],
        skip: &[
            REMOVED_DATABASE,
            CLOUD,
            (
                "EXISTS (SELECT 1 FROM used_connection newer
                   WHERE newer.connectionId = t.connectionId AND newer.workspaceId = -1
                   AND newer.connectionType = t.connectionType
                   AND (newer.updatedAt, newer.id) > (t.updatedAt, t.id))",
                "older entry for the same connection",
            ),
        ],
    },
    Table {
        name: "Pinned connections",
        from: "connection_pins",
        into: "pinned_connection",
        columns: &[
            ("id", "id"),
            ("connectionId", "connection_id"),
            ("position", "position"),
            ("createdAt", "created_at"),
        ],
        skip: &[CLOUD, NO_CONNECTION],
    },
    Table {
        name: "Pinned tables and other items",
        from: "pins",
        into: "pinned_entity",
        columns: &[
            ("id", "id"),
            ("coalesce(connectionId, savedConnectionId)", "connection_id"),
            ("databaseName", "database"),
            ("schemaName", "schema"),
            ("entityName", "name"),
            ("entityType", "kind"),
            ("open", "open"),
            ("position", "position"),
            ("createdAt", "created_at"),
        ],
        skip: &[
            CLOUD,
            (
                "coalesce(connectionId, savedConnectionId, 0) NOT IN kept",
                NO_CONNECTION.1,
            ),
        ],
    },
    Table {
        name: "Hidden tables and other items",
        from: "hidden_entities",
        into: "hidden_entity",
        columns: &[
            ("id", "id"),
            ("connectionId", "connection_id"),
            ("databaseName", "database"),
            ("schemaName", "schema"),
            ("entityName", "name"),
            ("entityType", "kind"),
        ],
        skip: &[CLOUD, NO_CONNECTION],
    },
    Table {
        name: "Hidden schemas",
        from: "hidden_schemas",
        into: "hidden_schema",
        columns: &[
            ("id", "id"),
            ("connectionId", "connection_id"),
            ("databaseName", "database"),
            ("name", "name"),
        ],
        skip: &[CLOUD, NO_CONNECTION],
    },
    Table {
        name: "Query folders",
        from: "query_folder",
        into: "query_folder",
        columns: FOLDERS,
        skip: &[],
    },
    Table {
        name: "Saved queries",
        from: "favorite_query",
        into: "saved_query",
        columns: &[
            ("id", "id"),
            (
                "(SELECT f.id FROM query_folder f WHERE f.id = t.queryFolderId)",
                "folder_id",
            ),
            ("position", "position"),
            ("title", "title"),
            ("text", "text"),
            ("excerpt", "excerpt"),
            ("nullif(database, '[blank]')", "database"),
            ("createdAt", "created_at"),
            ("updatedAt", "updated_at"),
        ],
        skip: &[],
    },
    Table {
        name: "Edits of saved queries",
        from: "query_audit",
        into: "saved_query_edit",
        columns: &[
            ("id", "id"),
            ("favoriteQueryId", "query_id"),
            (
                "(SELECT p.id FROM query_audit p WHERE p.id = t.previousAuditId
                  AND p.favoriteQueryId IN (SELECT q.id FROM favorite_query q))",
                "previous_id",
            ),
            ("action", "action"),
            ("title", "title"),
            ("text", "text"),
            ("createdAt", "created_at"),
        ],
        skip: &[(
            "favoriteQueryId NOT IN (SELECT q.id FROM favorite_query q)",
            "saved query deleted",
        )],
    },
    Table {
        name: "Query history",
        from: "used_query",
        into: "query_history",
        columns: &[
            ("id", "id"),
            (
                "(SELECT k.id FROM kept k WHERE k.id = t.connectionId)",
                "connection_id",
            ),
            ("nullif(database, '[blank]')", "database"),
            ("text", "text"),
            ("excerpt", "excerpt"),
            ("status", "status"),
            (
                "CASE WHEN typeof(numberOfRecords) = 'integer' THEN numberOfRecords END",
                "record_count",
            ),
            ("createdAt", "created_at"),
            ("updatedAt", "updated_at"),
        ],
        skip: &[CLOUD],
    },
    Table {
        name: "Tabs",
        from: "tabs",
        into: "tab",
        columns: &[
            ("id", "id"),
            ("connectionId", "connection_id"),
            ("tabType", "kind"),
            ("title", "title"),
            ("titleScope", "title_scope"),
            ("position", "position"),
            ("active", "active"),
            ("coalesce(alert, 0)", "alert"),
            (
                "(SELECT q.id FROM favorite_query q WHERE q.id = t.queryId)",
                "saved_query_id",
            ),
            (
                "(SELECT u.id FROM used_query u WHERE u.id = t.usedQueryId AND u.workspaceId = -1)",
                "history_id",
            ),
            ("unsavedChanges", "unsaved_changes"),
            ("unsavedQueryText", "unsaved_text"),
            ("schemaName", "schema"),
            ("tableName", "entity"),
            ("entityType", "entity_kind"),
            ("filters", "filters"),
            ("context", "context"),
            ("lastActive", "last_active_at"),
            ("deletedAt", "closed_at"),
            ("createdAt", "created_at"),
            ("updatedAt", "updated_at"),
        ],
        skip: &[
            CLOUD,
            NO_CONNECTION,
            ("tabType LIKE 'plugin-%'", "web plugin tab"),
        ],
    },
    Table {
        name: "Column layouts",
        from: "(SELECT *, CAST(substr(persistenceID, instr(persistenceID, '.connection-') + 12) AS INTEGER)
                 AS connectionId FROM tabulator_persistence)",
        into: "grid_layout",
        columns: &[
            ("connectionId", "connection_id"),
            // What follows "workspace-W.connection-C."
            (
                "substr(persistenceID, instr(persistenceID, '.connection-') + 13 + length(connectionId))",
                "grid",
            ),
            ("type", "kind"),
            ("data", "data"),
        ],
        skip: &[
            (
                "persistenceID NOT LIKE 'workspace-%.connection-%.%'",
                "not part of a connection",
            ),
            // Query results are saved under "undefined" by mistake.
            (
                "persistenceID NOT LIKE 'workspace--1.%' AND persistenceID NOT LIKE 'workspace-undefined.%'",
                CLOUD.1,
            ),
            NO_CONNECTION,
        ],
    },
    Table {
        name: "Formatter presets",
        from: "formatter_presets",
        into: "formatter_preset",
        columns: &[
            ("id", "id"),
            ("name", "name"),
            ("config", "config"),
            ("systemDefault", "built_in"),
            ("createdAt", "created_at"),
            ("updatedAt", "updated_at"),
        ],
        skip: &[],
    },
    Table {
        name: "PIN",
        from: "user_pins",
        into: "pin_lock",
        columns: &[("1", "id"), ("hash", "hash")],
        skip: &[("id > (SELECT min(id) FROM user_pins)", "not in use")],
    },
];

/// Imports the data in `old_dir`. Fails if `data_dir` already has a database,
/// and leaves none behind if anything goes wrong.
pub fn run(old_dir: &Path, data_dir: &Path) -> Result<Report> {
    let target = data_dir.join(FILE);
    if target.exists() {
        return Err(Error::ImportTargetExists(target));
    }
    if !old_dir.join(OLD_FILE).is_file() {
        return Err(Error::NothingToImport(old_dir.into()));
    }
    paths::create_private_dir(data_dir)?;
    let encryptor = Encryptor::open(&data_dir.join(KEY_FILE))?;
    // Inside the data folder, so the last step is a rename on the same disk.
    let staging = tempfile::tempdir_in(data_dir).at(data_dir)?;
    let old = open_copy(old_dir, staging.path())?;

    let mut report = Report::default();
    let old_key = Encryptor::open_electron(&old_dir.join(OLD_KEY_FILE));
    if let Err(error) = &old_key {
        tracing::warn!("Passwords can't be imported: {error}");
    }

    let staged = staging.path().join(FILE);
    let database = Database::open_file(&staged, encryptor)?;
    let new = database.sql.unchecked_transaction()?;
    // Folders and tabs can refer to rows that come later.
    new.pragma_update(None, "defer_foreign_keys", true)?;
    new.execute("DELETE FROM formatter_preset", [])?;
    for table in [&CONNECTION_FOLDERS, &CONNECTIONS]
        .into_iter()
        .chain(TABLES)
    {
        if table.into == "saved_query_edit" {
            // Made by the trigger while the saved queries were copied.
            new.execute("DELETE FROM saved_query_edit", [])?;
        }
        report.items.push(copy(table, &old, &new)?);
    }
    copy_parents(&old, &new)?;
    copy_passwords(&old, &new, old_key.ok(), &database.encryptor, &mut report)?;
    new.execute(
        "INSERT INTO saved_query_edit (query_id, action, title, text, created_at)
         SELECT id, 'create', title, text, created_at FROM saved_query
         WHERE id NOT IN (SELECT query_id FROM saved_query_edit)",
        [],
    )?;
    new.commit()?;
    copy_settings(&old, &database, &mut report)?;
    drop(old);
    drop(database);

    for (from, to) in TEXT_FILES {
        let (from, to) = (old_dir.join(from), data_dir.join(to));
        if from.is_file() && !to.exists() {
            fs::copy(&from, &to).at(&from)?;
        }
    }
    fs::rename(&staged, &target).at(&target)?;
    for item in &report.items {
        tracing::info!(
            "Import: {}: {} of {}, left out: {:?}",
            item.name,
            item.imported,
            item.found,
            item.skipped
        );
    }
    Ok(report)
}

/// Copies the old database, with changes SQLite has not merged into it yet.
fn open_copy(old_dir: &Path, staging: &Path) -> Result<Connection> {
    for suffix in ["-wal", "-journal", ""] {
        let name = format!("{OLD_FILE}{suffix}");
        let from = old_dir.join(&name);
        if from.is_file() {
            fs::copy(&from, staging.join(&name)).at(&from)?;
        }
    }
    let old = Connection::open(staging.join(OLD_FILE))?;
    // Fails if the old app was writing during the copy.
    let check = old.query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0));
    match check.as_deref() {
        Ok("ok") => {}
        Ok(problem) => return Err(Error::UnreadableImport(problem.into())),
        Err(error) => return Err(Error::UnreadableImport(error.to_string())),
    }
    unreadable(old.execute_batch(KEPT))?;
    Ok(old)
}

/// A missing table or column means the data is from an older version.
fn unreadable<T>(result: rusqlite::Result<T>) -> Result<T> {
    result.map_err(|error| Error::UnreadableImport(error.to_string()))
}

fn copy(table: &Table, old: &Connection, new: &Transaction) -> Result<Imported> {
    let mut reason = String::from("NULL");
    for (condition, name) in table.skip.iter().rev() {
        reason = format!("CASE WHEN {condition} THEN '{name}' ELSE {reason} END");
    }
    let (from, into): (Vec<_>, Vec<_>) = table.columns.iter().copied().unzip();
    let select = format!(
        "SELECT {reason}, {} FROM {} AS t",
        from.join(", "),
        table.from
    );
    let insert = format!(
        "INSERT INTO {} ({}) VALUES ({})",
        table.into,
        into.join(", "),
        vec!["?"; into.len()].join(", ")
    );
    let mut item = Imported {
        name: table.name,
        found: 0,
        imported: 0,
        skipped: BTreeMap::new(),
    };
    let mut insert = new.prepare(&insert)?;
    let mut select = unreadable(old.prepare(&select))?;
    let mut rows = unreadable(select.query([]))?;
    while let Some(row) = unreadable(rows.next())? {
        item.found += 1;
        if let Some(reason) = row.get(0)? {
            *item.skipped.entry(reason).or_default() += 1;
            continue;
        }
        let values = (1..=into.len())
            .map(|index| row.get::<_, Sql>(index))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        item.imported += insert.execute(params_from_iter(values))?;
    }
    let count = format!("SELECT count(*) FROM {}", table.into);
    let stored: usize = new.query_row(&count, [], |row| row.get(0))?;
    if stored != item.imported || item.imported + item.skipped.values().sum::<usize>() != item.found
    {
        return Err(Error::IncompleteImport(table.name.into()));
    }
    Ok(item)
}

/// Folders inside folders, once all folders are there.
fn copy_parents(old: &Connection, new: &Transaction) -> Result<()> {
    for table in ["connection_folder", "query_folder"] {
        let select =
            format!("SELECT id, parentId FROM {table} WHERE parentId IN (SELECT id FROM {table})");
        let mut select = unreadable(old.prepare(&select))?;
        let mut rows = select.query([])?;
        while let Some(row) = rows.next()? {
            let (id, parent): (i64, i64) = row.try_into()?;
            let update = format!("UPDATE {table} SET parent_id = ? WHERE id = ?");
            new.execute(&update, [parent, id])?;
        }
    }
    Ok(())
}

/// Encrypts passwords again with this app's key, and notes what else changes
/// for a connection.
fn copy_passwords(
    old: &Connection,
    new: &Transaction,
    old_key: Option<Encryptor>,
    new_key: &Encryptor,
    report: &mut Report,
) -> Result<()> {
    let mut select = unreadable(old.prepare(
        "SELECT id, name, CASE WHEN rememberPassword THEN nullif(password, '') END, sshEnabled,
                coalesce(json_extract(iamAuthOptions, '$.iamAuthenticationEnabled'), 0)
                OR coalesce(json_extract(azureAuthOptions, '$.azureAuthEnabled'), 0)
         FROM saved_connection WHERE id IN kept ORDER BY id",
    ))?;
    let mut rows = select.query([])?;
    let mut item = Imported {
        name: "Passwords",
        found: 0,
        imported: 0,
        skipped: BTreeMap::new(),
    };
    while let Some(row) = unreadable(rows.next())? {
        let (id, name, password, ssh, cloud): (i64, String, Option<String>, bool, bool) =
            row.try_into()?;
        if let Some(password) = password {
            item.found += 1;
            match old_key.as_ref().map(|key| key.decrypt(&password)) {
                Some(Ok(password)) => {
                    item.imported += new.execute(
                        "UPDATE connection SET password = ? WHERE id = ?",
                        (new_key.encrypt(&password), id),
                    )?;
                }
                _ => {
                    *item
                        .skipped
                        .entry("cannot be decrypted".into())
                        .or_default() += 1;
                    report.notes.push(format!(
                        "The password of \"{name}\" cannot be decrypted. Enter it again."
                    ));
                }
            }
        }
        if ssh {
            report.notes.push(format!(
                "\"{name}\" used an SSH tunnel, which is not supported. It connects directly now."
            ));
        }
        if cloud {
            report.notes.push(format!(
                "\"{name}\" used AWS or Azure sign-in, which is not supported. It needs a password now."
            ));
        }
    }
    report.items.push(item);
    Ok(())
}

fn copy_settings(old: &Connection, database: &Database, report: &mut Report) -> Result<()> {
    let mut item = Imported {
        name: "Settings",
        found: 0,
        imported: 0,
        skipped: BTreeMap::new(),
    };
    let mut select = unreadable(old.prepare(
        "SELECT key, userValue, valueType FROM user_setting
         WHERE nullif(userValue, '') IS NOT NULL ORDER BY key",
    ))?;
    let mut rows = select.query([])?;
    let mut settings = Settings::default();
    let known = settings.to_map();
    while let Some(row) = unreadable(rows.next())? {
        let (key, value, kind): (String, String, i64) = row.try_into()?;
        item.found += 1;
        let Some(default) = known.get(&key) else {
            *item
                .skipped
                .entry(format!("{key}: feature removed"))
                .or_default() += 1;
            continue;
        };
        if key == "themeId" && !THEMES.contains(&value.as_str()) {
            report.notes.push(format!(
                "The theme \"{value}\" is a custom theme, which is not supported. The default theme applies."
            ));
            *item
                .skipped
                .entry(format!("{key}: custom theme"))
                .or_default() += 1;
            continue;
        }
        if settings.set(&key, setting_value(value, kind, default)) {
            item.imported += 1;
        } else {
            *item.skipped.entry(format!("{key}: not valid")).or_default() += 1;
        }
    }
    database.update_settings(|saved| *saved = settings)?;
    report.items.push(item);
    Ok(())
}

/// Old values are text plus a type number, which isn't always right.
fn setting_value(text: String, kind: i64, default: &Value) -> Value {
    match default {
        Value::String(_) => text.into(),
        Value::Bool(_) => text.eq_ignore_ascii_case("true").into(),
        // Before it was a list, this held one path.
        Value::Array(_) if kind == 0 && !text.starts_with('[') => vec![text].into(),
        _ => serde_json::from_str(&text).unwrap_or_default(),
    }
}
