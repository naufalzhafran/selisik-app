//! Writes the rows of a table or a query to a file.

use crate::cell::{json, text};
use selisik_db::sql::Dialect;
use selisik_db::{
    CancellationToken, Driver, Field, Filter, TableKind, TableQuery, TableRef, Value,
};
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FileFormat {
    #[default]
    Csv,
    Json,
    JsonLines,
    Sql,
}

impl FileFormat {
    pub const ALL: [Self; 4] = [Self::Csv, Self::Json, Self::JsonLines, Self::Sql];

    pub fn name(self) -> &'static str {
        match self {
            Self::Csv => "CSV",
            Self::Json => "JSON",
            Self::JsonLines => "JSON Lines",
            Self::Sql => "SQL",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
            Self::JsonLines => "jsonl",
            Self::Sql => "sql",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Options {
    pub format: FileFormat,
    /// CSV only, like the header.
    pub delimiter: String,
    pub header: bool,
    /// JSON only.
    pub pretty: bool,
    /// SQL only, like what follows.
    pub schema: bool,
    pub create_table: bool,
    pub keep_order: bool,
    /// How many rows are read at once.
    pub chunk: usize,
    /// Whether nothing is left of an export that did not finish.
    pub delete_on_abort: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            format: FileFormat::Csv,
            delimiter: ",".into(),
            header: true,
            pretty: false,
            schema: false,
            create_table: false,
            keep_order: false,
            chunk: 100,
            delete_on_abort: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Source {
    Table {
        table: TableRef,
        kind: TableKind,
        filter: Filter,
    },
    Query {
        name: String,
        sql: String,
    },
}

impl Source {
    pub fn name(&self) -> &str {
        match self {
            Self::Table { table, .. } => &table.name,
            Self::Query { name, .. } => name,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Export {
    pub source: Source,
    pub options: Options,
    pub path: PathBuf,
}

/// How far work in the background is, and the way to stop it.
#[derive(Debug, Default)]
pub(crate) struct Progress {
    pub done: AtomicU64,
    /// How many there are, plus one. 0 if that is not known.
    total: AtomicU64,
    pub cancel: CancellationToken,
}

impl Progress {
    pub fn set_total(&self, total: u64) {
        self.total.store(total + 1, Ordering::Relaxed);
    }

    /// From 0 to 1, or `None` if the end is not known.
    pub fn part(&self) -> Option<f32> {
        let total = self.total.load(Ordering::Relaxed).checked_sub(1)?;
        let done = self.done.load(Ordering::Relaxed);
        Some(match total {
            0 => 0.,
            _ => (done as f64 / total as f64).min(1.) as f32,
        })
    }

    /// Such as `42%` or `1,200 rows`.
    pub fn text(&self) -> String {
        match self.part() {
            Some(part) => format!("{}%", (part * 100.).floor()),
            None => {
                let done = self.done.load(Ordering::Relaxed);
                format!("{} rows", crate::table::grouped(done))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// How many rows were written.
    Done(u64),
    Aborted,
}

/// Gives columns with the same name a number, so that no value is lost.
fn unique_names(fields: &[Field]) -> Vec<String> {
    let mut names: Vec<String> = Vec::with_capacity(fields.len());
    for field in fields {
        let mut name = field.name.clone();
        let mut number = 1;
        while names.contains(&name) {
            number += 1;
            name = format!("{}_{number}", field.name);
        }
        names.push(name);
    }
    names
}

/// A value for a CSV file, in quotes if it needs them.
fn csv_value(value: &str, delimiter: &str) -> String {
    let needs = value.contains(['\n', '\r', '"'])
        || value.contains(delimiter)
        || value.starts_with(' ')
        || value.ends_with(' ');
    match needs {
        true => format!("\"{}\"", value.replace('"', "\"\"")),
        false => value.into(),
    }
}

/// Turns rows into text.
struct Writer<'a> {
    options: &'a Options,
    dialect: Option<Dialect>,
    table: Option<TableRef>,
    names: Vec<String>,
    /// The order the columns are written in.
    order: Vec<usize>,
    any: bool,
}

impl<'a> Writer<'a> {
    fn new(
        options: &'a Options,
        dialect: Option<Dialect>,
        table: Option<TableRef>,
        fields: &[Field],
    ) -> Self {
        let names = unique_names(fields);
        let mut order: Vec<_> = (0..names.len()).collect();
        if options.format == FileFormat::Sql && !options.keep_order {
            order.sort_by_key(|index| &names[*index]);
        }
        Self {
            options,
            dialect,
            table,
            names,
            order,
            any: false,
        }
    }

    fn start(&self, out: &mut impl Write) -> io::Result<()> {
        match self.options.format {
            FileFormat::Csv if self.options.header && !self.names.is_empty() => {
                let names = self.names.iter();
                let names = names.map(|name| csv_value(name, &self.options.delimiter));
                let names: Vec<_> = names.collect();
                writeln!(out, "{}", names.join(&self.options.delimiter))
            }
            FileFormat::Json => out.write_all(b"[\n"),
            _ => Ok(()),
        }
    }

    fn row(&mut self, row: &[Value], out: &mut impl Write) -> io::Result<()> {
        let object = || -> serde_json::Value {
            let fields = self.names.iter().cloned().zip(row.iter().map(json));
            serde_json::Value::Object(fields.collect())
        };
        match self.options.format {
            FileFormat::Csv => {
                let values = row.iter();
                let values = values.map(|value| csv_value(&text(value), &self.options.delimiter));
                let values: Vec<_> = values.collect();
                writeln!(out, "{}", values.join(&self.options.delimiter))?;
            }
            FileFormat::Json => {
                if self.any {
                    out.write_all(b",\n")?;
                }
                let object = match self.options.pretty {
                    true => serde_json::to_string_pretty(&object())?,
                    false => object().to_string(),
                };
                write!(out, "  {}", object.replace('\n', "\n  "))?;
            }
            FileFormat::JsonLines => writeln!(out, "{}", object())?,
            FileFormat::Sql => {
                let (Some(dialect), Some(table)) = (self.dialect, &self.table) else {
                    return Err(io::Error::other("Only tables can be exported as SQL"));
                };
                let order = self.order.iter();
                let names: Vec<_> = order
                    .clone()
                    .map(|index| dialect.quote(&self.names[*index]))
                    .collect();
                let values: Vec<_> = order.map(|index| dialect.value(&row[*index])).collect();
                writeln!(
                    out,
                    "insert into {} ({}) values ({});",
                    dialect.table(table),
                    names.join(", "),
                    values.join(", ")
                )?;
            }
        }
        self.any = true;
        Ok(())
    }

    fn end(&self, out: &mut impl Write) -> io::Result<()> {
        match self.options.format {
            FileFormat::Json if self.any => out.write_all(b"\n]"),
            FileFormat::Json => out.write_all(b"]"),
            _ => Ok(()),
        }
    }
}

/// A file that gets its name when it is complete, so that a file that is there
/// already is only replaced by a whole one.
pub(crate) struct PartFile {
    part: PathBuf,
    path: PathBuf,
    kept: bool,
}

impl PartFile {
    pub fn create(path: &Path) -> io::Result<(Self, File)> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        for number in 0.. {
            let part = path.with_file_name(format!("{name}.{number}.part"));
            match File::create_new(&part) {
                Ok(file) => {
                    let part = Self {
                        part,
                        path: path.into(),
                        kept: false,
                    };
                    return Ok((part, file));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists && number < 100 => {}
                Err(error) => return Err(error),
            }
        }
        unreachable!("the loop ends with a file or an error")
    }

    pub fn part(&self) -> &Path {
        &self.part
    }

    /// Gives the file its name.
    pub fn keep(mut self) -> io::Result<()> {
        fs::rename(&self.part, &self.path)?;
        self.kept = true;
        Ok(())
    }
}

impl Drop for PartFile {
    fn drop(&mut self) {
        if !self.kept
            && let Err(error) = fs::remove_file(&self.part)
        {
            tracing::warn!("An unfinished file could not be removed: {error}");
        }
    }
}

/// Runs an export to its end. The message of an error is for the user.
pub(crate) async fn run(
    driver: Arc<dyn Driver>,
    export: Export,
    progress: Arc<Progress>,
) -> Result<Outcome, String> {
    let (part, file) = PartFile::create(&export.path).map_err(|error| error.to_string())?;
    let mut out = BufWriter::new(file);
    let work = write(driver.as_ref(), &export, &progress, &mut out);
    let result = tokio::select! {
        result = work => result,
        () = progress.cancel.cancelled() => Ok(Outcome::Aborted),
    };
    let result = result.and_then(|outcome| {
        out.flush().map_err(|error| error.to_string())?;
        Ok(outcome)
    });
    // Windows does not rename an open file.
    drop(out);
    if matches!(result, Ok(Outcome::Done(_))) || !export.options.delete_on_abort {
        part.keep().map_err(|error| error.to_string())?;
    }
    result
}

async fn write(
    driver: &dyn Driver,
    export: &Export,
    progress: &Progress,
    out: &mut impl Write,
) -> Result<Outcome, String> {
    let show = |error: selisik_db::Error| error.to_string();
    let options = &export.options;
    let sql = options.format == FileFormat::Sql;
    let chunk = options.chunk.max(1);
    let (mut stream, table) = match &export.source {
        Source::Table {
            table,
            kind,
            filter,
        } => {
            let mut columns = Vec::new();
            if sql {
                // The database refuses values for generated columns.
                let all = driver.list_columns(Some(table)).await.map_err(show)?;
                if all.iter().any(|column| column.generated) {
                    let own = all.into_iter().filter(|column| !column.generated);
                    columns = own.map(|column| column.name).collect();
                }
            }
            if sql && options.create_table {
                let script = match kind {
                    TableKind::Table => driver.table_script(table).await,
                    _ => driver.view_script(table, *kind).await,
                };
                let script = script.map_err(show)?;
                let script = script.trim_end().trim_end_matches(';');
                writeln!(out, "{script};").map_err(|error| error.to_string())?;
            }
            let query = TableQuery {
                table: table.clone(),
                columns,
                filter: filter.clone(),
                ..TableQuery::default()
            };
            let stream = driver.select_stream(&query, chunk).await.map_err(show)?;
            let name = TableRef {
                schema: table.schema.clone().filter(|_| options.schema),
                name: table.name.clone(),
            };
            (stream, Some(name))
        }
        Source::Query { sql, .. } => (driver.stream(sql, chunk).await.map_err(show)?, None),
    };
    if let Some(total) = stream.total_rows {
        progress.set_total(total);
    }
    let mut writer = Writer::new(options, driver.dialect(), table, &stream.fields);
    let failed = |error: io::Error| error.to_string();
    writer.start(out).map_err(failed)?;
    let mut count = 0;
    while let Some(rows) = stream.next().await {
        let rows = rows.map_err(show)?;
        for row in &rows {
            writer.row(row, out).map_err(failed)?;
        }
        count += rows.len() as u64;
        progress.done.store(count, Ordering::Relaxed);
    }
    writer.end(out).map_err(failed)?;
    Ok(Outcome::Done(count))
}

/// A name for a file: lower case letters, digits and single underscores.
pub(crate) fn file_name(name: &str) -> String {
    let words = name.split(|letter: char| !letter.is_ascii_alphanumeric());
    let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
    match words.is_empty() {
        true => "query".into(),
        false => words.join("_").to_lowercase(),
    }
}

/// The proposed name of the file, without its extension.
pub(crate) fn default_name(source: &Source, time: &str) -> String {
    match source {
        Source::Table { table, .. } => {
            let schema = table.schema.as_ref().map(|schema| format!("{schema}_"));
            // Names in a database can have any letter.
            let name = format!("{}{}", schema.unwrap_or_default(), table.name);
            format!("{}_export_{time}", safe_name(&name))
        }
        Source::Query { name, .. } => format!("{}_{time}", file_name(name)),
    }
}

/// Replaces what a file name cannot have.
pub(crate) fn safe_name(name: &str) -> String {
    let not = ['/', '\\', ':', '*', '?', '"', '<', '>', '|'];
    name.replace(
        |letter: char| letter.is_control() || not.contains(&letter),
        "_",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use selisik_core::connection::{ConnectionKind, SavedConnection};
    use selisik_db::Limits;

    fn on_runtime<T>(work: impl Future<Output = T>) -> T {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build();
        runtime.unwrap().block_on(work)
    }

    async fn driver(dir: &Path) -> Arc<dyn Driver> {
        let file = dir.join("test.db");
        rusqlite::Connection::open(&file)
            .unwrap()
            .execute_batch(
                "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT, \
                 size REAL, long INTEGER GENERATED ALWAYS AS (length(body)));
                 INSERT INTO notes VALUES (1, 'a \"b\", c', 1.5), (2, NULL, NULL), \
                 (3, 'it''s' || char(10) || 'two', 2.0);",
            )
            .unwrap();
        let mut connection = SavedConnection::new(ConnectionKind::Sqlite);
        connection.database = Some(file.to_string_lossy().into_owned());
        selisik_db::connect(&connection, &Limits::default())
            .await
            .unwrap()
    }

    fn table(filter: Filter) -> Source {
        Source::Table {
            table: "notes".into(),
            kind: TableKind::Table,
            filter,
        }
    }

    #[test]
    fn writes_every_format() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out");
        on_runtime(async {
            let driver = driver(dir.path()).await;
            let write = async |source: Source, options: Options| {
                let export = Export {
                    source,
                    options,
                    path: path.clone(),
                };
                let progress = Arc::new(Progress::default());
                let result = run(driver.clone(), export, progress.clone()).await;
                assert!(matches!(result, Ok(Outcome::Done(_))), "{result:?}");
                (fs::read_to_string(&path).unwrap(), progress.text())
            };
            let all = || table(Filter::default());
            let format = |format| Options {
                format,
                chunk: 2,
                ..Options::default()
            };
            let (text, progress) = write(all(), format(FileFormat::Csv)).await;
            assert_eq!(
                text,
                "id,body,size,long\n1,\"a \"\"b\"\", c\",1.5,8\n2,,,\n3,\"it's\ntwo\",2,8\n"
            );
            assert_eq!(progress, "100%");

            let options = Options {
                delimiter: ";".into(),
                header: false,
                ..format(FileFormat::Csv)
            };
            let filter = Filter::Sql("id < 3".into());
            let (text, _) = write(table(filter), options).await;
            assert_eq!(text, "1;\"a \"\"b\"\", c\";1.5;8\n2;;;\n");

            let query = |sql: &str| Source::Query {
                name: "Q".into(),
                sql: sql.into(),
            };
            let twice = "SELECT id, id FROM notes WHERE id < 3";
            let (text, progress) = write(query(twice), format(FileFormat::Json)).await;
            assert_eq!(
                text,
                "[\n  {\"id\":1,\"id_2\":1},\n  {\"id\":2,\"id_2\":2}\n]"
            );
            assert_eq!(progress, "2 rows");
            let none = "SELECT id FROM notes WHERE id > 9";
            let (text, _) = write(query(none), format(FileFormat::Json)).await;
            assert_eq!(text, "[\n]");
            let options = Options {
                pretty: true,
                ..format(FileFormat::Json)
            };
            let (text, _) = write(query("SELECT 1 AS a"), options).await;
            assert_eq!(text, "[\n  {\n    \"a\": 1\n  }\n]");
            let (text, _) = write(query(twice), format(FileFormat::JsonLines)).await;
            assert_eq!(text, "{\"id\":1,\"id_2\":1}\n{\"id\":2,\"id_2\":2}\n");

            let (text, _) = write(all(), format(FileFormat::Sql)).await;
            let first = text.lines().next().unwrap().to_string();
            let values = "(\"body\", \"id\", \"size\") values ('a \"b\", c', 1, 1.5);";
            assert_eq!(first, format!("insert into \"notes\" {values}"));
            let options = Options {
                create_table: true,
                keep_order: true,
                ..format(FileFormat::Sql)
            };
            // The script makes the same table again.
            let (text, _) = write(all(), options).await;
            let copy = rusqlite::Connection::open_in_memory().unwrap();
            copy.execute_batch(&text).unwrap();
            let sum: i64 = copy
                .query_row("SELECT sum(long) FROM notes", [], |row| row.get(0))
                .unwrap();
            assert_eq!(sum, 16);
        });
    }

    #[test]
    fn keeps_files_that_were_there() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.csv");
        fs::write(&path, "before").unwrap();
        on_runtime(async {
            let driver = driver(dir.path()).await;
            let mut export = Export {
                source: Source::Query {
                    name: "Q".into(),
                    sql: "SELECT * FROM missing".into(),
                },
                options: Options::default(),
                path: path.clone(),
            };
            let progress = Arc::new(Progress::default());
            let result = run(driver.clone(), export.clone(), progress.clone()).await;
            assert!(result.unwrap_err().contains("missing"));
            assert_eq!(fs::read_to_string(&path).unwrap(), "before");

            progress.cancel.cancel();
            let endless = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) \
                           SELECT i FROM n";
            export.source = Source::Query {
                name: "Q".into(),
                sql: endless.into(),
            };
            let result = run(driver.clone(), export, progress).await;
            assert_eq!(result, Ok(Outcome::Aborted));
            assert_eq!(fs::read_to_string(&path).unwrap(), "before");
            // Nothing else is left.
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        });
    }

    #[test]
    fn names_files() {
        assert_eq!(file_name("  My query: #1! "), "my_query_1");
        assert_eq!(file_name("??"), "query");
        let table = Source::Table {
            table: TableRef::new(Some("public"), "a/b"),
            kind: TableKind::Table,
            filter: Filter::default(),
        };
        assert_eq!(default_name(&table, "T"), "public_a_b_export_T");
    }
}
