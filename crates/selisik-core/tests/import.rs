//! Imports invented data that uses the Electron app's real schema and encryption.

use rusqlite::Connection;
use selisik_core::config::Config;
use selisik_core::connection::ConnectionKind;
use selisik_core::database::{Database, FILE};
use selisik_core::import::{self, Report};
use selisik_core::settings::{Appearance, Keymap};
use selisik_core::{Error, import::Imported};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

struct Folders {
    old: TempDir,
    new: TempDir,
}

impl Folders {
    fn new() -> Self {
        let old = tempfile::tempdir().unwrap();
        let sql = Connection::open(old.path().join("app.db")).unwrap();
        // The data has dangling links, as old profiles can.
        sql.pragma_update(None, "foreign_keys", false).unwrap();
        sql.execute_batch(include_str!("electron/schema.sql"))
            .unwrap();
        sql.execute_batch(include_str!("electron/data.sql"))
            .unwrap();
        fs::write(old.path().join(".key"), include_str!("electron/.key")).unwrap();
        let new = tempfile::tempdir().unwrap();
        Self { old, new }
    }

    fn import(&self) -> Result<Report, Error> {
        import::run(self.old.path(), self.new.path())
    }

    fn change_old(&self, sql: &str) {
        let old = Connection::open(self.old.path().join("app.db")).unwrap();
        old.execute_batch(sql).unwrap();
    }

    fn database(&self) -> Database {
        Database::open(self.new.path()).unwrap()
    }

    /// Rows of the new database, with values separated by `|`.
    fn rows(&self, sql: &str) -> Vec<String> {
        let new = Connection::open(self.new.path().join(FILE)).unwrap();
        let mut statement = new.prepare(sql).unwrap();
        let columns = statement.column_count();
        let rows = statement.query_map([], |row| {
            let values = (0..columns).map(|column| {
                Ok(match row.get::<_, rusqlite::types::Value>(column)? {
                    rusqlite::types::Value::Null => "-".into(),
                    rusqlite::types::Value::Integer(value) => value.to_string(),
                    rusqlite::types::Value::Real(value) => value.to_string(),
                    rusqlite::types::Value::Text(value) => value,
                    rusqlite::types::Value::Blob(_) => "blob".into(),
                })
            });
            Ok(values.collect::<rusqlite::Result<Vec<_>>>()?.join("|"))
        });
        rows.unwrap().collect::<Result<_, _>>().unwrap()
    }
}

fn files(dir: &Path) -> Vec<(std::ffi::OsString, Vec<u8>)> {
    let mut files: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|file| file.unwrap())
        // Windows doesn't let another handle read SQLite's shared memory file.
        .filter(|file| !(cfg!(windows) && file.file_name() == "app.db-shm"))
        .map(|file| (file.file_name(), fs::read(file.path()).unwrap()))
        .collect();
    files.sort();
    files
}

fn item<'a>(report: &'a Report, name: &str) -> &'a Imported {
    report.items.iter().find(|item| item.name == name).unwrap()
}

#[test]
fn every_row_is_imported_or_accounted_for() {
    let folders = Folders::new();
    let report = folders.import().unwrap();
    let counts: Vec<_> = report
        .items
        .iter()
        .map(|item| (item.name, item.imported, item.found))
        .collect();
    assert_eq!(
        counts,
        [
            ("Connection folders", 2, 2),
            ("Connections", 5, 6),
            ("Recent connections", 3, 5),
            ("Pinned connections", 1, 3),
            ("Pinned tables and other items", 2, 3),
            ("Hidden tables and other items", 1, 2),
            ("Hidden schemas", 1, 2),
            ("Query folders", 2, 2),
            ("Saved queries", 2, 2),
            ("Edits of saved queries", 2, 2),
            ("Query history", 2, 2),
            ("Tabs", 3, 5),
            ("Column layouts", 2, 4),
            ("Formatter presets", 4, 4),
            ("PIN", 1, 1),
            ("Passwords", 2, 3),
            ("Settings", 9, 11),
        ]
    );
    for item in &report.items {
        let skipped: usize = item.skipped.values().sum();
        assert_eq!(item.imported + skipped, item.found, "{}", item.name);
    }
    assert_eq!(
        report.notes,
        [
            "\"Tunnel\" used an SSH tunnel, which is not supported. It connects directly now.",
            "The password of \"Damaged password\" cannot be decrypted. Enter it again.",
        ]
    );
}

#[test]
fn connections_keep_their_details_and_passwords() {
    let folders = Folders::new();
    folders.import().unwrap();
    let database = folders.database();
    let get = |id| database.connection(id).unwrap().unwrap();

    let shop = get(1);
    assert_eq!(shop.kind, ConnectionKind::Postgres);
    assert_eq!(shop.name, "Shop");
    assert_eq!(shop.host.as_deref(), Some("db.example.com"));
    assert_eq!(shop.port, Some(5433));
    assert_eq!(shop.username.as_deref(), Some("ada"));
    assert_eq!(shop.password.as_deref(), Some("pässword \"1\""));
    assert_eq!(shop.database.as_deref(), Some("shop"));
    assert_eq!((shop.folder_id, shop.position), (Some(1), 2.5));
    assert_eq!(shop.label_color, "blue");
    assert_eq!(shop.ssl_ca_file.as_deref(), Some("/ca.pem"));
    assert!(shop.ssl && shop.read_only && !shop.ssl_reject_unauthorized);

    let tunnel = get(2);
    assert_eq!(tunnel.password.as_deref(), Some("second"));
    assert_eq!(tunnel.options["enableClearText"], true);
    assert_eq!(database.connection(3).unwrap(), None);
    assert_eq!(get(4).database.as_deref(), Some("/data/file.db"));
    assert_eq!(
        (get(5).password, get(5).options),
        (None, serde_json::json!({}))
    );

    let forgotten = get(6);
    assert_eq!(forgotten.kind, ConnectionKind::Mariadb);
    assert_eq!((forgotten.password, forgotten.folder_id), (None, None));
    assert!(forgotten.use_socket && !forgotten.remember_password);
    assert_eq!(forgotten.socket_path.as_deref(), Some("/tmp/mysql.sock"));
}

#[test]
fn everything_else_keeps_its_content_and_links() {
    let folders = Folders::new();
    folders.import().unwrap();
    let check = |sql: &str, expected: &[&str]| assert_eq!(folders.rows(sql), expected, "{sql}");
    check(
        "SELECT id, name, parent_id, expanded FROM connection_folder",
        &["1|Inside|2|0", "2|Outside|-|1"],
    );
    check(
        "SELECT id, connection_id, host FROM recent_connection ORDER BY id",
        &[
            "2|1|db.example.com",
            "3|-|not-saved.example.com",
            "4|-|deleted.example.com",
        ],
    );
    check(
        "SELECT connection_id, position FROM pinned_connection",
        &["1|1"],
    );
    check(
        "SELECT connection_id, database, schema, name, kind FROM pinned_entity",
        &["1|shop|public|orders|table", "2|shop|-|items|view"],
    );
    check(
        "SELECT connection_id, name FROM hidden_entity",
        &["1|audit"],
    );
    check(
        "SELECT connection_id, name FROM hidden_schema",
        &["1|internal"],
    );
    check(
        "SELECT id, name, parent_id FROM query_folder",
        &["1|Reports|-", "2|Weekly|1"],
    );
    check(
        "SELECT title, text, database, folder_id, updated_at FROM saved_query WHERE id = 1",
        &["Orders|select 2|shop|2|2026-01-02 00:00:00"],
    );
    check(
        "SELECT query_id, action, title, text, previous_id FROM saved_query_edit
         ORDER BY query_id, id",
        &[
            "1|create|Orders|select 1|-",
            "1|update|-|select 2|1",
            "2|create|No edits|select 5|-",
        ],
    );
    check(
        "SELECT text, database, status, record_count, connection_id FROM query_history",
        &["select 'é'|shop|completed|3|1", "select 2|-|failed|-|-"],
    );
    check(
        "SELECT id, kind, title, saved_query_id, history_id, unsaved_text, active, closed_at FROM tab",
        &[
            "1|query|Orders|1|1|select 3|1|-",
            "2|query|Closed|-|-|select 4|0|2026-01-01 00:00:00",
            "5|table|orders|-|-|-|0|-",
        ],
    );
    check(
        "SELECT schema, entity, entity_kind, filters FROM tab WHERE id = 5",
        &["public|orders|table|[{\"field\":\"id\",\"type\":\"=\",\"value\":\"1\"}]"],
    );
    check(
        "SELECT connection_id, grid, kind, data FROM grid_layout ORDER BY grid",
        &[
            "1|db-shop.schema-public.table-a.connection-9.b|columns|[{\"field\":\"id\",\"width\":80}]",
            "1|table-orders.columns-,id|columns|[]",
        ],
    );
    check(
        "SELECT name, built_in FROM formatter_preset ORDER BY id",
        &["bk-default|1", "pgFormatter|1", "prettier-sql|1", "Mine|0"],
    );
    check("SELECT hash FROM pin_lock", &["$2b$12$invented"]);
    check("PRAGMA foreign_key_check", &[]);
}

#[test]
fn settings_keep_their_values() {
    let folders = Folders::new();
    let report = folders.import().unwrap();
    let settings = folders.database().settings().unwrap();
    assert_eq!(settings.theme_id, "dracula");
    assert_eq!(settings.appearance, Appearance::Dark);
    assert_eq!(settings.keymap, Keymap::Vim);
    assert_eq!(settings.zoom_level, 1.5);
    assert_eq!(settings.editor_font_size, 16);
    assert!(settings.privacy_mode && settings.hide_results_dropdown);
    assert_eq!(settings.window_position.x, Some(10.));
    assert_eq!(settings.window_position.width, 900.);
    assert_eq!(settings.sqlite_extension_files, ["/ext/one.dylib"]);
    let skipped: Vec<_> = item(&report, "Settings").skipped.keys().collect();
    assert_eq!(
        skipped,
        ["theme: feature removed", "useBeta: feature removed"]
    );
}

#[test]
fn custom_themes_fall_back_to_the_default() {
    let folders = Folders::new();
    folders.change_old("UPDATE user_setting SET userValue = 'mine' WHERE key = 'themeId'");
    let report = folders.import().unwrap();
    assert!(report.notes.iter().any(|note| note.contains("\"mine\"")));
    assert_eq!(folders.database().settings().unwrap().theme_id, "default");
}

#[test]
fn the_old_folder_is_never_changed() {
    let folders = Folders::new();
    // The old app is open, with changes only in SQLite's write-ahead log.
    let open = Connection::open(folders.old.path().join("app.db")).unwrap();
    open.pragma_update(None, "journal_mode", "wal").unwrap();
    open.execute(
        "UPDATE saved_connection SET name = 'Latest' WHERE id = 1",
        [],
    )
    .unwrap();
    let before = files(folders.old.path());
    folders.import().unwrap();
    assert!(files(folders.old.path()) == before);
    let shop = folders.database().connection(1).unwrap().unwrap();
    assert_eq!(shop.name, "Latest");
}

#[test]
fn imports_within_one_folder() {
    let folders = Folders::new();
    let old = folders.old.path();
    fs::write(old.join("user.config.ini"), "[security]\nlockMode = pin").unwrap();
    let before = files(old);
    let report = import::run(old, old).unwrap();
    assert!(item(&report, "Passwords").imported > 0);
    let after = files(old);
    assert!(before.iter().all(|file| after.contains(file)));
    let database = Database::open(old).unwrap();
    assert_eq!(database.connections().unwrap().len(), 5);
}

#[test]
fn copies_hand_written_files() {
    let folders = Folders::new();
    let old = folders.old.path();
    fs::write(old.join("user.config.ini"), "[security]\nlockMode = pin").unwrap();
    fs::write(old.join(".beekeeper.vimrc"), "imap jj <Esc>").unwrap();
    folders.import().unwrap();
    let config = Config::load(folders.new.path(), None).unwrap();
    assert_eq!(config.text("security.lockMode"), "pin");
    assert!(folders.new.path().join("vimrc").exists());
}

#[test]
fn passwords_are_asked_for_again_without_the_old_key() {
    let folders = Folders::new();
    fs::remove_file(folders.old.path().join(".key")).unwrap();
    let report = folders.import().unwrap();
    assert_eq!(item(&report, "Passwords").imported, 0);
    assert_eq!(folders.database().connections().unwrap().len(), 5);
}

#[test]
fn refuses_to_replace_existing_data() {
    let folders = Folders::new();
    folders.import().unwrap();
    let error = folders.import().unwrap_err();
    assert!(matches!(error, Error::ImportTargetExists(_)));
}

#[test]
fn failures_leave_no_database_behind() {
    let missing = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let error = import::run(missing.path(), new.path()).unwrap_err();
    assert!(matches!(error, Error::NothingToImport(_)));

    let older = Folders::new();
    older.change_old("ALTER TABLE tabs DROP COLUMN usedQueryId");
    let damaged = Folders::new();
    let path = damaged.old.path().join("app.db");
    let mut bytes = fs::read(&path).unwrap();
    bytes[4096..40960].fill(0xff);
    fs::write(&path, bytes).unwrap();
    for folders in [older, damaged] {
        let error = folders.import().unwrap_err();
        assert!(matches!(error, Error::UnreadableImport(_)), "{error}");
        let left: Vec<_> = files(folders.new.path()).into_iter().map(|f| f.0).collect();
        assert_eq!(left, ["key"]);
    }
}
