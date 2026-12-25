//! Reads the rows of a file and adds them to a table.

use crate::export::{FileFormat, Progress};
use csv::StringRecord;
use selisik_db::sql::Dialect;
use selisik_db::{Batch, Column, Driver, Insert, NewColumn, RowData, TableRef, Value};
use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use std::fmt;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::mpsc;

/// How many rows one statement adds, and how long it can get.
const ROWS: usize = 500;
const BYTES: usize = 500_000;
const PREVIEW: usize = 5;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReadOptions {
    pub format: FileFormat,
    /// CSV only, like the header.
    pub delimiter: u8,
    pub header: bool,
}

/// What the values of a column in the file could be.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Guess {
    /// There are no values.
    #[default]
    Empty,
    Bool,
    Int,
    BigInt,
    Float,
    Date,
    Time,
    /// A time with its time zone.
    ZonedTime,
    Text,
    Json,
}

impl Guess {
    fn of(value: &Value) -> Self {
        let text = match value {
            Value::Null => return Self::Empty,
            Value::Bool(_) => return Self::Bool,
            Value::Int(number) => return Self::int(*number),
            Value::UInt(_) | Value::Decimal(_) | Value::Float(_) => return Self::Float,
            Value::Json(_) | Value::Array(_) => return Self::Json,
            Value::Bytes(_) => return Self::Text,
            Value::Text(text) => text.as_str(),
        };
        if text.is_empty() {
            return Self::Empty;
        }
        if text.eq_ignore_ascii_case("true") || text.eq_ignore_ascii_case("false") {
            return Self::Bool;
        }
        let digits = text.strip_prefix('-').unwrap_or(text);
        // A number such as 007 is a code, and would lose its zeros.
        let code = digits.len() > 1 && digits.starts_with('0') && !digits.starts_with("0.");
        let start = digits.starts_with(|letter: char| letter.is_ascii_digit());
        if start && !code {
            if let Ok(number) = text.parse() {
                return Self::int(number);
            }
            let all_digits = digits.bytes().all(|letter| letter.is_ascii_digit());
            if !all_digits && text.parse::<f64>().is_ok_and(f64::is_finite) {
                return Self::Float;
            }
        }
        time(text)
    }

    fn int(number: i64) -> Self {
        match i32::try_from(number) {
            Ok(_) => Self::Int,
            Err(_) => Self::BigInt,
        }
    }

    /// What fits both.
    fn and(self, other: Self) -> Self {
        use Guess::{BigInt, Date, Empty, Float, Int, Text, Time};
        match (self, other) {
            (one, other) if one == other => one,
            (Empty, other) | (other, Empty) => other,
            (Int, BigInt) | (BigInt, Int) => BigInt,
            (Int | BigInt, Float) | (Float, Int | BigInt) => Float,
            (Date, Time) | (Time, Date) => Time,
            _ => Text,
        }
    }

    /// The type of a new column for these values.
    pub fn data_type(self, longest: usize, dialect: Dialect) -> String {
        use Dialect::{Mysql, Postgres, Sqlite};
        let name = match (self, dialect) {
            (Self::Bool, _) => "BOOLEAN",
            (Self::Int, _) => "INTEGER",
            (Self::BigInt, _) => "BIGINT",
            (Self::Float, Postgres) => "DOUBLE PRECISION",
            (Self::Float, Mysql) => "DOUBLE",
            (Self::Float, Sqlite) => "REAL",
            (Self::Date, _) => "DATE",
            (Self::Time, Postgres) => "TIMESTAMP",
            (Self::Time, Mysql | Sqlite) => "DATETIME",
            (Self::ZonedTime, Postgres) => "TIMESTAMPTZ",
            (Self::Json, Postgres) => "JSONB",
            (Self::Json, Mysql) => "JSON",
            // MySQL counts the bytes of a TEXT, and stops at 65,535.
            _ if longest > 16_000 && dialect == Mysql => "LONGTEXT",
            _ if longest > 255 => "TEXT",
            _ => "VARCHAR(255)",
        };
        name.into()
    }
}

/// Tells dates and times such as `2024-02-29 10:00:00.5+02`.
fn time(text: &str) -> Guess {
    let bytes = text.as_bytes();
    let number = |range: std::ops::Range<usize>| -> Option<u32> {
        let part = bytes.get(range)?;
        let digits = part.iter().all(u8::is_ascii_digit);
        digits.then(|| std::str::from_utf8(part).ok()?.parse().ok())?
    };
    let date = || {
        let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let days = match month {
            2 if leap => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            1..=12 => 31,
            _ => return None,
        };
        let fits = year > 0 && (1..=days).contains(&day);
        (bytes[4] == b'-' && bytes[7] == b'-' && fits).then_some(())
    };
    if date().is_none() {
        return Guess::Text;
    }
    let Some(between) = bytes.get(10) else {
        return Guess::Date;
    };
    let clock = |from: usize, max: u32| number(from..from + 2).filter(|number| *number <= max);
    if !matches!(between, b' ' | b'T')
        || clock(11, 23).is_none()
        || bytes.get(13) != Some(&b':')
        || clock(14, 59).is_none()
    {
        return Guess::Text;
    }
    let mut at = 16;
    if bytes.get(at) == Some(&b':') {
        if clock(17, 59).is_none() {
            return Guess::Text;
        }
        at = 19;
        if bytes.get(at) == Some(&b'.') {
            let digits = bytes[20..].iter().take_while(|byte| byte.is_ascii_digit());
            at = 20 + digits.count();
        }
    }
    match &bytes[at..] {
        [] => Guess::Time,
        [b'Z'] => Guess::ZonedTime,
        [b'+' | b'-', zone @ ..]
            if (2..=5).contains(&zone.len())
                && zone
                    .iter()
                    .all(|byte| byte.is_ascii_digit() || *byte == b':') =>
        {
            Guess::ZonedTime
        }
        _ => Guess::Text,
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FileColumn {
    pub name: String,
    pub guess: Guess,
    /// How many characters its longest value has.
    pub longest: usize,
    /// Whether some rows have no value.
    pub gaps: bool,
}

/// What is known about a file after reading all of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Analysis {
    pub columns: Vec<FileColumn>,
    pub rows: u64,
    /// The first rows.
    pub preview: Vec<Vec<Value>>,
}

/// A row as the file has it.
enum Record {
    Cells(StringRecord),
    Object(Vec<(String, Value)>),
}

type Each<'a> = &'a mut dyn FnMut(Record) -> ControlFlow<Option<String>>;

/// Reads a JSON object without changing the order of its names.
struct ObjectSeed;

impl<'de> DeserializeSeed<'de> for ObjectSeed {
    type Value = Vec<(String, Value)>;

    fn deserialize<D: Deserializer<'de>>(self, source: D) -> Result<Self::Value, D::Error> {
        struct Object;
        impl<'de> Visitor<'de> for Object {
            type Value = Vec<(String, Value)>;

            fn expecting(&self, out: &mut fmt::Formatter) -> fmt::Result {
                out.write_str("an object for each row")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut fields = Vec::new();
                while let Some((name, value)) = map.next_entry::<String, serde_json::Value>()? {
                    fields.push((name, from_json(value)));
                }
                Ok(fields)
            }
        }
        source.deserialize_map(Object)
    }
}

/// Reads the rows of a JSON array one by one.
struct RowsSeed<'a>(Each<'a>, &'a mut Option<Option<String>>);

impl<'de> Visitor<'de> for RowsSeed<'_> {
    type Value = ();

    fn expecting(&self, out: &mut fmt::Formatter) -> fmt::Result {
        out.write_str("an array of rows")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut rows: A) -> Result<(), A::Error> {
        while let Some(row) = rows.next_element_seed(ObjectSeed)? {
            if let ControlFlow::Break(why) = (self.0)(Record::Object(row)) {
                *self.1 = Some(why);
                return Err(serde::de::Error::custom("stopped"));
            }
        }
        Ok(())
    }
}

fn from_json(value: serde_json::Value) -> Value {
    match value {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(value) => Value::Bool(value),
        serde_json::Value::Number(number) => match number.as_i64() {
            Some(number) => Value::Int(number),
            // With all its digits.
            None => Value::Decimal(number.to_string()),
        },
        serde_json::Value::String(text) => Value::Text(text),
        value => Value::Json(value),
    }
}

/// Calls `each` with every row, until it breaks. Its message is the error.
fn read(path: &Path, options: &ReadOptions, each: Each) -> Result<(), String> {
    let show = |error: std::io::Error| error.to_string();
    let file = File::open(path).map_err(show)?;
    let end = |why: Option<String>| why.map_or(Ok(()), Err);
    match options.format {
        FileFormat::Csv => {
            let mut reader = csv::ReaderBuilder::new()
                .delimiter(options.delimiter)
                .has_headers(false)
                .flexible(true)
                .from_reader(BufReader::new(file));
            for record in reader.records() {
                let record = record.map_err(|error| error.to_string())?;
                if let ControlFlow::Break(why) = each(Record::Cells(record)) {
                    return end(why);
                }
            }
            Ok(())
        }
        FileFormat::Json => {
            let mut file = BufReader::new(file);
            skip_mark(&mut file).map_err(show)?;
            let mut source = serde_json::Deserializer::from_reader(file);
            let mut stopped = None;
            let result = source.deserialize_seq(RowsSeed(each, &mut stopped));
            if let Some(why) = stopped {
                return end(why);
            }
            result
                .and_then(|()| source.end())
                .map_err(|error| error.to_string())
        }
        FileFormat::JsonLines => {
            let mut file = BufReader::new(file);
            skip_mark(&mut file).map_err(show)?;
            for (index, line) in file.lines().enumerate() {
                let line = line.map_err(show)?;
                if line.trim().is_empty() {
                    continue;
                }
                let mut source = serde_json::Deserializer::from_str(&line);
                let row = ObjectSeed.deserialize(&mut source);
                let row = row.and_then(|row| source.end().map(|()| row));
                let row = row.map_err(|error| format!("Line {}: {error}", index + 1))?;
                if let ControlFlow::Break(why) = each(Record::Object(row)) {
                    return end(why);
                }
            }
            Ok(())
        }
        FileFormat::Sql => Err("SQL files are opened in a query tab".into()),
    }
}

/// Some programs put a mark at the start of text files.
fn skip_mark(file: &mut impl BufRead) -> std::io::Result<()> {
    if file.fill_buf()?.starts_with(b"\xef\xbb\xbf") {
        file.consume(3);
    }
    Ok(())
}

/// Puts the values of a row in the order of the columns. Finds new columns
/// if `grow` is on.
struct Rows<'a> {
    options: &'a ReadOptions,
    names: Vec<String>,
    line: u64,
    grow: bool,
}

impl Rows<'_> {
    /// `None` for the header.
    fn row(&mut self, record: Record) -> Result<Option<Vec<Value>>, String> {
        self.line += 1;
        match record {
            Record::Cells(cells) => {
                let header = self.options.header && self.line == 1;
                if self.line == 1 && self.grow {
                    for (index, cell) in cells.iter().enumerate() {
                        let name = match header && !cell.trim().is_empty() {
                            true => cell.trim().to_string(),
                            false => format!("column_{}", index + 1),
                        };
                        let mut free = name.clone();
                        let mut number = 1;
                        while self.names.contains(&free) {
                            number += 1;
                            free = format!("{name}_{number}");
                        }
                        self.names.push(free);
                    }
                }
                if header {
                    return Ok(None);
                }
                if cells.len() > self.names.len() {
                    let line = cells.position().map_or(self.line, csv::Position::line);
                    let (have, want) = (cells.len(), self.names.len());
                    return Err(format!("Line {line} has {have} values instead of {want}"));
                }
                let mut row: Vec<_> = cells.iter().map(|cell| Value::Text(cell.into())).collect();
                row.resize(self.names.len(), Value::Null);
                Ok(Some(row))
            }
            Record::Object(fields) => {
                let mut row = vec![Value::Null; self.names.len()];
                for (name, value) in fields {
                    match self.names.iter().position(|known| *known == name) {
                        Some(index) => row[index] = value,
                        None if self.grow => {
                            self.names.push(name);
                            row.push(value);
                        }
                        // The file changed since it was looked at.
                        None => return Err(format!("Row {}: unknown name {name}", self.line)),
                    }
                }
                Ok(Some(row))
            }
        }
    }
}

/// Reads the whole file, to know its columns and what is in them.
pub(crate) fn analyze(path: &Path, options: &ReadOptions) -> Result<Analysis, String> {
    let mut analysis = Analysis::default();
    let mut rows = Rows {
        options,
        names: vec![],
        line: 0,
        grow: true,
    };
    read(path, options, &mut |record| {
        let row = match rows.row(record) {
            Ok(row) => row,
            Err(error) => return ControlFlow::Break(Some(error)),
        };
        for name in &rows.names[analysis.columns.len()..] {
            analysis.columns.push(FileColumn {
                name: name.clone(),
                // The rows before had no such column.
                gaps: analysis.rows > 0,
                ..FileColumn::default()
            });
        }
        let Some(row) = row else {
            return ControlFlow::Continue(());
        };
        for (column, value) in analysis.columns.iter_mut().zip(&row) {
            let guess = Guess::of(value);
            column.guess = column.guess.and(guess);
            column.gaps |= guess == Guess::Empty;
            if let Value::Text(text) = value {
                column.longest = column.longest.max(text.chars().count());
            }
        }
        analysis.rows += 1;
        if analysis.preview.len() < PREVIEW {
            analysis.preview.push(row);
        }
        ControlFlow::Continue(())
    })?;
    for row in &mut analysis.preview {
        row.resize(analysis.columns.len(), Value::Null);
    }
    match analysis.columns.is_empty() {
        true => Err("The file has no rows".into()),
        false => Ok(analysis),
    }
}

/// The separator that divides the first line into the most parts.
pub(crate) fn guess_delimiter(path: &Path) -> u8 {
    let mut line = Vec::new();
    if let Ok(file) = File::open(path) {
        let _ = std::io::Read::take(BufReader::new(file), 65_536).read_until(b'\n', &mut line);
    }
    let count = |letter: u8| line.iter().filter(|byte| **byte == letter).count();
    let best = (*b";\t|").into_iter().max_by_key(|letter| count(*letter));
    best.filter(|letter| count(*letter) > count(b','))
        .unwrap_or(b',')
}

/// The format a file has by its name.
pub(crate) fn guess_format(path: &Path) -> FileFormat {
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    match extension.to_lowercase().as_str() {
        "json" => FileFormat::Json,
        "jsonl" | "ndjson" => FileFormat::JsonLines,
        _ => FileFormat::Csv,
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Import {
    pub path: PathBuf,
    pub options: ReadOptions,
    pub table: TableRef,
    /// Makes the table first.
    pub create: Option<Vec<NewColumn>>,
    /// Deletes the rows that are there.
    pub replace: bool,
    /// Whether empty text becomes NULL.
    pub empty_is_null: bool,
    /// The names of all columns of the file.
    pub names: Vec<String>,
    /// The column of the table for each column of the file, or `None` to leave
    /// it out.
    pub targets: Vec<Option<String>>,
}

fn is_bool(data_type: &str) -> bool {
    let data_type = data_type.to_lowercase();
    data_type.starts_with("bool") || data_type.starts_with("tinyint(1)")
}

/// The value a column can take.
fn convert(value: Value, column: Option<&Column>, empty_is_null: bool) -> Value {
    let Value::Text(text) = &value else {
        return value;
    };
    if text.is_empty() && empty_is_null {
        return Value::Null;
    }
    // Only PostgreSQL reads these words itself.
    if column.is_some_and(|column| is_bool(&column.data_type)) {
        match text.trim().to_lowercase().as_str() {
            "true" | "t" | "yes" | "y" => return true.into(),
            "false" | "f" | "no" | "n" => return false.into(),
            _ => {}
        }
    }
    value
}

/// Runs an import to its end. All rows are added, or none. Returns their
/// number, or `None` if it was stopped.
pub(crate) async fn run(
    driver: Arc<dyn Driver>,
    import: Import,
    progress: Arc<Progress>,
) -> Result<Option<u64>, String> {
    let show = |error: selisik_db::Error| error.to_string();
    if let Some(columns) = &import.create {
        let created = driver.create_table(&import.table, columns).await;
        created.map_err(show)?;
    }
    let result = add_rows(driver.clone(), &import, progress).await;
    if import.create.is_some() && !matches!(result, Ok(Some(_))) {
        let element = selisik_db::Element::Table;
        if let Err(error) = driver.drop_element(&import.table, element).await {
            tracing::warn!("The table of a failed import could not be dropped: {error}");
        }
    }
    result
}

async fn add_rows(
    driver: Arc<dyn Driver>,
    import: &Import,
    progress: Arc<Progress>,
) -> Result<Option<u64>, String> {
    let show = |error: selisik_db::Error| error.to_string();
    let columns = driver
        .list_columns(Some(&import.table))
        .await
        .map_err(show)?;
    let (sender, receiver) = mpsc::channel(2);
    let writer = {
        let (driver, import) = (driver.clone(), import.clone());
        tokio::task::spawn_blocking(move || send(&*driver, &import, &columns, &progress, &sender))
    };
    let kept = driver.run_batches(receiver).await;
    // It ends too when nobody reads what it sends.
    let sent = writer.await.map_err(|error| error.to_string())?;
    match (sent, kept) {
        // What is wrong with the file comes before what follows from it.
        (Err(Some(error)), _) => Err(error),
        (_, Err(error)) => Err(error.to_string()),
        (Ok(count), Ok(true)) => Ok(Some(count)),
        (_, Ok(_)) => Ok(None),
    }
}

/// Sends the rows of the file as statements. Without an error message, it was
/// stopped.
fn send(
    driver: &dyn Driver,
    import: &Import,
    columns: &[Column],
    progress: &Progress,
    sender: &mpsc::Sender<Batch>,
) -> Result<u64, Option<String>> {
    let find = |name: &String| columns.iter().find(|column| column.name == *name);
    let targets: Vec<_> = import.targets.iter().map(Option::as_ref).collect();
    let mut rows = Rows {
        options: &import.options,
        names: import.names.clone(),
        line: 0,
        grow: false,
    };
    let mut batch: Vec<RowData> = Vec::new();
    let mut size = 0;
    let mut count = 0;
    let flush = |batch: &mut Vec<RowData>| -> Result<(), Option<String>> {
        let rows = Insert {
            table: import.table.clone(),
            rows: std::mem::take(batch),
        };
        let sql = driver.insert_sql(rows, columns);
        if let Some(sql) = sql.map_err(|error| Some(error.to_string()))? {
            sender.blocking_send(Batch::Run(sql)).map_err(|_| None)?;
        }
        Ok(())
    };
    if import.replace {
        let dialect = driver.sql().map_err(|error| Some(error.to_string()))?;
        let table = dialect.table(&driver.resolve(&import.table));
        let delete = Batch::Run(format!("DELETE FROM {table}"));
        sender.blocking_send(delete).map_err(|_| None)?;
    }
    let mut stopped = false;
    read(&import.path, &import.options, &mut |record| {
        if progress.cancel.is_cancelled() {
            stopped = true;
            return ControlFlow::Break(None);
        }
        let row = match rows.row(record) {
            Ok(Some(row)) => row,
            Ok(None) => return ControlFlow::Continue(()),
            Err(error) => return ControlFlow::Break(Some(error)),
        };
        let mut data = RowData::new();
        for (value, target) in row.into_iter().zip(&targets) {
            if let Some(name) = target {
                if let Value::Text(text) = &value {
                    size += text.len();
                }
                size += 10;
                let value = convert(value, find(name), import.empty_is_null);
                data.insert((*name).clone(), value);
            }
        }
        batch.push(data);
        count += 1;
        if batch.len() >= ROWS || size >= BYTES {
            size = 0;
            if let Err(why) = flush(&mut batch) {
                stopped = why.is_none();
                return ControlFlow::Break(why);
            }
            progress.done.store(count, Ordering::Relaxed);
        }
        ControlFlow::Continue(())
    })
    .map_err(Some)?;
    if stopped {
        return Err(None);
    }
    flush(&mut batch)?;
    sender.blocking_send(Batch::Commit).map_err(|_| None)?;
    progress.done.store(count, Ordering::Relaxed);
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use selisik_core::connection::{ConnectionKind, SavedConnection};
    use selisik_db::{Filter, Limits, TableQuery};

    fn options(format: FileFormat) -> ReadOptions {
        ReadOptions {
            format,
            delimiter: b',',
            header: true,
        }
    }

    #[test]
    fn guesses_types() {
        let guess = |text: &str| Guess::of(&Value::Text(text.into()));
        for (text, expected) in [
            ("", Guess::Empty),
            ("TRUE", Guess::Bool),
            ("-12", Guess::Int),
            ("0", Guess::Int),
            ("3000000000", Guess::BigInt),
            ("1.50", Guess::Float),
            ("0.5", Guess::Float),
            ("1e3", Guess::Float),
            ("007", Guess::Text),
            ("99999999999999999999", Guess::Text),
            ("nan", Guess::Text),
            ("+62 21", Guess::Text),
            ("2024-02-29", Guess::Date),
            ("2023-02-29", Guess::Text),
            ("2024-02-29 10:00", Guess::Time),
            ("2024-02-29T10:00:00.123", Guess::Time),
            ("2024-02-29T10:00:00Z", Guess::ZonedTime),
            ("2024-02-29 10:00:00+07:00", Guess::ZonedTime),
            ("2024-02-29 25:00", Guess::Text),
            ("2024-02-2ß", Guess::Text),
        ] {
            assert_eq!(guess(text), expected, "{text}");
        }
        assert_eq!(Guess::Int.and(Guess::Float), Guess::Float);
        assert_eq!(Guess::Int.and(Guess::Date), Guess::Text);
        assert_eq!(Guess::Empty.and(Guess::Date), Guess::Date);
        assert_eq!(Guess::Text.data_type(300, Dialect::Postgres), "TEXT");
    }

    #[test]
    fn reads_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        let analyze = |text: &str, options: &ReadOptions| {
            std::fs::write(&path, text).unwrap();
            super::analyze(&path, options)
        };
        let csv = options(FileFormat::Csv);
        let file = analyze("\u{feff}id,name,name\n1,\"a\nb\",\n\n2\n", &csv).unwrap();
        let names: Vec<_> = file.columns.iter().map(|column| &*column.name).collect();
        assert_eq!(names, ["id", "name", "name_2"]);
        assert_eq!((file.rows, file.preview.len()), (2, 2));
        assert_eq!(file.columns[0].guess, Guess::Int);
        assert!(!file.columns[0].gaps && file.columns[1].gaps);
        let error = analyze("a,b\n1,2\n1,2,3\n", &csv).unwrap_err();
        assert_eq!(error, "Line 3 has 3 values instead of 2");
        assert!(analyze("", &csv).is_err());
        let no_header = ReadOptions {
            header: false,
            ..csv.clone()
        };
        let file = analyze("1,2", &no_header).unwrap();
        assert_eq!((&*file.columns[1].name, file.rows), ("column_2", 1));

        let json = options(FileFormat::Json);
        let text = "[{\"b\": 1, \"a\": \"x\"}, {\"b\": 1.25, \"c\": {\"d\": []}}]";
        let file = analyze(text, &json).unwrap();
        let names: Vec<_> = file.columns.iter().map(|column| &*column.name).collect();
        assert_eq!(names, ["b", "a", "c"]);
        assert_eq!(file.columns[0].guess, Guess::Float);
        assert_eq!(file.columns[2].guess, Guess::Json);
        assert!(file.columns[2].gaps);
        assert_eq!(file.preview[0].len(), 3);
        assert!(analyze("{\"a\": 1}", &json).is_err());
        assert!(analyze("[{\"a\": 1}", &json).is_err());
        let lines = options(FileFormat::JsonLines);
        assert_eq!(analyze("{\"a\":1}\n\n{\"a\":2}", &lines).unwrap().rows, 2);
        let error = analyze("{\"a\":1}\n[2]", &lines).unwrap_err();
        assert!(error.starts_with("Line 2: "), "{error}");

        std::fs::write(&path, "a;b;c\n1,5;2;3").unwrap();
        assert_eq!(guess_delimiter(&path), b';');
    }

    #[test]
    fn adds_all_rows_or_none() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let database = dir.path().join("test.db");
            std::fs::File::create(&database).unwrap();
            let mut connection = SavedConnection::new(ConnectionKind::Sqlite);
            connection.database = Some(database.to_string_lossy().into_owned());
            let limits = Limits::default();
            let driver = selisik_db::connect(&connection, &limits).await.unwrap();
            let path = dir.path().join("in.csv");
            let rows = (1..=1200).map(|id| format!("{id},yes,\n"));
            std::fs::write(&path, format!("id,ok,x\n{}", rows.collect::<String>())).unwrap();
            let column = |name: &str, data_type: &str, primary_key| NewColumn {
                name: name.into(),
                data_type: data_type.into(),
                nullable: true,
                primary_key,
                ..NewColumn::default()
            };
            let mut import = Import {
                path: path.clone(),
                options: options(FileFormat::Csv),
                table: "rows".into(),
                create: Some(vec![
                    column("id", "INTEGER", true),
                    column("fine", "BOOLEAN", false),
                ]),
                replace: false,
                empty_is_null: true,
                names: vec!["id".into(), "ok".into(), "x".into()],
                targets: vec![Some("id".into()), Some("fine".into()), None],
            };
            let start = async |import: &Import| {
                let progress = Arc::new(Progress::default());
                run(driver.clone(), import.clone(), progress).await
            };
            let count = async || driver.count(&"rows".into(), &Filter::default()).await;
            assert_eq!(start(&import).await, Ok(Some(1200)));
            let query = TableQuery {
                table: "rows".into(),
                limit: Some(1),
                ..TableQuery::default()
            };
            let first = driver.select(&query).await.unwrap().rows;
            assert_eq!(crate::cell::text(&first[0][1]), "1");

            // The same keys again: nothing changes.
            import.create = None;
            assert!(start(&import).await.unwrap_err().contains("UNIQUE"));
            assert_eq!(count().await.unwrap(), 1200);
            import.replace = true;
            assert_eq!(start(&import).await, Ok(Some(1200)));
            assert_eq!(count().await.unwrap(), 1200);

            // A line at the end is wrong: the old rows are still there.
            let mut text = std::fs::read_to_string(&path).unwrap();
            text.push_str("1,2,3,4\n");
            std::fs::write(&path, &text).unwrap();
            assert!(start(&import).await.unwrap_err().starts_with("Line 1202"));
            assert_eq!(count().await.unwrap(), 1200);
            // Nor does a new table stay.
            import.create = Some(vec![column("id", "INTEGER", true)]);
            import.table = "other".into();
            import.targets = vec![Some("id".into()), None, None];
            assert!(start(&import).await.is_err());
            let tables = driver.list_tables(&Default::default()).await.unwrap();
            assert_eq!(tables.len(), 1);
        });
    }
}
