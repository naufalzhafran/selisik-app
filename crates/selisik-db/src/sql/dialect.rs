use crate::{TableRef, Value};

/// How a database writes names and values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dialect {
    Postgres,
    /// MariaDB too.
    Mysql,
    Sqlite,
}

impl Dialect {
    /// A name in quotes.
    pub fn quote(self, name: &str) -> String {
        match self {
            Self::Mysql => format!("`{}`", name.replace('`', "``")),
            Self::Postgres | Self::Sqlite => format!("\"{}\"", name.replace('"', "\"\"")),
        }
    }

    pub fn table(self, table: &TableRef) -> String {
        match &table.schema {
            Some(schema) => format!("{}.{}", self.quote(schema), self.quote(&table.name)),
            None => self.quote(&table.name),
        }
    }

    /// Text in quotes.
    pub fn text(self, text: &str) -> String {
        let doubled = || text.replace('\'', "''");
        match self {
            Self::Sqlite => format!("'{}'", doubled()),
            Self::Postgres if text.contains('\\') => {
                format!("E'{}'", doubled().replace('\\', "\\\\"))
            }
            Self::Postgres => format!("'{}'", doubled()),
            Self::Mysql => {
                let mut escaped = String::with_capacity(text.len() + 2);
                escaped.push('\'');
                for char in text.chars() {
                    match char {
                        '\0' => escaped.push_str("\\0"),
                        '\n' => escaped.push_str("\\n"),
                        '\r' => escaped.push_str("\\r"),
                        '\x1a' => escaped.push_str("\\Z"),
                        '\'' | '\\' => escaped.extend(['\\', char]),
                        _ => escaped.push(char),
                    }
                }
                escaped.push('\'');
                escaped
            }
        }
    }

    pub fn value(self, value: &Value) -> String {
        match value {
            Value::Null => "NULL".into(),
            // SQLite has no type for these.
            Value::Bool(value) if self == Self::Sqlite => i32::from(*value).to_string(),
            Value::Bool(value) => value.to_string(),
            Value::Int(value) => value.to_string(),
            Value::UInt(value) => value.to_string(),
            Value::Float(value) if value.is_finite() => format!("{value:?}"),
            Value::Float(value) if self == Self::Sqlite && value.is_infinite() => {
                if *value > 0. { "9e999" } else { "-9e999" }.into()
            }
            Value::Float(value) => self.text(match value {
                value if value.is_nan() => "NaN",
                value if *value > 0. => "Infinity",
                _ => "-Infinity",
            }),
            Value::Decimal(value) | Value::Text(value) => self.text(value),
            Value::Bytes(value) if self == Self::Postgres => {
                format!("'\\x{}'", Value::hex(value))
            }
            Value::Bytes(value) => format!("X'{}'", Value::hex(value)),
            Value::Json(value) => self.text(&value.to_string()),
            Value::Array(values) if self == Self::Postgres => self.text(&array(values)),
            Value::Array(values) => self.text(&json(values).to_string()),
        }
    }
}

/// PostgreSQL's text form of an array, such as `{1,"a b",NULL}`.
fn array(values: &[Value]) -> String {
    let item = |value: &Value| match value {
        Value::Null => "NULL".into(),
        Value::Array(values) => array(values),
        Value::Bytes(value) => format!("\"\\\\x{}\"", Value::hex(value)),
        value => {
            let text = value.to_string();
            format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
        }
    };
    format!(
        "{{{}}}",
        values.iter().map(item).collect::<Vec<_>>().join(",")
    )
}

fn json(values: &[Value]) -> serde_json::Value {
    let item = |value: &Value| match value {
        Value::Null => serde_json::Value::Null,
        Value::Bool(value) => (*value).into(),
        Value::Int(value) => (*value).into(),
        Value::UInt(value) => (*value).into(),
        Value::Float(value) => (*value).into(),
        Value::Json(value) => value.clone(),
        Value::Array(values) => json(values),
        value => value.to_string().into(),
    };
    values.iter().map(item).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use Dialect::{Mysql, Postgres, Sqlite};

    #[test]
    fn quotes_names() {
        assert_eq!(Postgres.quote("a\"b"), "\"a\"\"b\"");
        assert_eq!(Mysql.quote("a`b"), "`a``b`");
        assert_eq!(
            Postgres.table(&TableRef::new(Some("s"), "t.u")),
            "\"s\".\"t.u\""
        );
        assert_eq!(Sqlite.table(&"t".into()), "\"t\"");
    }

    #[test]
    fn writes_values() {
        for dialect in [Postgres, Sqlite] {
            assert_eq!(dialect.text("foo'bar"), "'foo''bar'");
            assert_eq!(
                dialect.text("'; DROP TABLE users; --"),
                "'''; DROP TABLE users; --'"
            );
        }
        assert_eq!(Mysql.text("foo'b\\ar"), "'foo\\'b\\\\ar'");
        assert_eq!(Postgres.text("a\\'b"), "E'a\\\\''b'");
        let bytes = Value::Bytes(vec![0xde, 0xad]);
        assert_eq!(Mysql.value(&bytes), "X'dead'");
        assert_eq!(Postgres.value(&bytes), "'\\xdead'");
        assert_eq!(Sqlite.value(&true.into()), "1");
        assert_eq!(Postgres.value(&true.into()), "true");
        assert_eq!(Sqlite.value(&1.0.into()), "1.0");
        let list = Value::Array(vec!["a \"b\"".into(), Value::Null, 1.into()]);
        assert_eq!(Postgres.value(&list), "E'{\"a \\\\\"b\\\\\"\",NULL,\"1\"}'");
        assert_eq!(Mysql.value(&list), "'[\"a \\\\\"b\\\\\"\",null,1]'");
    }
}
