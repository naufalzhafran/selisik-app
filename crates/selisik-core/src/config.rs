//! `user.config.ini`: settings edited by hand. Each value comes from the first
//! of these that has it: the administrator's file, the user's file, the defaults.

use crate::connection::ConnectionKind;
use crate::{IoContext, Result};
use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;

pub const DEFAULTS: &str = include_str!("../default.config.ini");
pub const USER_FILE: &str = "user.config.ini";

const USER_TEMPLATE: &str = "\
; Selisik user configuration
; Settings here override the defaults. Restart Selisik after saving.
; All settings: https://github.com/naufalzhafran/selisik-app/blob/main/crates/selisik-core/default.config.ini
";

/// Settings from the Electron app that no longer do anything. An entry covers
/// everything below it.
const REMOVED: &[&str] = &[
    "azure",
    "pluginSystem",
    "plugins",
    "themeSystem",
    "keybindings.plugins",
    "keybindings.queryEditor.submitTabQuery",
    "keybindings.queryEditor.submitCurrentQuery",
    "keybindings.queryEditor.submitQueryToFile",
    "keybindings.queryEditor.submitCurrentQueryToFile",
    "general.workspaceSyncInterval",
    "general.downloadUserAgent",
    "security.disableSshConfigMatchExec",
    "db.bedrock",
    "db.bigquery",
    "db.cassandra",
    "db.clickhouse",
    "db.cockroachdb",
    "db.duckdb",
    "db.dynamodb",
    "db.firebird",
    "db.greengage",
    "db.mongodb",
    "db.oracle",
    "db.redshift",
    "db.snowflake",
    "db.sqlanywhere",
    "db.sqlserver",
    "db.starrocks",
    "db.surrealdb",
    "db.tidb",
    "db.trino",
];

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<String>),
}

type Layer = BTreeMap<String, Value>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    System,
    User,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Warning {
    pub source: Source,
    /// Section and key, such as `ui.queryEditor.maxResults`.
    pub path: String,
    pub problem: Problem,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Problem {
    /// No such setting. The value is ignored.
    Unrecognized,
    /// The setting belonged to a removed feature. The value is ignored.
    Removed,
    /// Text where a number is needed, for example. The value is ignored.
    WrongType,
    /// The administrator's file sets this too, and wins.
    SetBySystem,
}

#[derive(Clone, Debug)]
pub struct Config {
    system: Layer,
    user: Layer,
    defaults: Layer,
    pub warnings: Vec<Warning>,
}

impl Config {
    /// Reads the configuration files. Missing files count as empty.
    pub fn load(data_dir: &Path, system_file: Option<&Path>) -> Result<Self> {
        let system = system_file.map(read).transpose()?.unwrap_or_default();
        let user = read(&data_dir.join(USER_FILE))?;
        let config = Self::parse(&system, &user);
        for warning in &config.warnings {
            tracing::warn!(
                "Configuration: {} ({:?}, {:?} file)",
                warning.path,
                warning.problem,
                warning.source
            );
        }
        Ok(config)
    }

    pub fn parse(system: &str, user: &str) -> Self {
        let defaults = parse_ini(DEFAULTS);
        let mut warnings = Vec::new();
        let system = checked(parse_ini(system), &defaults, Source::System, &mut warnings);
        let user = checked(parse_ini(user), &defaults, Source::User, &mut warnings);
        for path in user.keys().filter(|path| system.contains_key(*path)) {
            warnings.push(Warning {
                source: Source::User,
                path: path.clone(),
                problem: Problem::SetBySystem,
            });
        }
        Self {
            system,
            user,
            defaults,
            warnings,
        }
    }

    /// Creates the user's file for editing, unless it exists.
    pub fn create_user_file(data_dir: &Path) -> Result<()> {
        let path = data_dir.join(USER_FILE);
        match fs::File::create_new(&path) {
            Ok(mut file) => file.write_all(USER_TEMPLATE.as_bytes()).at(&path),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error).at(&path),
        }
    }

    // The getters below panic if `default.config.ini` has no such setting, or
    // has another type for it: that is a typo in the calling code.

    pub fn bool(&self, path: &str) -> bool {
        match self.value(path) {
            Value::Bool(value) => *value,
            other => panic!("{path} is {other:?}, not true or false"),
        }
    }

    pub fn number(&self, path: &str) -> f64 {
        match self.value(path) {
            Value::Number(value) => *value,
            other => panic!("{path} is {other:?}, not a number"),
        }
    }

    pub fn text(&self, path: &str) -> &str {
        match self.value(path) {
            Value::Text(value) => value,
            other => panic!("{path} is {other:?}, not text"),
        }
    }

    pub fn list(&self, path: &str) -> &[String] {
        match self.value(path) {
            Value::List(value) => value,
            other => panic!("{path} is {other:?}, not a list"),
        }
    }

    /// The path of a database setting, for the getters above.
    pub fn db_path(kind: ConnectionKind, key: &str) -> String {
        let section = match kind {
            ConnectionKind::Postgres => "postgres",
            ConnectionKind::Mysql => "mysql",
            ConnectionKind::Mariadb => "mariadb",
            ConnectionKind::Sqlite => "sqlite",
            ConnectionKind::Redis => "redis",
        };
        format!("db.{section}.{key}")
    }

    /// Paths of all settings below a section, relative to it.
    pub(crate) fn keys<'a>(&'a self, section: &'a str) -> impl Iterator<Item = &'a str> {
        self.defaults
            .keys()
            .filter_map(move |path| path.strip_prefix(section)?.strip_prefix('.'))
    }

    /// A shortcut setting can be one value or a list.
    pub(crate) fn one_or_more(&self, path: &str) -> &[String] {
        match self.value(path) {
            Value::List(values) => values,
            Value::Text(value) if value.is_empty() => &[],
            Value::Text(value) => std::slice::from_ref(value),
            _ => &[],
        }
    }

    fn value(&self, path: &str) -> &Value {
        let shared = shared_path(path);
        [&self.system, &self.user, &self.defaults]
            .into_iter()
            .find_map(|layer| layer.get(path).or_else(|| layer.get(shared.as_deref()?)))
            .unwrap_or_else(|| panic!("{path} is not in default.config.ini"))
    }
}

fn read(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        result => result.at(path),
    }
}

/// `[db.default]` applies to every database, and `[ui.table.default]` to both grids.
fn shared_path(path: &str) -> Option<String> {
    if let Some(rest) = path.strip_prefix("db.") {
        return Some(format!("db.default.{}", rest.split_once('.')?.1));
    }
    let key = path
        .strip_prefix("ui.tableTable.")
        .or_else(|| path.strip_prefix("ui.resultTable."))?;
    Some(format!("ui.table.default.{key}"))
}

/// Drops values that can't be used, with a warning for each.
fn checked(layer: Layer, defaults: &Layer, source: Source, warnings: &mut Vec<Warning>) -> Layer {
    let mut result = Layer::new();
    for (path, value) in layer {
        let default = defaults.get(&path).or_else(|| {
            let shared = shared_path(&path)?;
            defaults.get(&shared)
        });
        let problem = match default {
            _ if is_removed(&path) => Problem::Removed,
            None => Problem::Unrecognized,
            Some(default) => match convert(value, default, &path) {
                Some(value) => {
                    result.insert(path, value);
                    continue;
                }
                None => Problem::WrongType,
            },
        };
        warnings.push(Warning {
            source,
            path,
            problem,
        });
    }
    result
}

fn is_removed(path: &str) -> bool {
    REMOVED.iter().any(|removed| {
        path.strip_prefix(removed)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    })
}

/// Fits a value to the type of its default.
fn convert(value: Value, default: &Value, path: &str) -> Option<Value> {
    let is_shortcut = path.starts_with("keybindings.");
    match (default, value) {
        (Value::Bool(_), value @ Value::Bool(_)) => Some(value),
        (Value::Number(_), value @ Value::Number(_)) => Some(value),
        (Value::List(_), value @ Value::List(_)) => Some(value),
        (Value::Text(_), value @ Value::List(_)) if is_shortcut => Some(value),
        (Value::Text(_), value) => Some(Value::Text(scalar_text(value)?)),
        (Value::List(_), value) => {
            let text = scalar_text(value)?;
            let items = if text.is_empty() { vec![] } else { vec![text] };
            Some(Value::List(items))
        }
        _ => None,
    }
}

fn scalar_text(value: Value) -> Option<String> {
    match value {
        Value::Bool(value) => Some(value.to_string()),
        Value::Number(value) => Some(value.to_string()),
        Value::Text(value) => Some(value),
        Value::List(_) => None,
    }
}

/// Follows the npm `ini` package: `key[]` adds to a list, a key without `=` is
/// true, and an unescaped `;` or `#` starts a comment.
fn parse_ini(text: &str) -> Layer {
    let mut layer = Layer::new();
    let mut section = String::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with([';', '#']) {
            continue;
        }
        if let Some((name, _)) = line.strip_prefix('[').and_then(|l| l.split_once(']')) {
            section = unquote(name);
            continue;
        }
        let (key, value) = match line.split_once('=') {
            Some((key, value)) => (unquote(key), parse_value(value.trim())),
            None => (unquote(line), Value::Bool(true)),
        };
        let (key, is_list) = match key.strip_suffix("[]") {
            Some(key) => (key, true),
            None => (key.as_str(), false),
        };
        let path = if section.is_empty() {
            key.to_string()
        } else {
            format!("{section}.{key}")
        };
        if !is_list {
            layer.insert(path, value);
            continue;
        }
        let item = scalar_text(value).filter(|item| !item.is_empty());
        let list = layer.entry(path).or_insert_with(|| Value::List(vec![]));
        if !matches!(list, Value::List(_)) {
            *list = Value::List(vec![]);
        }
        if let Value::List(items) = list {
            items.extend(item);
        }
    }
    layer
}

fn parse_value(raw: &str) -> Value {
    if is_quoted(raw) {
        return Value::Text(unquote(raw));
    }
    let text = unquote(raw);
    match text.as_str() {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        _ => match text.parse::<f64>() {
            Ok(number) if number.is_finite() => Value::Number(number),
            _ => Value::Text(text),
        },
    }
}

fn is_quoted(text: &str) -> bool {
    text.len() > 1
        && ['"', '\'']
            .iter()
            .any(|quote| text.starts_with(*quote) && text.ends_with(*quote))
}

/// Removes quotes, or the comment and escapes of an unquoted value.
fn unquote(text: &str) -> String {
    let text = text.trim();
    if is_quoted(text) {
        let inner = &text[1..text.len() - 1];
        return match text.starts_with('"') {
            true => serde_json::from_str(text).unwrap_or_else(|_| inner.into()),
            false => inner.into(),
        };
    }
    let mut result = String::new();
    let mut chars = text.chars().peekable();
    while let Some(char) = chars.next() {
        match (char, chars.peek()) {
            (';' | '#', _) => break,
            ('\\', Some(&next @ (';' | '#' | '\\'))) => {
                result.push(next);
                chars.next();
            }
            _ => result.push(char),
        }
    }
    let result = result.trim();
    if is_quoted(result) {
        return unquote(result);
    }
    result.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn warning(path: &str, problem: Problem) -> Warning {
        Warning {
            source: Source::User,
            path: path.into(),
            problem,
        }
    }

    #[test]
    fn defaults_have_the_expected_types() {
        let config = Config::parse("", "");
        assert_eq!(config.number("ui.queryEditor.maxResults"), 50_000.);
        assert_eq!(config.number("ui.tableList.itemHeight"), 22.8);
        assert_eq!(config.text("security.lockMode"), "disabled");
        assert!(!config.bool("security.allowRuntimeExtensions"));
        assert_eq!(
            config.list("security.activityEvents"),
            ["mousedown", "keydown"]
        );
        assert!(config.warnings.is_empty());
    }

    #[test]
    fn the_defaults_warn_about_nothing_when_used_as_the_user_file() {
        assert_eq!(Config::parse("", DEFAULTS).warnings, []);
    }

    #[test]
    fn database_settings_fall_back_to_the_shared_section() {
        let path = |kind, key| Config::db_path(kind, key);
        let config = Config::parse("", "");
        let max = |config: &Config, kind| config.number(&path(kind, "maxConnections"));
        assert_eq!(max(&config, ConnectionKind::Mysql), 10.);
        assert_eq!(max(&config, ConnectionKind::Redis), 8.);
        let named = path(ConnectionKind::Sqlite, "paramTypes.named");
        assert_eq!(config.list(&named), [":", "@"]);
        let named = path(ConnectionKind::Postgres, "paramTypes.named");
        assert!(config.list(&named).is_empty());
        assert!(config.bool("ui.tableTable.dataTypeColors"));

        // The user's shared section also beats a default for one database.
        let config = Config::parse("", "[db.default]\nmaxConnections = 3");
        assert_eq!(max(&config, ConnectionKind::Mysql), 3.);
    }

    #[test]
    fn the_system_file_wins_over_the_user_file() {
        let config = Config::parse(
            "[security]\nlockMode = pin",
            "[security]\nlockMode = disabled\nminPinLength = 8",
        );
        assert_eq!(config.text("security.lockMode"), "pin");
        assert_eq!(config.number("security.minPinLength"), 8.);
        assert_eq!(
            config.warnings,
            [warning("security.lockMode", Problem::SetBySystem)]
        );
    }

    #[test]
    fn unusable_values_keep_the_default_and_warn() {
        let config = Config::parse(
            "",
            "[ui.queryEditor]\nmaxResults = lots\nnope = 1\n[db.sqlserver]\nmaxConnections = 1",
        );
        assert_eq!(config.number("ui.queryEditor.maxResults"), 50_000.);
        assert_eq!(
            config.warnings,
            [
                warning("db.sqlserver.maxConnections", Problem::Removed),
                warning("ui.queryEditor.maxResults", Problem::WrongType),
                warning("ui.queryEditor.nope", Problem::Unrecognized),
            ]
        );
    }

    #[test]
    fn reads_ini_syntax() {
        let layer = parse_ini(
            "\u{feff}top = 1\r\n[a.b] ; note\nflag\nsemi = a\\;b ; note\n\
             quoted = \"x ; \\\"y\\\"\"\nsingle = '$' ; note\nempty =\nlist[] = 1\nlist[] =\nlist[] = 2",
        );
        let text = |value: &str| Value::Text(value.into());
        assert_eq!(layer["top"], Value::Number(1.));
        assert_eq!(layer["a.b.flag"], Value::Bool(true));
        assert_eq!(layer["a.b.semi"], text("a;b"));
        assert_eq!(layer["a.b.quoted"], text("x ; \"y\""));
        assert_eq!(layer["a.b.single"], text("$"));
        assert_eq!(layer["a.b.empty"], text(""));
        assert_eq!(layer["a.b.list"], Value::List(vec!["1".into(), "2".into()]));
    }

    #[test]
    fn quote_characters_can_be_set() {
        let config = Config::parse("", "[db.sqlite]\nautocompleteQuoteCharacter = `");
        assert_eq!(config.text("db.sqlite.autocompleteQuoteCharacter"), "`");
        assert_eq!(config.text("db.mysql.autocompleteQuoteCharacter"), "0");
    }

    #[test]
    fn creates_the_user_file_once() {
        let dir = tempfile::tempdir().unwrap();
        Config::create_user_file(dir.path()).unwrap();
        let path = dir.path().join(USER_FILE);
        assert_eq!(fs::read_to_string(&path).unwrap(), USER_TEMPLATE);
        fs::write(&path, "[security]\nlockMode = pin").unwrap();
        Config::create_user_file(dir.path()).unwrap();
        let config = Config::load(dir.path(), None).unwrap();
        assert_eq!(config.text("security.lockMode"), "pin");
    }
}
