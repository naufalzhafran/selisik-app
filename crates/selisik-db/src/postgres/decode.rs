//! Turns PostgreSQL's text form of a value into a value of its type.

use crate::Value;
use tokio_postgres::types::{Kind, Type};

pub fn decode(data_type: &Type, text: String) -> Value {
    let base = match data_type.kind() {
        Kind::Domain(base) => return decode(base, text),
        Kind::Array(item) => {
            let delimiter = if *item == Type::BOX { ';' } else { ',' };
            // Some old array types, such as `int2vector`, have no braces.
            return match array(item, &text, delimiter) {
                Some(items) => items,
                None => Value::Text(text),
            };
        }
        _ => data_type,
    };
    let typed = match *base {
        Type::BOOL => Some(Value::Bool(text == "t")),
        Type::INT2 | Type::INT4 | Type::INT8 | Type::OID => text.parse().ok().map(Value::Int),
        Type::FLOAT4 | Type::FLOAT8 => text.parse().ok().map(Value::Float),
        Type::NUMERIC => return Value::Decimal(text),
        Type::JSON | Type::JSONB => serde_json::from_str(&text).ok().map(Value::Json),
        Type::BYTEA => bytes(&text).map(Value::Bytes),
        _ => None,
    };
    typed.unwrap_or(Value::Text(text))
}

fn bytes(text: &str) -> Option<Vec<u8>> {
    if let Some(hex) = text.strip_prefix("\\x") {
        return Value::from_hex(hex);
    }
    // The form of `bytea_output = 'escape'`: `\\` and `\ooo`.
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        rest = tail;
        if *first != b'\\' {
            bytes.push(*first);
        } else if let [b'\\', tail @ ..] = rest {
            bytes.push(b'\\');
            rest = tail;
        } else {
            let octal = std::str::from_utf8(rest.get(..3)?).ok()?;
            bytes.push(u8::from_str_radix(octal, 8).ok()?);
            rest = &rest[3..];
        }
    }
    Some(bytes)
}

/// Reads `{1,"a b",NULL,{2}}`. Bounds in front, as in `[0:1]={1,2}`, are ignored.
fn array(item: &Type, text: &str, delimiter: char) -> Option<Value> {
    let start = if text.starts_with('[') {
        text.find('=')? + 1
    } else {
        0
    };
    let mut chars = text[start..].chars().peekable();
    // The lists that are open, the innermost last.
    let mut open: Vec<Vec<Value>> = Vec::new();
    while let Some(char) = chars.next() {
        match char {
            '{' => open.push(Vec::new()),
            '}' => {
                let done = Value::Array(open.pop()?);
                match open.last_mut() {
                    Some(outer) => outer.push(done),
                    None => return chars.next().is_none().then_some(done),
                }
            }
            char if char == delimiter => {}
            '"' => {
                let mut value = String::new();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => value.push(chars.next()?),
                        char => value.push(char),
                    }
                }
                open.last_mut()?.push(decode(item, value));
            }
            char => {
                let mut value = String::from(char);
                while let Some(char) = chars.next_if(|next| *next != delimiter && *next != '}') {
                    value.push(char);
                }
                open.last_mut()?.push(match value.as_str() {
                    "NULL" => Value::Null,
                    _ => decode(item, value),
                });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(data_type: &Type, text: &str) -> Value {
        decode(data_type, text.into())
    }

    #[test]
    fn decodes_values() {
        assert_eq!(text(&Type::BOOL, "f"), Value::Bool(false));
        assert_eq!(
            text(&Type::INT8, "-9007199254740993"),
            Value::Int(-9_007_199_254_740_993)
        );
        assert_eq!(
            text(&Type::NUMERIC, "1.500"),
            Value::Decimal("1.500".into())
        );
        assert_eq!(
            text(&Type::FLOAT8, "-Infinity"),
            Value::Float(f64::NEG_INFINITY)
        );
        assert_eq!(
            text(&Type::JSONB, "[1]"),
            Value::Json(serde_json::json!([1]))
        );
        assert_eq!(text(&Type::DATE, "2020-01-02"), "2020-01-02".into());
        assert_eq!(text(&Type::BYTEA, "\\xff00"), Value::Bytes(vec![255, 0]));
        assert_eq!(
            text(&Type::BYTEA, "a\\\\\\377"),
            Value::Bytes(vec![b'a', b'\\', 255])
        );
    }

    #[test]
    fn decodes_arrays() {
        let list = |items: Vec<Value>| Value::Array(items);
        assert_eq!(text(&Type::INT4_ARRAY, "{}"), list(vec![]));
        let nested = list(vec![
            list(vec![1.into(), Value::Null]),
            list(vec![3.into(), 4.into()]),
        ]);
        assert_eq!(text(&Type::INT4_ARRAY, "{{1,NULL},{3,4}}"), nested);
        assert_eq!(
            text(&Type::INT4_ARRAY, "[0:1]={5,6}"),
            list(vec![5.into(), 6.into()])
        );
        assert_eq!(
            text(&Type::TEXT_ARRAY, r#"{a b,"NULL","x,\"y\\",""}"#),
            list(vec![
                "a b".into(),
                "NULL".into(),
                "x,\"y\\".into(),
                "".into()
            ])
        );
        let boxes = list(vec!["(1,1),(0,0)".into(), "(2,2),(1,1)".into()]);
        assert_eq!(text(&Type::BOX_ARRAY, "{(1,1),(0,0);(2,2),(1,1)}"), boxes);
        assert_eq!(text(&Type::INT2_VECTOR, "1 2"), "1 2".into());
    }
}
