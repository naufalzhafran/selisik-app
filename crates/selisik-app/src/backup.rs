//! Saves a whole database to a file and reads it back, with the database's own
//! programs. SQLite needs none.

use selisik_core::connection::{ConnectionKind, SavedConnection};
use selisik_db::CancellationToken;
use std::env;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};

/// Older lines are dropped.
const MAX_LINES: usize = 2000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Content {
    #[default]
    All,
    Structure,
    Data,
}

impl Content {
    pub const ALL: [Self; 3] = [Self::All, Self::Structure, Self::Data];

    pub fn name(self) -> &'static str {
        match self {
            Self::All => "Structure and data",
            Self::Structure => "Structure only",
            Self::Data => "Data only",
        }
    }
}

/// The kind of file a backup is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileKind {
    /// PostgreSQL's own compressed format, for `pg_restore`.
    Archive,
    Script,
    /// A copy of an SQLite database.
    Database,
}

impl FileKind {
    pub fn of(kind: ConnectionKind) -> &'static [Self] {
        match kind {
            ConnectionKind::Postgres => &[Self::Archive, Self::Script],
            ConnectionKind::Sqlite => &[Self::Database],
            _ => &[Self::Script],
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Archive => "Custom archive",
            Self::Script => "SQL script",
            Self::Database => "SQLite database",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Archive => "dump",
            Self::Script => "sql",
            Self::Database => "db",
        }
    }

    /// Looks at how a file starts.
    pub fn read(path: &Path) -> io::Result<Self> {
        let mut start = Vec::new();
        File::open(path)?.take(16).read_to_end(&mut start)?;
        Ok(match start {
            start if start.starts_with(b"PGDMP") => Self::Archive,
            start if start.starts_with(b"SQLite format 3") => Self::Database,
            _ => Self::Script,
        })
    }
}

/// The programs that can do the work, best first.
pub(crate) fn programs(
    kind: ConnectionKind,
    file: FileKind,
    restore: bool,
) -> &'static [&'static str] {
    match (kind, restore, file) {
        (ConnectionKind::Postgres, false, _) => &["pg_dump"],
        (ConnectionKind::Postgres, true, FileKind::Archive) => &["pg_restore"],
        (ConnectionKind::Postgres, true, _) => &["psql"],
        (ConnectionKind::Mysql, false, _) => &["mysqldump", "mariadb-dump"],
        (ConnectionKind::Mysql, true, _) => &["mysql", "mariadb"],
        (ConnectionKind::Mariadb, false, _) => &["mariadb-dump", "mysqldump"],
        (ConnectionKind::Mariadb, true, _) => &["mariadb", "mysql"],
        _ => &[],
    }
}

/// Folders where installers put the programs. An app that is not started from
/// a terminal does not know them. `*` stands for each folder, newest first.
const FOLDERS: [&str; 12] = [
    "/opt/homebrew/bin",
    "/usr/local/bin",
    "/opt/homebrew/opt/*/bin",
    "/usr/local/opt/*/bin",
    "/Applications/Postgres.app/Contents/Versions/*/bin",
    "/Library/PostgreSQL/*/bin",
    "/usr/local/mysql/bin",
    "/usr/lib/postgresql/*/bin",
    "/usr/bin",
    "C:\\Program Files\\PostgreSQL\\*\\bin",
    "C:\\Program Files\\MySQL\\*\\bin",
    "C:\\Program Files\\MariaDB*\\bin",
];

fn expand(folder: &str) -> Vec<PathBuf> {
    let Some((before, after)) = folder.split_once('*') else {
        return vec![folder.into()];
    };
    let cut = before.rfind(['/', '\\']).map_or(0, |at| at + 1);
    let (parent, start) = before.split_at(cut);
    let entries = fs::read_dir(parent).into_iter().flatten().flatten();
    let names = entries.map(|entry| entry.file_name().to_string_lossy().into_owned());
    let mut names: Vec<_> = names.filter(|name| name.starts_with(start)).collect();
    let number = |name: &String| -> u32 {
        let digits = name.split(|letter: char| !letter.is_ascii_digit());
        let mut numbers = digits.filter_map(|part| part.parse().ok());
        numbers.next().unwrap_or(0)
    };
    names.sort_by_key(|name| std::cmp::Reverse(number(name)));
    let folder = |name: String| PathBuf::from(format!("{parent}{name}{after}"));
    names.into_iter().map(folder).collect()
}

pub(crate) fn find_program(names: &[&str]) -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let mut folders: Vec<_> = env::split_paths(&path).collect();
    folders.extend(FOLDERS.iter().flat_map(|folder| expand(folder)));
    names.iter().find_map(|name| {
        let name = format!("{name}{}", env::consts::EXE_SUFFIX);
        let files = folders.iter().filter(|folder| folder.is_absolute());
        let mut files = files.map(|folder| folder.join(&name));
        files.find(|file| file.is_file())
    })
}

/// A program and what it gets. The password is never one of its arguments,
/// because every user of the computer can see those.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Command {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    env: Vec<(&'static str, OsString)>,
    /// The options file of the MySQL programs, whose path is the first argument.
    options: Option<String>,
    /// What it reads from its input.
    input: Option<PathBuf>,
}

impl Command {
    /// The command as the user would type it.
    pub fn text(&self) -> String {
        let quote = |text: &std::ffi::OsStr| {
            let text = text.to_string_lossy().into_owned();
            let plain = |letter: char| letter.is_alphanumeric() || "-_=./:,@\\".contains(letter);
            match !text.is_empty() && text.chars().all(plain) {
                true => text,
                false => format!("'{}'", text.replace('\'', "'\\''")),
            }
        };
        let mut words = vec![quote(self.program.as_os_str())];
        words.extend(self.args.iter().map(|arg| quote(arg)));
        if let Some(input) = &self.input {
            words.push("<".into());
            words.push(quote(input.as_os_str()));
        }
        words.join(" ")
    }
}

fn filled(text: Option<&String>) -> Option<&String> {
    text.filter(|text| !text.is_empty())
}

/// Host, port and user as the PostgreSQL programs want them.
fn postgres(command: &mut Command, connection: &SavedConnection, database: &str) {
    let mut add = |name: &str, value: &str| command.args.push(format!("--{name}={value}").into());
    let mut port = connection.port;
    match filled(connection.socket_path.as_ref()).filter(|_| connection.use_socket) {
        Some(socket) => {
            // The programs want its folder, and find the name from the port.
            let folder = match socket.rsplit_once("/.s.PGSQL.") {
                Some((folder, number)) => {
                    port = number.parse().ok().or(port);
                    folder
                }
                None => socket,
            };
            add("host", folder);
        }
        None => add("host", connection.host.as_deref().unwrap_or("localhost")),
    }
    if let Some(port) = port {
        add("port", &port.to_string());
    }
    if let Some(user) = filled(connection.username.as_ref()) {
        add("username", user);
    }
    add("dbname", database);
    command.args.push("--no-password".into());
    if let Some(password) = filled(connection.password.as_ref()) {
        command.env.push(("PGPASSWORD", password.into()));
    }
    let mut mode = "disable";
    if connection.ssl && !connection.use_socket {
        let files = [
            ("PGSSLCERT", &connection.ssl_cert_file),
            ("PGSSLKEY", &connection.ssl_key_file),
        ];
        for (name, file) in files {
            if let Some(file) = filled(file.as_ref()) {
                command.env.push((name, file.into()));
            }
        }
        mode = "require";
        if connection.ssl_reject_unauthorized {
            // As strict as the connection of the app.
            mode = "verify-full";
            let root = filled(connection.ssl_ca_file.as_ref());
            let root = root.map_or("system".into(), OsString::from);
            command.env.push(("PGSSLROOTCERT", root));
        }
    }
    command.env.push(("PGSSLMODE", mode.into()));
}

/// The options file for the MySQL programs.
fn mysql(connection: &SavedConnection) -> String {
    let mut lines = vec!["[client]".to_string()];
    let mut add = |name: &str, value: &str| {
        let value = value.replace('\\', "\\\\").replace('"', "\\\"");
        let value = value.replace('\n', "\\n").replace('\r', "\\r");
        lines.push(format!("{name}=\"{value}\""));
    };
    if let Some(user) = filled(connection.username.as_ref()) {
        add("user", user);
    }
    add(
        "password",
        connection.password.as_deref().unwrap_or_default(),
    );
    match filled(connection.socket_path.as_ref()).filter(|_| connection.use_socket) {
        Some(socket) => add("socket", socket),
        None => {
            add("host", connection.host.as_deref().unwrap_or("localhost"));
            add("port", &connection.port.unwrap_or(3306).to_string());
            // They would look for a socket for the name `localhost`.
            add("protocol", "tcp");
            // MySQL and MariaDB have different options. `loose` skips those
            // that the program does not know.
            let files = [
                ("ssl-ca", &connection.ssl_ca_file),
                ("ssl-cert", &connection.ssl_cert_file),
                ("ssl-key", &connection.ssl_key_file),
            ];
            match (connection.ssl, connection.ssl_reject_unauthorized) {
                (false, _) => {
                    add("loose-ssl-mode", "PREFERRED");
                    add("loose-ssl-verify-server-cert", "0");
                }
                (true, false) => {
                    add("loose-ssl-mode", "REQUIRED");
                    add("loose-ssl", "1");
                    add("loose-ssl-verify-server-cert", "0");
                }
                (true, true) => {
                    add("loose-ssl-mode", "VERIFY_IDENTITY");
                    add("loose-ssl", "1");
                    add("loose-ssl-verify-server-cert", "1");
                }
            }
            for (name, file) in files {
                if let Some(file) = filled(file.as_ref()).filter(|_| connection.ssl) {
                    add(name, file);
                }
            }
        }
    }
    // For older servers, and for users without all rights.
    lines.push("[mysqldump]\nloose-column-statistics=0\nloose-no-tablespaces".into());
    lines.join("\n")
}

/// The command that writes a backup to a file.
pub(crate) fn dump(
    program: PathBuf,
    connection: &SavedConnection,
    database: &str,
    kind: FileKind,
    content: Content,
    path: &Path,
) -> Command {
    let mut command = Command {
        program,
        ..Command::default()
    };
    let file = |name: &str| {
        let mut arg = OsString::from(name);
        arg.push(path);
        arg
    };
    if connection.kind == ConnectionKind::Postgres {
        postgres(&mut command, connection, database);
        command.args.push(match kind {
            FileKind::Archive => "--format=custom".into(),
            _ => "--format=plain".into(),
        });
        match content {
            Content::All => {}
            Content::Structure => command.args.push("--schema-only".into()),
            Content::Data => command.args.push("--data-only".into()),
        }
        command.args.push("--verbose".into());
        command.args.push(file("--file="));
        return command;
    }
    command.options = Some(mysql(connection));
    let args = [
        "--single-transaction",
        "--routines",
        "--triggers",
        "--verbose",
    ];
    command.args.extend(args.map(OsString::from));
    match content {
        Content::All => {}
        Content::Structure => command.args.push("--no-data".into()),
        Content::Data => command.args.push("--no-create-info".into()),
    }
    command.args.push(file("--result-file="));
    // A name can start with a dash.
    command.args.push("--".into());
    command.args.push(database.into());
    command
}

/// The command that reads a backup. `clean` drops what is there first.
pub(crate) fn restore(
    program: PathBuf,
    connection: &SavedConnection,
    database: &str,
    kind: FileKind,
    clean: bool,
    path: &Path,
) -> Command {
    let mut command = Command {
        program,
        ..Command::default()
    };
    if connection.kind == ConnectionKind::Postgres {
        postgres(&mut command, connection, database);
        // All of it or nothing.
        command.args.push("--single-transaction".into());
        if kind == FileKind::Archive {
            command.args.push("--verbose".into());
            if clean {
                command.args.push("--clean".into());
                command.args.push("--if-exists".into());
            }
            command.args.push("--".into());
            command.args.push(path.into());
        } else {
            let args = ["--no-psqlrc", "--set=ON_ERROR_STOP=1"];
            command.args.extend(args.map(OsString::from));
            let mut file = OsString::from("--file=");
            file.push(path);
            command.args.push(file);
        }
        return command;
    }
    command.options = Some(mysql(connection));
    // Without the commands of the program, which could run others.
    command.args.push("--binary-mode".into());
    command.args.push("--".into());
    command.args.push(database.into());
    command.input = Some(path.into());
    command
}

/// What a program writes while it runs.
#[derive(Clone, Debug, Default)]
pub(crate) struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    pub fn add(&self, line: impl Into<String>) {
        let mut lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.len() >= MAX_LINES {
            lines.drain(..MAX_LINES / 10);
        }
        lines.push(line.into());
    }

    pub fn lines(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// A file only the user can read, which is gone afterwards.
struct Secret(PathBuf);

impl Secret {
    fn write(dir: &Path, text: &str) -> io::Result<Self> {
        for number in 0.. {
            let path = dir.join(format!("client-{}-{number}.cnf", std::process::id()));
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            match options.open(&path) {
                Ok(mut file) => {
                    let secret = Self(path);
                    file.write_all(text.as_bytes())?;
                    return Ok(secret);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists && number < 100 => {}
                Err(error) => return Err(error),
            }
        }
        unreachable!("the loop ends with a file or an error")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_file(&self.0) {
            tracing::error!("A temporary options file could not be removed: {error}");
        }
    }
}

async fn collect(source: impl AsyncRead + Unpin, log: Log) {
    let mut source = BufReader::new(source);
    let mut line = Vec::new();
    while source
        .read_until(b'\n', &mut line)
        .await
        .is_ok_and(|read| read > 0)
    {
        log.add(String::from_utf8_lossy(&line).trim_end());
        line.clear();
    }
}

/// Runs a command to its end. Returns `false` if it was stopped.
pub(crate) async fn run(
    command: Command,
    private_dir: PathBuf,
    log: Log,
    cancel: CancellationToken,
) -> Result<bool, String> {
    let show = |error: io::Error| error.to_string();
    let secret = command.options.as_ref();
    let secret = secret.map(|text| Secret::write(&private_dir, text));
    let secret = secret.transpose().map_err(show)?;
    let mut process = tokio::process::Command::new(&command.program);
    if let Some(Secret(path)) = &secret {
        // Has to be the first one.
        let mut arg = OsString::from("--defaults-extra-file=");
        arg.push(path);
        process.arg(arg);
    }
    process
        .args(&command.args)
        .envs(command.env.iter().cloned());
    let input = match &command.input {
        Some(path) => File::open(path).map_err(show)?.into(),
        None => Stdio::null(),
    };
    process
        .stdin(input)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Also when the app closes.
    process.kill_on_drop(true);
    let started = process.spawn();
    let mut child = started.map_err(|error| {
        let name = command.program.display();
        format!("{name} could not be started: {error}")
    })?;
    let (out, errors) = (child.stdout.take(), child.stderr.take());
    let logs = async {
        tokio::join!(
            async {
                if let Some(out) = out {
                    collect(out, log.clone()).await;
                }
            },
            async {
                if let Some(errors) = errors {
                    collect(errors, log.clone()).await;
                }
            }
        );
    };
    let status = tokio::select! {
        (status, ()) = async { tokio::join!(child.wait(), logs) } => Some(status),
        () = cancel.cancelled() => None,
    };
    let Some(status) = status else {
        child.kill().await.map_err(show)?;
        return Ok(false);
    };
    let status = status.map_err(show)?;
    if status.success() {
        return Ok(true);
    }
    let name = command.program.file_stem().unwrap_or_default();
    let last = log.lines().into_iter().rfind(|line| !line.is_empty());
    let last = last.unwrap_or_else(|| status.to_string());
    Err(format!("{}: {last}", name.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection(kind: ConnectionKind) -> SavedConnection {
        let mut connection = SavedConnection::new(kind);
        connection.username = Some("me".into());
        connection.password = Some("s\"ec\\ret".into());
        connection
    }

    #[test]
    fn writes_commands() {
        let mut to = connection(ConnectionKind::Postgres);
        let path = Path::new("/tmp/a b.dump");
        let command = dump(
            "pg_dump".into(),
            &to,
            "shop",
            FileKind::Archive,
            Content::Data,
            path,
        );
        assert_eq!(
            command.text(),
            "pg_dump --host=localhost --port=5432 --username=me --dbname=shop --no-password \
             --format=custom --data-only --verbose '--file=/tmp/a b.dump'"
        );
        assert!(command.env.contains(&("PGPASSWORD", "s\"ec\\ret".into())));
        assert!(command.env.contains(&("PGSSLMODE", "disable".into())));
        to.ssl = true;
        let command = restore("psql".into(), &to, "shop", FileKind::Script, true, path);
        assert!(command.env.contains(&("PGSSLMODE", "verify-full".into())));
        assert!(command.env.contains(&("PGSSLROOTCERT", "system".into())));
        to.use_socket = true;
        to.socket_path = Some("/var/run/.s.PGSQL.6000".into());
        let command = restore("psql".into(), &to, "shop", FileKind::Script, true, path);
        assert!(
            command
                .text()
                .starts_with("psql --host=/var/run --port=6000")
        );

        let to = connection(ConnectionKind::Mysql);
        let command = dump(
            "mysqldump".into(),
            &to,
            "-x",
            FileKind::Script,
            Content::All,
            path,
        );
        assert!(!command.text().contains("ec"));
        assert!(
            command
                .text()
                .ends_with("'--result-file=/tmp/a b.dump' -- -x")
        );
        let options = command.options.unwrap();
        assert!(options.contains("password=\"s\\\"ec\\\\ret\"\n"));
        let command = restore("mysql".into(), &to, "shop", FileKind::Script, true, path);
        assert_eq!(
            command.text(),
            "mysql --binary-mode -- shop '<' '/tmp/a b.dump'".replace("'<'", "<")
        );
    }

    #[test]
    fn tells_files_apart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        let kind = |text: &str| {
            fs::write(&path, text).unwrap();
            FileKind::read(&path).unwrap()
        };
        assert_eq!(kind("PGDMP\u{1}"), FileKind::Archive);
        assert_eq!(kind("SQLite format 3\0..."), FileKind::Database);
        assert_eq!(kind(""), FileKind::Script);
    }

    #[cfg(unix)]
    #[test]
    fn runs_programs() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("tool");
        let script = "#!/bin/sh\ncat \"${1#*=}\" >&2; cat; echo; [ \"$2\" = ok ] || sleep \"$2\"\n";
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let input = dir.path().join("input");
        fs::write(&input, "from the file").unwrap();
        let command = |arg: &str| Command {
            program: program.clone(),
            args: vec![arg.into()],
            options: Some("[client]".into()),
            input: Some(input.clone()),
            ..Command::default()
        };
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let log = Log::default();
            let cancel = CancellationToken::new();
            let start = async |arg: &str| {
                let dir = dir.path().to_path_buf();
                run(command(arg), dir, log.clone(), cancel.clone()).await
            };
            assert_eq!(start("ok").await, Ok(true));
            let mut lines = log.lines();
            lines.sort();
            assert_eq!(lines, ["[client]", "from the file"]);
            assert!(start("wrong").await.unwrap_err().starts_with("tool: "));
            let stop = async {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                cancel.cancel();
            };
            assert_eq!(tokio::join!(start("30"), stop).0, Ok(false));
            // The options are gone.
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        });
    }
}
