//! Turns replies into rows. Redis 2 replies with flat lists where newer versions
//! can reply with maps and numbers, so both are brought into the same form.

use super::command::Command;
use crate::{Field, Row, Rows, Value};
use ::redis::Value as Reply;
use serde_json::Value as Json;

/// The rows to show for a command's reply.
pub(super) fn rows(command: &Command, reply: Reply) -> Rows {
    match shape(command, reply) {
        Reply::Map(pairs) => Rows {
            fields: fields(["field", "value"]),
            rows: pairs
                .into_iter()
                .map(|(name, value)| vec![cell(name), cell(value)])
                .collect(),
        },
        Reply::Array(items) if items.iter().any(|item| matches!(item, Reply::Map(_))) => {
            objects(items)
        }
        Reply::Array(items) | Reply::Set(items) => Rows {
            fields: fields(["result"]),
            rows: items.into_iter().map(|item| vec![cell(item)]).collect(),
        },
        reply => single("result", cell(reply)),
    }
}

/// The reply in one cell.
pub(super) fn value(line: &str, reply: Reply) -> Value {
    match Command::parse(line) {
        Some(command) => cell(shape(&command, reply)),
        None => cell(reply),
    }
}

pub(super) fn single(name: &str, value: Value) -> Rows {
    Rows {
        fields: fields([name]),
        rows: vec![vec![value]],
    }
}

pub(super) fn fields<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<Field> {
    let field = |name: &str| Field {
        name: name.into(),
        ..Field::default()
    };
    names.into_iter().map(field).collect()
}

/// A column for each name that an item has.
fn objects(items: Vec<Reply>) -> Rows {
    let mut names: Vec<String> = Vec::new();
    let mut rows: Vec<Row> = Vec::new();
    for item in items {
        let mut row = vec![Value::Null; names.len()];
        let Reply::Map(pairs) = item else {
            rows.push(row);
            continue;
        };
        for (name, value) in pairs {
            let name = text(&name);
            let index = names.iter().position(|known| *known == name);
            let index = index.unwrap_or_else(|| {
                names.push(name);
                row.push(Value::Null);
                names.len() - 1
            });
            row[index] = cell(value);
        }
        rows.push(row);
    }
    for row in &mut rows {
        row.resize(names.len(), Value::Null);
    }
    Rows {
        fields: fields(names.iter().map(String::as_str)),
        rows,
    }
}

/// The value of one cell. What is not text stays as bytes.
pub(super) fn cell(reply: Reply) -> Value {
    match reply {
        Reply::Nil => Value::Null,
        Reply::Int(value) => Value::Int(value),
        Reply::Double(value) => Value::Float(value),
        Reply::Boolean(value) => Value::Bool(value),
        Reply::BulkString(bytes) => match String::from_utf8(bytes) {
            Ok(text) => Value::Text(text),
            Err(error) => Value::Bytes(error.into_bytes()),
        },
        Reply::BigNumber(_) => Value::Decimal(text(&reply)),
        Reply::Attribute { data, .. } => cell(*data),
        Reply::Array(_) | Reply::Set(_) | Reply::Map(_) | Reply::Push { .. } => {
            Value::Json(json(reply))
        }
        reply => Value::Text(text(&reply)),
    }
}

fn json(reply: Reply) -> Json {
    match reply {
        Reply::Nil => Json::Null,
        Reply::Int(value) => value.into(),
        Reply::Double(value) if value.fract() == 0.0 && value.abs() < 1e15 => (value as i64).into(),
        Reply::Double(value) if value.is_finite() => value.into(),
        Reply::Boolean(value) => value.into(),
        Reply::Array(items) | Reply::Set(items) | Reply::Push { data: items, .. } => {
            items.into_iter().map(json).collect()
        }
        Reply::Map(pairs) => {
            let pairs = pairs
                .into_iter()
                .map(|(name, value)| (text(&name), json(value)));
            Json::Object(pairs.collect())
        }
        Reply::Attribute { data, .. } => json(*data),
        reply => text(&reply).into(),
    }
}

pub(super) fn text(reply: &Reply) -> String {
    match reply {
        Reply::Nil => String::new(),
        Reply::Int(value) => value.to_string(),
        Reply::Double(value) => value.to_string(),
        Reply::Boolean(value) => value.to_string(),
        Reply::BulkString(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        Reply::BigNumber(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        Reply::SimpleString(text) => text.clone(),
        Reply::VerbatimString { text, .. } => text.clone(),
        Reply::Okay => "OK".into(),
        Reply::ServerError(error) => server_error(error.code(), error.details()),
        other => json(other.clone()).to_string(),
    }
}

pub(super) fn server_error(code: &str, details: Option<&str>) -> String {
    match details {
        Some(details) => format!("{code} {details}"),
        None => code.into(),
    }
}

fn key(name: &str) -> Reply {
    Reply::SimpleString(name.into())
}

fn each(reply: Reply, change: impl FnMut(Reply) -> Reply) -> Reply {
    match reply {
        Reply::Array(items) | Reply::Set(items) => {
            Reply::Array(items.into_iter().map(change).collect())
        }
        reply => reply,
    }
}

/// Names the items of a list.
fn named(reply: Reply, names: &[&str]) -> Reply {
    match reply {
        Reply::Array(items) if !items.is_empty() => {
            Reply::Map(names.iter().map(|name| key(name)).zip(items).collect())
        }
        Reply::Array(_) => Reply::Nil,
        reply => reply,
    }
}

/// Reads a flat list of names and values.
fn object(reply: Reply) -> Reply {
    let Reply::Array(items) = reply else {
        return reply;
    };
    let mut pairs = Vec::with_capacity(items.len() / 2);
    let mut items = items.into_iter();
    while let (Some(name), Some(value)) = (items.next(), items.next()) {
        pairs.push((name, value));
    }
    Reply::Map(pairs)
}

/// Changes a named value of an object.
fn with(reply: Reply, name: &str, change: impl Fn(Reply) -> Reply) -> Reply {
    let Reply::Map(pairs) = reply else {
        return reply;
    };
    let change = |(key, value)| match text(&key) == name {
        true => (key, change(value)),
        false => (key, value),
    };
    Reply::Map(pairs.into_iter().map(change).collect())
}

fn double(reply: Reply) -> Reply {
    match &reply {
        Reply::BulkString(_) => text(&reply).parse().map_or(reply, Reply::Double),
        _ => reply,
    }
}

/// A list of pairs, flat or nested, with a name for both.
fn pairs(reply: Reply, names: [&str; 2]) -> Reply {
    let Reply::Array(items) = reply else {
        return reply;
    };
    let nested = matches!(items.first(), Some(Reply::Array(_)));
    match nested {
        true => each(Reply::Array(items), |item| named(item, &names)),
        false => {
            let mut items = items.into_iter();
            let mut pairs = Vec::new();
            while let (Some(first), Some(second)) = (items.next(), items.next()) {
                pairs.push(named(Reply::Array(vec![first, second]), &names));
            }
            Reply::Array(pairs)
        }
    }
}

fn scored(reply: Reply) -> Reply {
    each(pairs(reply, ["value", "score"]), |item| {
        with(item, "score", double)
    })
}

/// An entry of a stream.
fn message(reply: Reply) -> Reply {
    let names = [
        "id",
        "message",
        "millisElapsedFromDelivery",
        "deliveriesCounter",
    ];
    with(named(reply, &names), "message", object)
}

fn messages(reply: Reply) -> Reply {
    each(reply, message)
}

/// The rows of a page, each with the cursor of the next page.
fn page(reply: Reply, items: impl Fn(Reply) -> Reply) -> Reply {
    let Reply::Array(parts) = reply else {
        return reply;
    };
    let mut parts = parts.into_iter();
    let cursor = parts.next().unwrap_or(Reply::Nil);
    let row = |pairs: Vec<(Reply, Reply)>| {
        let mut row = vec![(key("cursor"), cursor.clone())];
        row.extend(pairs);
        Reply::Map(row)
    };
    let rows = match items(parts.next().unwrap_or(Reply::Nil)) {
        Reply::Array(items) => items
            .into_iter()
            .map(|item| match item {
                Reply::Map(pairs) => row(pairs),
                item => row(vec![(key("value"), item)]),
            })
            .collect(),
        _ => Vec::new(),
    };
    // A page can be empty before the end, and the cursor is needed to go on.
    Reply::Array(if rows.is_empty() {
        vec![row(Vec::new())]
    } else {
        rows
    })
}

/// The lines of `INFO`.
pub(super) fn info(text: &str) -> Vec<(String, String)> {
    let line = |line: &str| {
        let (name, value) = line.split_once(':')?;
        (!name.starts_with('#')).then(|| (name.into(), value.into()))
    };
    text.lines().filter_map(line).collect()
}

/// A line of `CLIENT LIST`.
fn client(line: &str) -> Reply {
    let pair = |pair: &str| {
        let (name, value) = pair.split_once('=')?;
        let number = value.parse().map(Reply::Int);
        Some((key(name), number.unwrap_or_else(|_| key(value))))
    };
    Reply::Map(line.split_whitespace().filter_map(pair).collect())
}

fn node(reply: Reply) -> Reply {
    named(reply, &["host", "port", "id"])
}

fn shape(command: &Command, reply: Reply) -> Reply {
    if matches!(reply, Reply::Nil | Reply::Okay | Reply::ServerError(_)) {
        return reply;
    }
    // Between MULTI and EXEC.
    if matches!(&reply, Reply::SimpleString(text) if text == "QUEUED") {
        return reply;
    }
    match command.name.as_str() {
        "info" => {
            let pairs = info(&text(&reply)).into_iter();
            Reply::Map(
                pairs
                    .map(|(name, value)| (key(&name), key(&value)))
                    .collect(),
            )
        }
        "client info" => client(&text(&reply)),
        "client list" => Reply::Array(text(&reply).lines().map(client).collect()),
        "hgetall" | "config get" | "pubsub numsub" | "pubsub shardnumsub" | "hello"
        | "memory stats" => object(reply),
        "lcs" if command.has("idx") => object(reply),
        "acl getuser" => with(object(reply), "selectors", |items| each(items, object)),
        "function list" => each(reply, |item| {
            with(object(item), "functions", |items| each(items, object))
        }),
        "module list" | "xinfo groups" | "xinfo consumers" => each(reply, object),
        "xinfo stream" => {
            let reply = with(object(reply), "first-entry", message);
            with(reply, "last-entry", message)
        }
        "xrange" | "xrevrange" | "xclaim" => messages(reply),
        "xread" | "xreadgroup" => {
            let reply = match reply {
                Reply::Map(pairs) => {
                    let pair = |(name, value)| Reply::Array(vec![name, value]);
                    Reply::Array(pairs.into_iter().map(pair).collect())
                }
                reply => reply,
            };
            each(pairs(reply, ["name", "messages"]), |item| {
                with(item, "messages", messages)
            })
        }
        "xautoclaim" => {
            let names = ["nextId", "messages", "deletedMessages"];
            with(named(reply, &names), "messages", messages)
        }
        "xpending" if command.words.len() > 3 => {
            let names = [
                "id",
                "consumer",
                "millisecondsSinceLastDelivery",
                "deliveriesCounter",
            ];
            each(reply, |item| named(item, &names))
        }
        "xpending" => {
            let reply = named(reply, &["pending", "firstId", "lastId", "consumers"]);
            with(reply, "consumers", |items| {
                pairs(items, ["name", "deliveriesCounter"])
            })
        }
        "scan" | "sscan" => page(reply, |items| items),
        "hscan" if command.has("novalues") => page(reply, |items| items),
        "hscan" => page(reply, |items| pairs(items, ["field", "value"])),
        "zscan" => page(reply, scored),
        "hrandfield" if command.has("withvalues") => pairs(reply, ["field", "value"]),
        "zrange" | "zrevrange" | "zrangebyscore" | "zrevrangebyscore" | "zrandmember"
        | "zunion" | "zinter" | "zdiff"
            if command.has("withscores") =>
        {
            scored(reply)
        }
        "zpopmin" | "zpopmax" => match scored(reply) {
            Reply::Array(mut items) if items.len() < 2 => items.pop().unwrap_or(Reply::Nil),
            reply => reply,
        },
        "bzpopmin" | "bzpopmax" => with(named(reply, &["key", "value", "score"]), "score", double),
        "zmpop" | "bzmpop" => with(named(reply, &["key", "members"]), "members", scored),
        "lmpop" | "blmpop" => named(reply, &["key", "elements"]),
        "blpop" | "brpop" => named(reply, &["key", "element"]),
        "zscore" | "zincrby" | "zadd" | "geodist" => double(reply),
        "zmscore" => each(reply, double),
        "geopos" => each(reply, |item| named(item, &["longitude", "latitude"])),
        "command" | "command info" => each(reply, |item| {
            let names = [
                "name",
                "arity",
                "flags",
                "firstKeyIndex",
                "lastKeyIndex",
                "step",
                "categories",
            ];
            named(item, &names)
        }),
        "command getkeysandflags" => pairs(reply, ["key", "flags"]),
        "cluster slots" => each(reply, |item| {
            let Reply::Array(mut items) = item else {
                return item;
            };
            let replicas = items
                .split_off(items.len().min(3))
                .into_iter()
                .map(node)
                .collect();
            items.push(Reply::Array(replicas));
            with(
                named(Reply::Array(items), &["from", "to", "master", "replicas"]),
                "master",
                node,
            )
        }),
        _ => reply,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bulk(text: &str) -> Reply {
        Reply::BulkString(text.into())
    }

    fn list<const N: usize>(items: [Reply; N]) -> Reply {
        Reply::Array(items.into())
    }

    fn shown(line: &str, reply: Reply) -> (Vec<String>, Vec<Row>) {
        let rows = rows(&Command::parse(line).unwrap(), reply);
        (
            rows.fields.into_iter().map(|field| field.name).collect(),
            rows.rows,
        )
    }

    /// Redis 7 replies in another form after `HELLO 3`.
    #[test]
    fn reads_both_protocols() {
        let scores = [
            list([bulk("a"), bulk("1.5"), bulk("b"), bulk("2")]),
            list([
                list([bulk("a"), Reply::Double(1.5)]),
                list([bulk("b"), Reply::Double(2.0)]),
            ]),
        ];
        for reply in scores {
            let (names, rows) = shown("ZRANGE z 0 -1 WITHSCORES", reply);
            assert_eq!(names, ["value", "score"]);
            assert_eq!(rows, [["a".into(), 1.5.into()], ["b".into(), 2.0.into()]]);
        }
        let hashes = [
            list([bulk("a"), bulk("1")]),
            Reply::Map(vec![(bulk("a"), bulk("1"))]),
        ];
        for reply in hashes {
            let (names, rows) = shown("HGETALL h", reply);
            assert_eq!(names, ["field", "value"]);
            assert_eq!(rows, [["a".into(), "1".into()]]);
        }
        let entry = || list([bulk("1-0"), list([bulk("a"), bulk("b")])]);
        let streams = [
            list([list([bulk("s"), list([entry()])])]),
            Reply::Map(vec![(bulk("s"), list([entry()]))]),
        ];
        for reply in streams {
            let (names, rows) = shown("XREAD STREAMS s 0", reply);
            assert_eq!(names, ["name", "messages"]);
            let messages = serde_json::json!([{"id": "1-0", "message": {"a": "b"}}]);
            assert_eq!(rows, [["s".into(), messages.into()]]);
        }
    }

    #[test]
    fn keeps_cursor_of_empty_page() {
        let (names, rows) = shown("SCAN 0", list([bulk("12"), list([])]));
        assert_eq!(
            (names, rows),
            (vec!["cursor".into()], vec![vec!["12".into()]])
        );
        let (names, rows) = shown("SCAN 0", list([bulk("0"), list([bulk("a")])]));
        assert_eq!(names, ["cursor", "value"]);
        assert_eq!(rows, [["0".into(), "a".into()]]);
    }

    #[test]
    fn shows_missing_items() {
        let place = list([bulk("1"), bulk("2")]);
        let (names, rows) = shown("GEOPOS g a b", list([Reply::Nil, place]));
        assert_eq!(names, ["longitude", "latitude"]);
        assert_eq!(rows, [[Value::Null, Value::Null], ["1".into(), "2".into()]]);
        assert_eq!(shown("ZPOPMIN z", list([])).1, [[Value::Null]]);
        assert_eq!(
            shown("GET a", Reply::BulkString(vec![255])).1,
            [[vec![255].into()]]
        );
    }
}
