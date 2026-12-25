//! Selected cells as text for the clipboard, and text from it as cells.

use crate::cell::{json, text};
use selisik_db::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    /// Columns are divided by tabs, without quotes.
    Plain,
    /// Tabs with quotes, as Excel reads them.
    Tsv,
    Csv,
    /// A file for Excel. See [`excel`].
    Excel,
    Json,
    Markdown,
    /// The values of one column, for `IN`.
    List,
}

/// The selected cells, with the names of their columns.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Cells {
    pub names: Vec<String>,
    /// Whether the first column has numbers.
    pub numeric: bool,
    pub rows: Vec<Vec<Value>>,
}

fn quoted(value: &str) -> String {
    // Excel would run it as a formula.
    let formula = value.starts_with(['=', '+', '-', '@', '\t', '\r']);
    let formula = formula && value.parse::<f64>().is_err();
    let value = if formula {
        format!("'{value}")
    } else {
        value.into()
    };
    match value.contains(['\t', '\n', '\r', '"']) {
        true => format!("\"{}\"", value.replace('"', "\"\"")),
        false => value,
    }
}

/// A value for a CSV file, in quotes if it needs them.
pub(crate) fn csv(value: &str) -> String {
    match value.contains([',', '\n', '\r', '"']) {
        true => format!("\"{}\"", value.replace('"', "\"\"")),
        false => value.into(),
    }
}

fn markdown(value: &str) -> String {
    value
        .replace('|', "\\|")
        .replace("\r\n", "<br>")
        .replace('\n', "<br>")
}

pub(crate) fn copy(cells: &Cells, format: Format) -> String {
    let lines = |lines: Vec<Vec<String>>, between: &str| {
        let lines = lines.into_iter().map(|line| line.join(between));
        lines.collect::<Vec<_>>().join("\n")
    };
    let values = |change: fn(&str) -> String| -> Vec<Vec<String>> {
        let row = |row: &Vec<Value>| row.iter().map(|value| change(&text(value))).collect();
        cells.rows.iter().map(row).collect()
    };
    let names = |change: fn(&str) -> String| cells.names.iter().map(|name| change(name)).collect();
    match format {
        Format::Plain => lines(values(str::to_string), "\t"),
        Format::Tsv => {
            let mut table = vec![names(quoted)];
            table.extend(values(quoted));
            lines(table, "\t")
        }
        Format::Csv | Format::Excel => {
            let mut table = vec![names(csv)];
            table.extend(values(csv));
            lines(table, ",")
        }
        Format::Json => {
            let object = |row: &Vec<Value>| -> serde_json::Value {
                let fields = cells.names.iter().cloned().zip(row.iter().map(json));
                serde_json::Value::Object(fields.collect())
            };
            let rows: serde_json::Value = cells.rows.iter().map(object).collect();
            serde_json::to_string_pretty(&rows).unwrap_or_default()
        }
        Format::Markdown => {
            let mut table = vec![names(markdown), vec!["---".into(); cells.names.len()]];
            table.extend(values(markdown));
            let lines = table.iter().map(|line| format!("| {} |", line.join(" | ")));
            lines.collect::<Vec<_>>().join("\n")
        }
        Format::List => {
            let values = cells.rows.iter().filter_map(|row| row.first());
            let values = values.map(|value| match (value, cells.numeric) {
                (Value::Null, _) => "NULL".into(),
                (value, true) => text(value),
                (value, false) => format!("'{}'", text(value).replace('\'', "''")),
            });
            format!("(\n{}\n)", values.collect::<Vec<_>>().join(",\n"))
        }
    }
}

/// The cells as a workbook with one sheet. Numbers stay numbers, unless Excel
/// would lose some of their digits.
pub(crate) fn excel(cells: &Cells) -> Result<Vec<u8>, rust_xlsxwriter::XlsxError> {
    const EXACT: u64 = 1 << 53;
    let mut book = rust_xlsxwriter::Workbook::new();
    let sheet = book.add_worksheet();
    for (column, name) in (0..).zip(&cells.names) {
        sheet.write_string(0, column, name)?;
    }
    for (row, values) in (1..).zip(&cells.rows) {
        for (column, value) in (0..).zip(values) {
            let number = match value {
                Value::Null => continue,
                Value::Bool(on) => {
                    sheet.write_boolean(row, column, *on)?;
                    continue;
                }
                Value::Int(number) if number.unsigned_abs() <= EXACT => Some(*number as f64),
                Value::UInt(number) if *number <= EXACT => Some(*number as f64),
                Value::Float(number) if number.is_finite() => Some(*number),
                Value::Decimal(text) if text.len() <= 15 => text.parse().ok(),
                _ => None,
            };
            match number {
                Some(number) => sheet.write_number(row, column, number)?,
                None => sheet.write_string(row, column, text(value))?,
            };
        }
    }
    book.save_to_buffer()
}

/// Reads text with tabs, where a cell with tabs or lines is in quotes.
pub(crate) fn read(text: &str) -> Vec<Vec<String>> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let text = text.strip_suffix('\r').unwrap_or(text);
    let mut rows = vec![vec![String::new()]];
    let mut letters = text.chars().peekable();
    let mut in_quotes = false;
    let mut start = true;
    while let Some(letter) = letters.next() {
        let row = rows.last_mut().expect("never empty");
        let cell = row.last_mut().expect("never empty");
        match letter {
            '"' if in_quotes && letters.peek() == Some(&'"') => {
                letters.next();
                cell.push('"');
            }
            '"' if in_quotes => in_quotes = false,
            // Text such as `"a" and "b"` is not a quoted cell.
            '"' if start && is_quoted(letters.clone()) => in_quotes = true,
            _ if in_quotes => cell.push(letter),
            '\t' => row.push(String::new()),
            '\r' if letters.peek() == Some(&'\n') => {}
            '\n' => rows.push(vec![String::new()]),
            _ => cell.push(letter),
        }
        start = !in_quotes && matches!(letter, '\t' | '\n');
    }
    rows
}

/// Whether a quote ends at the end of the cell.
fn is_quoted(rest: impl Iterator<Item = char>) -> bool {
    let mut rest = rest.peekable();
    while let Some(letter) = rest.next() {
        if letter == '"' {
            match rest.next() {
                Some('"') => {}
                after => return matches!(after, None | Some('\t' | '\n' | '\r')),
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells() -> Cells {
        Cells {
            names: vec!["id".into(), "note".into()],
            numeric: true,
            rows: vec![
                vec![1.into(), "a \"b\"\nc".into()],
                vec![(-2).into(), Value::Null],
                vec![3.into(), "=x|y".into()],
            ],
        }
    }

    #[test]
    fn makes_a_workbook() {
        let mut cells = cells();
        cells.rows[0][0] = Value::Int(i64::MAX);
        cells.rows[1][0] = Value::Decimal("0.10".into());
        let file = excel(&cells).unwrap();
        // A workbook is a zip file.
        assert!(file.starts_with(b"PK"));
    }

    #[test]
    fn copies() {
        let copy = |format| super::copy(&cells(), format);
        assert_eq!(copy(Format::Plain), "1\ta \"b\"\nc\n-2\t\n3\t=x|y");
        assert_eq!(
            copy(Format::Tsv),
            "id\tnote\n1\t\"a \"\"b\"\"\nc\"\n-2\t\n3\t'=x|y"
        );
        assert_eq!(
            copy(Format::Markdown),
            "| id | note |\n| --- | --- |\n| 1 | a \"b\"<br>c |\n| -2 |  |\n| 3 | =x\\|y |"
        );
        assert_eq!(copy(Format::List), "(\n1,\n-2,\n3\n)");
        let json: serde_json::Value = serde_json::from_str(&copy(Format::Json)).unwrap();
        assert_eq!(json[1], serde_json::json!({"id": -2, "note": null}));
        let names = Cells {
            names: vec!["name".into()],
            numeric: false,
            rows: vec![vec!["O'Hara".into()], vec![Value::Null]],
        };
        assert_eq!(super::copy(&names, Format::List), "(\n'O''Hara',\nNULL\n)");
    }

    #[test]
    fn reads_tables() {
        assert_eq!(read("a\tb\r\nc\t\r\n"), [["a", "b"], ["c", ""]]);
        assert_eq!(read("\"a\tb\"\t\"c \"\"d\"\"\n\""), [["a\tb", "c \"d\"\n"]]);
        assert_eq!(read("\"a\" and \"b\"\tc"), [["\"a\" and \"b\"", "c"]]);
        assert_eq!(read("\"open"), [["\"open"]]);
        assert_eq!(read(""), [[""]]);
    }
}
