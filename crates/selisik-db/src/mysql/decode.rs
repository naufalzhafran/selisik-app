//! Reads values, which all come as text.

use crate::{Field, Row, Value};
use mysql_async::Column;
use mysql_async::consts::{ColumnFlags, ColumnType};

/// The character set of a column that has bytes instead of text.
const BINARY: u16 = 63;

fn type_name(column: &Column) -> &'static str {
    use ColumnType::*;
    let binary = column.character_set() == BINARY;
    match column.column_type() {
        MYSQL_TYPE_TINY => "tinyint",
        MYSQL_TYPE_SHORT => "smallint",
        MYSQL_TYPE_INT24 => "mediumint",
        MYSQL_TYPE_LONG => "int",
        MYSQL_TYPE_LONGLONG => "bigint",
        MYSQL_TYPE_YEAR => "year",
        MYSQL_TYPE_FLOAT => "float",
        MYSQL_TYPE_DOUBLE => "double",
        MYSQL_TYPE_DECIMAL | MYSQL_TYPE_NEWDECIMAL => "decimal",
        MYSQL_TYPE_BIT => "bit",
        MYSQL_TYPE_JSON => "json",
        MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE => "date",
        MYSQL_TYPE_TIME | MYSQL_TYPE_TIME2 => "time",
        MYSQL_TYPE_DATETIME | MYSQL_TYPE_DATETIME2 => "datetime",
        MYSQL_TYPE_TIMESTAMP | MYSQL_TYPE_TIMESTAMP2 => "timestamp",
        MYSQL_TYPE_GEOMETRY => "geometry",
        MYSQL_TYPE_VECTOR => "vector",
        MYSQL_TYPE_NULL => "null",
        _ if column.flags().contains(ColumnFlags::ENUM_FLAG) => "enum",
        _ if column.flags().contains(ColumnFlags::SET_FLAG) => "set",
        MYSQL_TYPE_STRING if binary => "binary",
        MYSQL_TYPE_STRING => "char",
        MYSQL_TYPE_VARCHAR | MYSQL_TYPE_VAR_STRING if binary => "varbinary",
        MYSQL_TYPE_VARCHAR | MYSQL_TYPE_VAR_STRING => "varchar",
        _ if binary => "blob",
        _ => "text",
    }
}

pub(super) fn field(column: &Column) -> Field {
    let data_type = type_name(column);
    Field {
        name: column.name_str().into_owned(),
        data_type: Some(data_type.into()),
        binary: ["binary", "varbinary", "blob", "geometry", "vector"].contains(&data_type),
    }
}

pub(super) fn row(row: mysql_async::Row) -> Row {
    let columns = row.columns();
    let values = row.unwrap().into_iter().zip(columns.iter());
    let value = |(value, column): (mysql_async::Value, &Column)| match value {
        mysql_async::Value::Bytes(bytes) => decode(column, bytes),
        _ => Value::Null,
    };
    values.map(value).collect()
}

fn decode(column: &Column, bytes: Vec<u8>) -> Value {
    if column.column_type() == ColumnType::MYSQL_TYPE_BIT {
        return bits(&bytes, column.column_length() as usize);
    }
    let data_type = type_name(column);
    if ["binary", "varbinary", "blob", "geometry", "vector"].contains(&data_type) {
        return Value::Bytes(bytes);
    }
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
    };
    let parsed = match data_type {
        "tinyint" | "smallint" | "mediumint" | "int" | "bigint" | "year" => {
            let unsigned = || text.parse().ok().map(Value::UInt);
            text.parse().ok().map(Value::Int).or_else(unsigned)
        }
        "float" | "double" => text.parse().ok().map(Value::Float),
        "decimal" => Some(Value::Decimal(text.clone())),
        "json" => serde_json::from_str(&text).ok().map(Value::Json),
        _ => None,
    };
    parsed.unwrap_or(Value::Text(text))
}

/// One bit is a number, and more are written as in SQL.
fn bits(bytes: &[u8], length: usize) -> Value {
    if length == 1 {
        return Value::Int(bytes.iter().any(|byte| *byte != 0).into());
    }
    let all = bytes
        .iter()
        .map(|byte| format!("{byte:08b}"))
        .collect::<String>();
    let digits = &all[all.len().saturating_sub(length)..];
    Value::Text(format!("b'{digits}'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_bits() {
        assert_eq!(bits(&[1], 1), Value::Int(1));
        assert_eq!(bits(&[0], 1), Value::Int(0));
        assert_eq!(bits(&[0b10, 0b101], 10), "b'1000000101'".into());
        assert_eq!(bits(&[5], 8), "b'00000101'".into());
    }
}
