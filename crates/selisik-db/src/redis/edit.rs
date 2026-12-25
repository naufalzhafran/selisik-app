//! Values that the user edited. Lists, sets, hashes, sorted sets and streams are
//! edited as JSON.

use crate::{Error, Result, Value};
use ::redis::{Cmd, cmd};
use serde_json::Value as Json;

/// The key of a row, or any other text as Redis stores it.
pub(super) fn bytes(value: &Value) -> Vec<u8> {
    match value {
        Value::Bytes(bytes) => bytes.clone(),
        value => value.to_string().into_bytes(),
    }
}

fn json(value: &Value) -> Result<Json> {
    match value {
        Value::Text(text) => serde_json::from_str(text)
            .map_err(|error| Error::Other(format!("Invalid JSON: {error}"))),
        Value::Json(json) => Ok(json.clone()),
        Value::Array(items) => {
            let item = |item: &Value| match item {
                Value::Json(json) => json.clone(),
                item => item.to_string().into(),
            };
            Ok(items.iter().map(item).collect())
        }
        value => Ok(value.to_string().into()),
    }
}

fn text(json: &Json) -> String {
    match json {
        Json::String(text) => text.clone(),
        json => json.to_string(),
    }
}

fn list(value: &Value) -> Result<Vec<Json>> {
    match json(value)? {
        Json::Array(items) => Ok(items),
        _ => Err(Error::other("The value must be a JSON array")),
    }
}

fn hash(json: &Json) -> Result<Vec<(String, String)>> {
    let object = json.as_object();
    let object = object.ok_or_else(|| Error::other("The value must be a JSON object"))?;
    Ok(object
        .iter()
        .map(|(field, value)| (field.clone(), text(value)))
        .collect())
}

/// The type for a new key, from the form of its value.
pub(super) fn infer(value: &Value) -> &'static str {
    let Ok(json) = json(value) else {
        return "string";
    };
    let first = json.get(0);
    let has = |name| first.is_some_and(|first| first.get(name).is_some());
    match &json {
        Json::Object(_) => "hash",
        Json::Array(_) if has("value") && has("score") => "zset",
        Json::Array(_) if has("id") && has("message") => "stream",
        Json::Array(items) if !items.is_empty() => "list",
        _ => "string",
    }
}

/// The commands that write a value. Except for `string` and JSON the key must
/// not exist any more. Nothing is left to do for an empty value, because Redis
/// has no empty lists, sets, hashes or sorted sets.
pub(super) fn write(key: &[u8], kind: &str, value: &Value) -> Result<Vec<Cmd>> {
    let start = |name: &str| {
        let mut command = cmd(name);
        command.arg(key);
        command
    };
    if value.is_null() {
        return Err(Error::other("Redis has no NULL values"));
    }
    let mut commands = Vec::new();
    match kind {
        "string" => {
            let bytes = match value {
                // Text in quotes stands for exactly this text.
                Value::Text(text) => serde_json::from_str::<String>(text)
                    .map_or_else(|_| text.clone().into_bytes(), String::into_bytes),
                value => bytes(value),
            };
            let mut set = start("SET");
            set.arg(bytes);
            commands.push(set);
        }
        "ReJSON-RL" => {
            let mut set = start("JSON.SET");
            set.arg(".").arg(bytes(value));
            commands.push(set);
        }
        "list" | "set" => {
            let items: Vec<String> = list(value)?.iter().map(text).collect();
            if !items.is_empty() {
                let mut push = start(if kind == "list" { "RPUSH" } else { "SADD" });
                push.arg(items);
                commands.push(push);
            }
        }
        "hash" => {
            for (field, value) in hash(&json(value)?)? {
                let mut set = start("HSET");
                set.arg(field).arg(value);
                commands.push(set);
            }
        }
        "zset" => {
            let mut add = start("ZADD");
            let items = list(value)?;
            for item in &items {
                let (Some(member), Some(score)) = (item.get("value"), item.get("score")) else {
                    return Err(Error::other("Each item needs a value and a score"));
                };
                let score = text(score);
                if score.parse().is_ok_and(|score: f64| !score.is_nan()) {
                    add.arg(score).arg(text(member));
                } else {
                    return Err(Error::Other(format!("Invalid score: {score}")));
                }
            }
            if !items.is_empty() {
                commands.push(add);
            }
        }
        "stream" => {
            for item in list(value)? {
                let (Some(id), Some(message)) = (item.get("id"), item.get("message")) else {
                    return Err(Error::other("Each entry needs an id and a message"));
                };
                let (id, message) = (text(id), hash(message)?);
                if message.is_empty() {
                    return Err(Error::other("A message needs at least one field"));
                }
                let mut add = start("XADD");
                add.arg(if id.is_empty() { "*" } else { &id });
                for (field, value) in message {
                    add.arg(field).arg(value);
                }
                commands.push(add);
            }
        }
        kind => {
            return Err(Error::Other(format!(
                "Values of type {kind} cannot be edited"
            )));
        }
    }
    Ok(commands)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(kind: &str, value: &str) -> Result<Vec<Vec<String>>> {
        let words = |command: &Cmd| {
            let word = |arg| match arg {
                ::redis::Arg::Simple(bytes) => String::from_utf8_lossy(bytes).into_owned(),
                _ => String::new(),
            };
            command.args_iter().map(word).collect()
        };
        Ok(write(b"k", kind, &value.into())?
            .iter()
            .map(words)
            .collect())
    }

    #[test]
    fn infers_types() {
        let cases = [
            ("text", "string"),
            ("12", "string"),
            ("[]", "string"),
            (r#""[1]""#, "string"),
            ("[1, 2]", "list"),
            (r#"{"a": 1}"#, "hash"),
            (r#"[{"value": "a", "score": 0}]"#, "zset"),
            (r#"[{"id": "*", "message": {"a": "b"}}]"#, "stream"),
        ];
        for (value, kind) in cases {
            assert_eq!(infer(&value.into()), kind, "{value}");
        }
    }

    #[test]
    fn writes_values() {
        let cases: [(&str, &str, &[&[&str]]); 8] = [
            ("string", "1.0", &[&["SET", "k", "1.0"]]),
            ("string", r#"{ "a": 1 }"#, &[&["SET", "k", r#"{ "a": 1 }"#]]),
            ("string", r#""[1]""#, &[&["SET", "k", "[1]"]]),
            (
                "list",
                r#"["a", 1.50, {"b": null}]"#,
                &[&["RPUSH", "k", "a", "1.50", r#"{"b":null}"#]],
            ),
            ("set", "[]", &[]),
            (
                "hash",
                r#"{"b": "", "a": 2}"#,
                &[&["HSET", "k", "b", ""], &["HSET", "k", "a", "2"]],
            ),
            (
                "zset",
                r#"[{"value": "a", "score": "inf"}]"#,
                &[&["ZADD", "k", "inf", "a"]],
            ),
            (
                "stream",
                r#"[{"id": "", "message": {"a": "b"}}]"#,
                &[&["XADD", "k", "*", "a", "b"]],
            ),
        ];
        for (kind, value, expected) in cases {
            assert_eq!(written(kind, value).unwrap(), expected, "{kind} {value}");
        }
        let refused = [
            ("list", "text"),
            ("list", "{}"),
            ("hash", "[]"),
            ("zset", r#"[{"value": "a"}]"#),
            ("zset", r#"[{"value": "a", "score": "b"}]"#),
            ("stream", r#"[{"id": "*", "message": {}}]"#),
            ("vectorset", "[]"),
        ];
        for (kind, value) in refused {
            assert!(written(kind, value).is_err(), "{kind} {value}");
        }
    }
}
