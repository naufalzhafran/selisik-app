//! Database values as the text of a cell, and back.

use selisik_db::{Column, Value};
use serde_json::Value as Json;

/// Longer values are cut in the grid.
const MAX_CHARS: usize = 256;

/// The value as JSON. Bytes are written in hexadecimal.
pub(crate) fn json(value: &Value) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Bool(value) => (*value).into(),
        Value::Int(value) => (*value).into(),
        Value::UInt(value) => (*value).into(),
        Value::Float(number) => {
            serde_json::Number::from_f64(*number).map_or(value.to_string().into(), Json::Number)
        }
        // Keeps all digits.
        Value::Decimal(text) => serde_json::from_str::<serde_json::Number>(text)
            .map_or(text.as_str().into(), Json::Number),
        Value::Text(text) => text.as_str().into(),
        Value::Bytes(bytes) => Value::hex(bytes).into(),
        Value::Json(value) => value.clone(),
        Value::Array(values) => values.iter().map(json).collect(),
    }
}

/// The whole value as text, to copy or edit. Empty for NULL.
pub(crate) fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Array(_) => json(value).to_string(),
        _ => value.to_string(),
    }
}

/// What a cell shows, on one line. NULL and empty text are written out.
pub(crate) fn preview(value: &Value) -> String {
    let whole = match value {
        Value::Null => return "(NULL)".into(),
        Value::Text(text) if text.len() <= MAX_CHARS => text.clone(),
        // Without going through all of it.
        Value::Text(text) => text.chars().take(MAX_CHARS + 1).collect(),
        Value::Bytes(bytes) => Value::hex(&bytes[..bytes.len().min(MAX_CHARS)]),
        _ => text(value),
    };
    if whole.is_empty() {
        return "(EMPTY)".into();
    }
    let mut shown = whole.replace("\r\n", "\n").replace('\n', " ↩ ");
    if let Some((end, _)) = shown.char_indices().nth(MAX_CHARS) {
        shown.truncate(end);
        shown.push_str("...");
    }
    shown
}

/// What the tooltip of a cell says. Whole numbers can be a time.
pub(crate) fn tooltip(value: &Value, is_key: bool) -> String {
    let shown = preview(value);
    match value {
        Value::Bytes(_) if shown.len() > 15 => format!("{}... (as hex string)", &shown[..12]),
        Value::Bytes(_) => format!("{shown} (as hex string)"),
        Value::Int(number) if !is_key => match iso_time(*number) {
            Some(time) => format!("{shown} ({time} in unixtime)"),
            None => shown,
        },
        _ => shown,
    }
}

/// Milliseconds since 1970 as a date and time.
fn iso_time(milliseconds: i64) -> Option<String> {
    let seconds = milliseconds.div_euclid(1000);
    let (day, second) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Counts in years that start in March, so that a leap day is the last one.
    let shifted = day + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let date = day_of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (0..=9999).contains(&year).then(|| {
        format!(
            "{year:04}-{month:02}-{date:02}T{:02}:{:02}:{:02}.{:03}Z",
            second / 3600,
            second / 60 % 60,
            second % 60,
            milliseconds.rem_euclid(1000)
        )
    })
}

fn starts_with_any(data_type: &str, starts: &[&str]) -> bool {
    let data_type = data_type.trim().to_lowercase();
    starts.iter().any(|start| data_type.starts_with(start))
}

pub(crate) fn is_date(data_type: &str) -> bool {
    let starts = ["date", "time", "smalldatetime", "year", "interval"];
    starts_with_any(data_type, &starts) && !data_type.eq_ignore_ascii_case("daterange")
}

pub(crate) fn is_integer(data_type: &str) -> bool {
    let starts = [
        "int",
        "smallint",
        "bigint",
        "tinyint",
        "mediumint",
        "serial",
        "bigserial",
        "smallserial",
    ];
    let not = ["interval", "int4range", "int8range"];
    starts_with_any(data_type, &starts) && !starts_with_any(data_type, &not)
}

pub(crate) fn is_numeric(data_type: &str) -> bool {
    let starts = [
        "decimal", "numeric", "float", "double", "real", "number", "money",
    ];
    is_integer(data_type) || starts_with_any(data_type, &starts)
}

pub(crate) fn is_bool(data_type: &str) -> bool {
    matches!(data_type.to_lowercase().as_str(), "bool" | "boolean")
}

/// Types whose values often have several lines.
pub(crate) fn is_long_text(data_type: &str) -> bool {
    let name = data_type.to_lowercase();
    matches!(name.as_str(), "json" | "jsonb" | "tsvector" | "clob") || name.ends_with("text")
}

/// Types that need a wide column.
pub(crate) fn is_large(data_type: &str) -> bool {
    let name = data_type.to_lowercase();
    matches!(
        name.as_str(),
        "json" | "jsonb" | "blob" | "text" | "_text" | "tsvector" | "clob"
    )
}

fn decimal(text: &str) -> Option<Value> {
    let plain = text
        .bytes()
        .all(|byte| byte.is_ascii_digit() || b"+-.eE".contains(&byte));
    (plain && text.parse::<f64>().is_ok()).then(|| Value::Decimal(text.into()))
}

/// The value a user typed for a column. What does not fit the type is passed on
/// as text, and the database decides.
pub(crate) fn parse(typed: &str, column: &Column, before: &Value) -> Result<Value, String> {
    if !before.is_null() && typed == text(before) {
        return Ok(before.clone());
    }
    let trimmed = typed.trim();
    if column.binary || matches!(before, Value::Bytes(_)) {
        let bytes = Value::from_hex(trimmed).map(Value::Bytes);
        return bytes.ok_or_else(|| "Binary values are written in hexadecimal".into());
    }
    let is_json = matches!(column.data_type.to_lowercase().as_str(), "json" | "jsonb");
    if is_json && !matches!(before, Value::Text(_)) && !trimmed.is_empty() {
        // The database says what is wrong with it.
        let value = serde_json::from_str(trimmed).map(Value::Json);
        return Ok(value.unwrap_or_else(|_| typed.into()));
    }
    let integer = || {
        let int = trimmed.parse().map(Value::Int).ok();
        int.or_else(|| trimmed.parse().map(Value::UInt).ok())
    };
    let number = is_numeric(&column.data_type)
        || matches!(before, Value::Int(_) | Value::UInt(_) | Value::Float(_));
    let value = if column.is_array {
        None
    } else if number {
        integer().or_else(|| decimal(trimmed))
    } else if is_bool(&column.data_type) {
        match trimmed.to_lowercase().as_str() {
            "true" => Some(Value::Bool(true)),
            "false" => Some(Value::Bool(false)),
            _ => integer(),
        }
    } else {
        None
    };
    // Only text can be empty.
    let text = ["char", "text", "clob", "enum", "set", "string"];
    let text = column.data_type.is_empty()
        || text
            .iter()
            .any(|name| column.data_type.to_lowercase().contains(name));
    if trimmed.is_empty() && column.nullable && !text {
        return Ok(Value::Null);
    }
    Ok(value.unwrap_or_else(|| typed.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(data_type: &str) -> Column {
        Column {
            data_type: data_type.into(),
            ..Column::default()
        }
    }

    #[test]
    fn shows_values() {
        assert_eq!(preview(&Value::Null), "(NULL)");
        assert_eq!(preview(&"".into()), "(EMPTY)");
        assert_eq!(preview(&"a\nb".into()), "a ↩ b");
        assert_eq!(preview(&Value::Bytes(vec![1, 255])), "01ff");
        let long = "é".repeat(300);
        let shown = preview(&long.into());
        assert_eq!(shown.chars().count(), 259);
        assert!(shown.ends_with("é..."));
        assert_eq!(preview(&Value::Bytes(vec![0; 900])).len(), 259);
        let array = Value::Array(vec!["a".into(), Value::Null, 1.into()]);
        assert_eq!(text(&array), r#"["a",null,1]"#);
        assert_eq!(json(&Value::Decimal("1.10".into())).to_string(), "1.10");
    }

    #[test]
    fn reads_what_was_typed() {
        let parse = |text: &str, data_type: &str| parse(text, &column(data_type), &Value::Null);
        assert_eq!(parse("5", "int"), Ok(5.into()));
        assert_eq!(parse(" 5 ", "integer"), Ok(5.into()));
        assert_eq!(parse("5", "varchar(20)"), Ok("5".into()));
        assert_eq!(
            parse("1.10", "numeric(4,2)"),
            Ok(Value::Decimal("1.10".into()))
        );
        assert_eq!(parse("abc", "int"), Ok("abc".into()));
        // Not a number, although Rust reads it as one.
        assert_eq!(parse("inf", "real"), Ok("inf".into()));
        assert_eq!(parse("1 day", "interval"), Ok("1 day".into()));
        let binary = Column {
            binary: true,
            ..column("bytea")
        };
        let read = |text| super::parse(text, &binary, &Value::Null);
        assert_eq!(read("01ff"), Ok(Value::Bytes(vec![1, 255])));
        assert!(read("hello").is_err());
        let before = Value::Json(serde_json::json!({"a": 1}));
        let same = super::parse(r#"{"a":1}"#, &column("json"), &before);
        assert_eq!(same, Ok(before));
    }

    #[test]
    fn explains_values() {
        assert_eq!(iso_time(0).unwrap(), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            iso_time(1_709_210_096_789).unwrap(),
            "2024-02-29T12:34:56.789Z"
        );
        assert_eq!(iso_time(-1).unwrap(), "1969-12-31T23:59:59.999Z");
        assert_eq!(iso_time(i64::MAX), None);
        assert_eq!(tooltip(&5.into(), true), "5");
        let bytes = Value::Bytes(vec![171; 20]);
        assert_eq!(tooltip(&bytes, false), "abababababab... (as hex string)");
    }

    #[test]
    fn knows_types() {
        assert!(is_numeric("bigint unsigned") && is_numeric("double precision"));
        assert!(!is_numeric("interval") && !is_numeric("int4range"));
        assert!(is_date("timestamp with time zone") && !is_date("daterange"));
        assert!(is_long_text("longtext") && is_long_text("jsonb") && !is_long_text("varchar"));
    }
}
