//! Settings changed from the app's own screens and menus.

use crate::Result;
use crate::database::Database;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    /// Follows the system.
    #[default]
    Auto,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Keymap {
    #[default]
    Default,
    Vim,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortOrder {
    #[default]
    Asc,
    Desc,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowPosition {
    pub width: f64,
    pub height: f64,
    /// `None` centers the window.
    pub x: Option<f64>,
    pub y: Option<f64>,
}

/// Stored one per row, under the camelCase name. The names are the Electron
/// app's, which the importer relies on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub theme_id: String,
    pub appearance: Appearance,
    pub zoom_level: f64,
    pub editor_font_size: u32,
    pub keymap: Keymap,
    pub window_position: WindowPosition,
    pub window_maximized: bool,
    /// `native` or `client`: whose title bar and menu to show on Windows and Linux.
    pub menu_style: String,
    pub minimal_mode: bool,
    pub privacy_mode: bool,
    pub dont_confirm_window_close: bool,
    pub hide_results_dropdown: bool,
    /// Table list order: `id` or `name`.
    pub sort_order: String,
    pub connections_sort_by: String,
    pub connections_sort_order: SortOrder,
    pub pin_sort_field: String,
    pub pin_sort_order: SortOrder,
    pub last_export_path: String,
    #[serde(rename = "sqliteExtensionFile")]
    pub sqlite_extension_files: Vec<String>,
    pub primary_sidebar_open: bool,
    /// In pixels, without zoom.
    pub primary_sidebar_width: f64,
    pub secondary_sidebar_open: bool,
    pub secondary_sidebar_width: f64,
    /// The JSON viewer shows the rows that foreign keys point to.
    #[serde(rename = "expandFKDetailsByDefault")]
    pub expand_foreign_keys: bool,
    /// Diagrams show all columns, not only keys.
    pub diagram_all_columns: bool,
    /// The part of the window the list of connections takes, from 0 to 1.
    pub connections_sidebar_size: f64,
    /// The notice about the demo database is no longer needed.
    pub welcome_shown: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme_id: "default".into(),
            appearance: Appearance::Auto,
            zoom_level: 0.,
            editor_font_size: 14,
            keymap: Keymap::Default,
            window_position: WindowPosition {
                width: 1200.,
                height: 800.,
                x: None,
                y: None,
            },
            window_maximized: false,
            menu_style: if cfg!(windows) { "client" } else { "native" }.into(),
            minimal_mode: false,
            privacy_mode: false,
            dont_confirm_window_close: false,
            hide_results_dropdown: false,
            sort_order: "id".into(),
            connections_sort_by: "name".into(),
            connections_sort_order: SortOrder::Asc,
            pin_sort_field: "position".into(),
            pin_sort_order: SortOrder::Asc,
            last_export_path: String::new(),
            sqlite_extension_files: vec![],
            primary_sidebar_open: true,
            primary_sidebar_width: 240.,
            secondary_sidebar_open: false,
            secondary_sidebar_width: 240.,
            expand_foreign_keys: false,
            diagram_all_columns: false,
            connections_sidebar_size: 0.22,
            welcome_shown: true,
        }
    }
}

impl Settings {
    pub(crate) fn to_map(&self) -> Map<String, Value> {
        match serde_json::to_value(self) {
            Ok(Value::Object(map)) => map,
            other => unreachable!("settings are always an object, not {other:?}"),
        }
    }

    /// Changes one setting by its stored name. False if the name or value is
    /// not valid, which leaves the settings as they were.
    pub(crate) fn set(&mut self, key: &str, value: Value) -> bool {
        let mut map = self.to_map();
        let Some(current) = map.get_mut(key) else {
            return false;
        };
        *current = value;
        match serde_json::from_value(map.into()) {
            Ok(settings) => {
                *self = settings;
                true
            }
            Err(_) => false,
        }
    }
}

impl Database {
    /// Settings that were never saved, or can't be read, have their default.
    pub fn settings(&self) -> Result<Settings> {
        let mut settings = Settings::default();
        let mut statement = self.sql.prepare("SELECT key, value FROM setting")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let (key, value): (String, String) = row.try_into()?;
            let value = serde_json::from_str(&value).unwrap_or_default();
            if !settings.set(&key, value) {
                tracing::warn!("Setting {key} is not valid; the default applies");
            }
        }
        Ok(settings)
    }

    /// Changes settings, and saves the ones that are different.
    pub fn update_settings(&self, change: impl FnOnce(&mut Settings)) -> Result<Settings> {
        let transaction = self.sql.unchecked_transaction()?;
        let mut settings = self.settings()?;
        let before = settings.to_map();
        change(&mut settings);
        for (key, value) in settings.to_map() {
            if before.get(&key) != Some(&value) {
                transaction.execute(
                    "INSERT OR REPLACE INTO setting (key, value) VALUES (?, ?)",
                    params![key, value.to_string()],
                )?;
            }
        }
        transaction.commit()?;
        Ok(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_only_what_changed() {
        let dir = tempfile::tempdir().unwrap();
        let database = Database::open(dir.path()).unwrap();
        assert_eq!(database.settings().unwrap(), Settings::default());
        let changed = database
            .update_settings(|settings| {
                settings.appearance = Appearance::Dark;
                settings.sqlite_extension_files = vec!["/a.dylib".into()];
            })
            .unwrap();
        assert_eq!(database.settings().unwrap(), changed);
        let count = |sql: &str| -> i64 { database.sql.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(count("SELECT count(*) FROM setting"), 2);
    }

    #[test]
    fn one_unreadable_setting_does_not_affect_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let database = Database::open(dir.path()).unwrap();
        database
            .sql
            .execute_batch(
                r#"INSERT INTO setting VALUES
                   ('appearance', '"purple"'), ('themeId', '"dracula"'),
                   ('zoomLevel', 'broken'), ('future', '1')"#,
            )
            .unwrap();
        let settings = database.settings().unwrap();
        assert_eq!(settings.theme_id, "dracula");
        assert_eq!(settings.appearance, Appearance::Auto);
        assert_eq!(settings.zoom_level, 0.);
    }
}
