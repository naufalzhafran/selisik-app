//! Redis. Needs the servers of `tests/databases.sh`.

#[macro_use]
mod common;

use common::{Report, insert, row};
use selisik_core::connection::{ConnectionKind, SavedConnection};
use selisik_db::*;
use serde_json::{Value as Json, json};
use std::sync::Arc;
use std::time::{Duration, Instant};

const NEW: u16 = 55600;
const TLS: u16 = 55601;
const OLD: u16 = 55605;

fn connection(port: u16, database: u8) -> SavedConnection {
    let mut connection = SavedConnection::new(ConnectionKind::Redis);
    connection.host = Some("127.0.0.1".into());
    connection.port = Some(port);
    connection.database = Some(database.to_string());
    connection
}

async fn open(connection: &SavedConnection) -> Redis {
    Redis(connect(connection, &Limits::default()).await.unwrap())
}

struct Redis(Arc<dyn Driver>);

fn plain(value: &Value) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Bool(value) => (*value).into(),
        Value::Int(value) => (*value).into(),
        Value::Float(value) if value.fract() == 0.0 => (*value as i64).into(),
        Value::Float(value) => (*value).into(),
        Value::Json(value) => value.clone(),
        value => value.to_string().into(),
    }
}

/// Each row as an object, or as its only value for the column `result`.
fn plain_rows(rows: &Rows) -> Vec<Json> {
    let plain_row = |values: &Row| match &rows.fields[..] {
        [field] if field.name == "result" => plain(&values[0]),
        fields => {
            let pairs = fields.iter().zip(values);
            Json::Object(
                pairs
                    .map(|(field, value)| (field.name.clone(), plain(value)))
                    .collect(),
            )
        }
    };
    rows.rows.iter().map(plain_row).collect()
}

fn sorted(json: Json) -> Vec<String> {
    let mut items: Vec<String> = json
        .as_array()
        .unwrap()
        .iter()
        .map(Json::to_string)
        .collect();
    items.sort();
    items
}

/// Commands and the rows they return: `=>` in this order, `~>` in any order,
/// and `?>` for one of these.
const COMMANDS: &str = r#"
# Text
SET k "hello world" => ["OK"]
GET k => ["hello world"]
SETEX e 10 "expires" => ["OK"]
GET e => ["expires"]
TTL e ?> [9, 10]
SETNX n "first value" => [1]
SETNX n "second value" => [0]
GET n => ["first value"]
MSET a 1 b 2 c 3 => ["OK"]
MGET a b c => ["1", "2", "3"]
APPEND k "!" => [12]
STRLEN k => [12]
GETRANGE k 6 10 => ["world"]
SETRANGE k 6 "Redis" => [12]
GET k => ["hello Redis!"]
GETSET k "new" => ["hello Redis!"]
GET k => ["new"]
MSETNX a 1 z 3 => [0]
MSETNX x 1 y 3 => [1]
PSETEX p 10000 "value" => ["OK"]
GET missing => [null]
--
# Lists
LPUSH l "item3" "item2" "item1" => [3]
LRANGE l 0 -1 => ["item1", "item2", "item3"]
RPUSH l "item4" => [4]
RPOP l => ["item4"]
LINSERT l BEFORE "item2" "between" => [4]
LSET l 0 "changed" => ["OK"]
LRANGE l 0 -1 => ["changed", "between", "item2", "item3"]
LTRIM l 1 2 => ["OK"]
LREM l 1 "item2" => [1]
LLEN l => [1]
LINDEX l 0 => ["between"]
BLPOP l 1 => [{"field": "key", "value": "l"}, {"field": "element", "value": "between"}]
RPUSH l "item" => [1]
BRPOP l 1 => [{"field": "key", "value": "l"}, {"field": "element", "value": "item"}]
LPUSHX missing "item" => [0]
RPUSHX missing "item" => [0]
LRANGE missing 0 -1 => []
--
# Hashes
HSET h field1 "value1" => [1]
HGET h field1 => ["value1"]
HMSET h field1 "value1" field2 "value2" field3 "value3" => ["OK"]
HGETALL h => [{"field": "field1", "value": "value1"}, {"field": "field2", "value": "value2"}, {"field": "field3", "value": "value3"}]
HDEL h field2 => [1]
HEXISTS h field1 => [1]
HEXISTS h field2 => [0]
HMGET h field1 field3 missing => ["value1", "value3", null]
HSETNX h field1 "other" => [0]
HSTRLEN h field1 => [6]
HLEN h => [2]
HKEYS h ~> ["field1", "field3"]
HVALS h ~> ["value1", "value3"]
HSCAN h 0 => [{"cursor": "0", "field": "field1", "value": "value1"}, {"cursor": "0", "field": "field3", "value": "value3"}]
HSET n counter 10 price 10.50 => [2]
HINCRBY n counter 5 => [15]
HGET n counter => ["15"]
HINCRBYFLOAT n price 2.1 => ["12.6"]
--
# Sets
SADD s "a" "b" "c" => [3]
SMEMBERS s ~> ["a", "b", "c"]
SREM s "b" => [1]
SISMEMBER s "a" => [1]
SISMEMBER s "b" => [0]
SCARD s => [2]
SRANDMEMBER s ?> ["a", "c"]
SADD t "c" "d" => [2]
SUNION s t ~> ["a", "c", "d"]
SINTER s t => ["c"]
SDIFF s t => ["a"]
SDIFFSTORE r s t => [1]
SMEMBERS r => ["a"]
SINTERSTORE r s t => [1]
SUNIONSTORE r s t => [3]
SMOVE s t "a" => [1]
SISMEMBER t "a" => [1]
SPOP s => ["c"]
SSCAN r 0 ~> [{"cursor": "0", "value": "a"}, {"cursor": "0", "value": "c"}, {"cursor": "0", "value": "d"}]
--
# Sorted sets
ZADD z 1 "one" 2 "two" 3 "three" 4 "four" => [4]
ZRANGE z 0 -1 => ["one", "two", "three", "four"]
ZRANGE z 0 1 WITHSCORES => [{"value": "one", "score": 1}, {"value": "two", "score": 2}]
ZREVRANGE z 0 1 => ["four", "three"]
ZRANGEBYSCORE z 1 2 => ["one", "two"]
ZREVRANGEBYSCORE z 2 1 => ["two", "one"]
ZREVRANGEBYSCORE z 2 1 WITHSCORES => [{"value": "two", "score": 2}, {"value": "one", "score": 1}]
ZCOUNT z 2 3 => [2]
ZCARD z => [4]
ZRANK z "two" => [1]
ZREVRANK z "two" => [2]
ZINCRBY z 0.5 "one" => [1.5]
ZSCORE z "one" => [1.5]
ZSCORE z "missing" => [null]
ZSCAN z 0 COUNT 100 MATCH "o*" => [{"cursor": "0", "value": "one", "score": 1.5}]
ZPOPMAX z => [{"field": "value", "value": "four"}, {"field": "score", "value": 4}]
ZPOPMIN z => [{"field": "value", "value": "one"}, {"field": "score", "value": 1.5}]
ZPOPMIN z 2 => [{"value": "two", "score": 2}, {"value": "three", "score": 3}]
ZPOPMIN z => [null]
ZADD z 1 "one" 2 "two" 3 "three" 4 "four" => [4]
ZREM z "two" => [1]
ZREMRANGEBYRANK z 0 0 => [1]
ZREMRANGEBYSCORE z 4 5 => [1]
ZRANGE z 0 -1 => ["three"]
--
# Keys
SET k "value" => ["OK"]
EXPIRE k 30 => [1]
TTL k ?> [29, 30]
PERSIST k => [1]
TTL k => [-1]
PEXPIRE k 10000 => [1]
EXPIREAT k 4102444800 => [1]
EXISTS k missing => [1]
RENAME k new => ["OK"]
TOUCH new missing => [1]
TYPE new => ["string"]
TYPE missing => ["none"]
KEYS n* => ["new"]
RANDOMKEY => ["new"]
SCAN 0 MATCH n* COUNT 1000 => [{"cursor": "0", "value": "new"}]
DBSIZE => [1]
UNLINK new => [1]
DEL new => [0]
INCR n => [1]
INCRBY n 5 => [6]
DECRBY n 2 => [4]
DECR n => [3]
INCRBYFLOAT n 0.5 => ["3.5"]
RPUSH l 3 1 2 => [3]
SORT l => ["1", "2", "3"]
MOVE l 1 => [1]
SELECT 1 => ["OK"]
LRANGE l 0 -1 => ["3", "1", "2"]
DEL l => [1]
SELECT 0 => ["OK"]
EXISTS l => [0]
--
# Bits
SETBIT a 0 1 => [0]
SETBIT a 7 1 => [0]
GETBIT a 7 => [1]
GETBIT a 1 => [0]
BITCOUNT a => [2]
SETBIT b 7 1 => [0]
BITOP AND r a b => [1]
BITCOUNT r => [1]
--
# Streams
XADD x 1-0 a 1 b 2 => ["1-0"]
XADD x 2-0 c 3 => ["2-0"]
XLEN x => [2]
XRANGE x - + => [{"id": "1-0", "message": {"a": "1", "b": "2"}}, {"id": "2-0", "message": {"c": "3"}}]
XREVRANGE x + - COUNT 1 => [{"id": "2-0", "message": {"c": "3"}}]
XREAD STREAMS x 1-0 => [{"name": "x", "messages": [{"id": "2-0", "message": {"c": "3"}}]}]
XREAD STREAMS x 2-0 => [null]
XGROUP CREATE x g 0 => ["OK"]
XREADGROUP GROUP g me COUNT 1 STREAMS x > => [{"name": "x", "messages": [{"id": "1-0", "message": {"a": "1", "b": "2"}}]}]
XPENDING x g => [{"field": "pending", "value": 1}, {"field": "firstId", "value": "1-0"}, {"field": "lastId", "value": "1-0"}, {"field": "consumers", "value": [{"name": "me", "deliveriesCounter": "1"}]}]
XTRIM x MAXLEN 1 => [1]
--
# The server
PING => ["PONG"]
ECHO "Hello World" => ["Hello World"]
WATCH w => ["OK"]
UNWATCH => ["OK"]
MULTI => ["OK"]
HGETALL h => ["QUEUED"]
SET k 1 => ["QUEUED"]
LPUSH k 1 => ["QUEUED"]
EXEC => [[], "OK", "WRONGTYPE Operation against a key holding the wrong kind of value"]
EVAL "return redis.call('SET', KEYS[1], ARGV[1])" 1 k "a value" => ["OK"]
EVAL "return redis.call('GET', KEYS[1])" 1 k => ["a value"]
SCRIPT LOAD "return redis.call('GET', KEYS[1])" => ["d3c21d0c2b9ca22f82737626a27bcaf5d288f99f"]
EVALSHA d3c21d0c2b9ca22f82737626a27bcaf5d288f99f 1 k => ["a value"]
SCRIPT EXISTS missing => [0]
SCRIPT FLUSH => ["OK"]
PUBLISH channel "hello" => [0]
PUBSUB CHANNELS => []
PUBSUB NUMSUB channel => [{"field": "channel", "value": 0}]
PUBSUB NUMPAT => [0]
CONFIG GET databases => [{"field": "databases", "value": "16"}]
PFADD p1 "a" "b" => [1]
PFADD p1 "a" => [0]
PFADD p2 "b" "c" => [1]
PFMERGE p p1 p2 => ["OK"]
PFCOUNT p => [3]
GEOADD g 13.361389 38.115556 "Palermo" 15.087269 37.502669 "Catania" => [2]
GEODIST g "Palermo" "Catania" km => [166.2742]
GEORADIUS g 15 37 200 km ~> ["Palermo", "Catania"]
GEOPOS g missing => [null]
--
# Errors
SET k "text" => ["OK"]
LPUSH k "item" => [{"error": "WRONGTYPE Operation against a key holding the wrong kind of value"}]
SET k => [{"error": "ERR wrong number of arguments for 'set' command"}]
SET k "open => [{"error": "Invalid argument(s): a quote is not closed or has text after it"}]
SUBSCRIBE a => [{"error": "SUBSCRIBE is not supported here"}]
GET k => ["text"]
"#;

/// Commands that only newer servers have.
const NEW_COMMANDS: &str = r#"
SET k "value" => ["OK"]
COPY k copy => [1]
GETEX k EX 30 => ["value"]
GETDEL k => ["value"]
GET k => [null]
SCAN 0 TYPE string COUNT 1000 => [{"cursor": "0", "value": "copy"}]
SCAN 0 TYPE list COUNT 1000 => [{"cursor": "0"}]
RPUSH a "item1" "item2" => [2]
LMOVE a b LEFT RIGHT => ["item1"]
LRANGE b 0 -1 => ["item1"]
HSET h f v => [1]
HRANDFIELD h => ["f"]
ZADD z 1 a 2.5 b => [2]
ZMSCORE z a b c => [1, 2.5, null]
ZMPOP 1 z MIN => [{"field": "key", "value": "z"}, {"field": "members", "value": [{"value": "a", "score": 1}]}]
HELLO 3 *> []
HGETALL h => [{"field": "f", "value": "v"}]
ZRANGE z 0 -1 WITHSCORES => [{"value": "b", "score": 2.5}]
ZPOPMIN z => [{"field": "value", "value": "b"}, {"field": "score", "value": 2.5}]
SADD s a => [1]
SMEMBERS s => ["a"]
XADD x 1-0 a 1 => ["1-0"]
XREAD STREAMS x 0 => [{"name": "x", "messages": [{"id": "1-0", "message": {"a": "1"}}]}]
HELLO 2 *> []
"#;

impl Redis {
    async fn rows(&self, line: &str) -> Vec<Json> {
        let results = self.0.query(line, &QueryOptions::default()).await.unwrap();
        assert_eq!(results.len(), 1, "{line}");
        assert_eq!(results[0].text, line);
        plain_rows(&results[0].data)
    }

    async fn one(&self, line: &str) -> Json {
        self.rows(line).await.remove(0)
    }

    async fn session(&self, script: &str) {
        self.rows("FLUSHDB").await;
        for line in script
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
        {
            if line == "--" {
                self.rows("FLUSHDB").await;
                continue;
            }
            let arrow = [" => ", " ~> ", " ?> ", " *> "]
                .into_iter()
                .find(|arrow| line.contains(arrow));
            let (command, expected) = line.split_once(arrow.unwrap()).unwrap();
            let expected: Json = serde_json::from_str(expected).unwrap();
            let rows = self.rows(command).await;
            match arrow.unwrap() {
                " => " => assert_eq!(Json::Array(rows), expected, "{command}"),
                " ~> " => assert_eq!(sorted(rows.into()), sorted(expected), "{command}"),
                " ?> " => assert!(
                    expected.as_array().unwrap().contains(&rows[0]),
                    "{command}: {rows:?}"
                ),
                _ => assert!(rows[0].get("error").is_none(), "{command}: {rows:?}"),
            }
        }
    }

    async fn runs_commands(&self) {
        self.session(COMMANDS).await;
    }

    async fn runs_new_commands(&self) {
        self.session(NEW_COMMANDS).await;
    }

    async fn runs_other_commands(&self) {
        self.rows("FLUSHDB").await;
        let time = self.rows("TIME").await;
        assert_eq!(time.len(), 2);
        assert!(time[0].as_str().unwrap().parse::<u64>().is_ok());
        self.rows(r#"SET "\xff" "\xfe""#).await;
        let options = QueryOptions::default();
        let result = self
            .0
            .query(r#"GET "\xff""#, &options)
            .await
            .unwrap()
            .remove(0);
        assert_eq!(result.data.rows, [[Value::Bytes(vec![254])]]);
        let result = self
            .0
            .query(r#"DUMP "\xff""#, &options)
            .await
            .unwrap()
            .remove(0);
        assert!(matches!(&result.data.rows[0][0], Value::Bytes(bytes) if !bytes.is_empty()));
        let info = self.rows("INFO server").await;
        assert!(
            info.iter().any(|row| row["field"] == "redis_version"),
            "{info:?}"
        );
        let clients = self.rows("CLIENT LIST").await;
        assert!(
            clients.iter().all(|client| client["id"].is_i64()),
            "{clients:?}"
        );
        let commands = self.rows("COMMAND INFO get").await;
        assert_eq!(commands[0]["name"], "get");
        let wrong = self.one("INVALIDCOMMAND a b").await;
        assert!(
            wrong["error"]
                .as_str()
                .unwrap()
                .starts_with("ERR unknown command"),
            "{wrong}"
        );
        self.rows("FLUSHDB").await;
        self.rows(r#"GEOADD g 13.361389 38.115556 "Palermo""#).await;
        let place = self.one("GEOPOS g Palermo").await;
        assert!(
            place["longitude"]
                .as_str()
                .unwrap()
                .starts_with("13.3613893"),
            "{place}"
        );
        assert!(
            place["latitude"]
                .as_str()
                .unwrap()
                .starts_with("38.1155563"),
            "{place}"
        );
    }

    async fn runs_scripts(&self) {
        let script = "\n# A comment\r\nSET a 1\n  # Another\n  RPUSH l 1 2 3\n\nLRANGE l 0 -1\n";
        self.rows("FLUSHDB").await;
        let options = QueryOptions {
            max_rows: Some(2),
            ..QueryOptions::default()
        };
        let results = self.0.query(script, &options).await.unwrap();
        let commands: Vec<&str> = results
            .iter()
            .map(|result| result.command.as_str())
            .collect();
        assert_eq!(commands, ["SET", "RPUSH", "LRANGE"]);
        assert_eq!((results[2].data.rows.len(), results[2].row_count), (2, 3));
        assert!(self.0.query("", &options).await.unwrap().is_empty());
    }

    async fn lists_objects(&self) {
        let all = NameFilter::default();
        assert_ne!(self.0.version(), "Unknown");
        let databases = self.0.list_databases(&all).await.unwrap();
        assert_eq!((databases.len(), databases[0].as_str()), (16, "0"));
        assert_eq!(
            self.0.list_databases(&NameFilter::name("3")).await.unwrap(),
            ["3"]
        );
        let tables = self.0.list_tables(&all).await.unwrap();
        assert_eq!((tables.len(), tables[0].name.as_str()), (1, "keys"));
        assert_eq!(
            (&tables[0].schema, tables[0].kind),
            (&None, TableKind::Table)
        );
        let views = self.0.list_views(&all).await.unwrap();
        assert_eq!((views.len(), views[0].name.as_str()), (1, "info"));
        assert_eq!(views[0].kind, TableKind::View);
        let table = "keys".into();
        let columns = self.0.list_columns(Some(&table)).await.unwrap();
        let columns: Vec<_> = columns
            .iter()
            .map(|item| (item.name.as_str(), item.generated))
            .collect();
        let expected = [
            ("key", false),
            ("value", false),
            ("type", true),
            ("encoding", true),
            ("ttl", false),
            ("memory", true),
        ];
        assert_eq!(columns, expected);
        let info = self.0.list_columns(Some(&"info".into())).await.unwrap();
        assert!(info.iter().any(|column| column.name == "redis_version"));
        assert!(self.0.list_columns(Some(&"other".into())).await.is_err());
        let keys = self.0.primary_keys(&table).await.unwrap();
        assert_eq!((keys.len(), keys[0].name.as_str()), (1, "key"));
        assert!(self.0.list_schemas(&all).await.unwrap().is_empty());
        assert!(self.0.list_routines(&all).await.unwrap().is_empty());
        assert!(self.0.list_indexes(&table).await.unwrap().is_empty());
        assert!(self.0.list_triggers(&table).await.unwrap().is_empty());
        assert!(self.0.outgoing_keys(&table).await.unwrap().is_empty());
        let features = Features {
            properties: true,
            ..Features::default()
        };
        assert_eq!(self.0.features(), features);
        assert!(matches!(
            self.0.drop_element(&table, Element::Table).await,
            Err(Error::NotSupported)
        ));
        assert!(matches!(
            self.0.truncate(&table).await,
            Err(Error::NotSupported)
        ));
    }

    async fn select(&self, filter: Filter, offset: u64, limit: u64) -> Vec<Json> {
        let query = TableQuery {
            table: "keys".into(),
            filter,
            offset: Some(offset),
            limit: Some(limit),
            ..TableQuery::default()
        };
        plain_rows(&self.0.select(&query).await.unwrap())
    }

    /// The row of one key, without what differs between servers.
    async fn key(&self, key: &str) -> Json {
        let mut rows = self.select(Filter::Sql(key.into()), 0, 10).await;
        assert_eq!(rows.len(), 1, "{key}: {rows:?}");
        let row = rows.remove(0);
        assert!(row["memory"].as_i64().unwrap() > 0, "{row}");
        assert!(row["encoding"].is_string(), "{row}");
        json!([row["type"], row["value"], row["ttl"]])
    }

    async fn reads_keys(&self) {
        self.rows("FLUSHDB").await;
        assert!(self.select(Filter::default(), 0, 10).await.is_empty());
        let script = "
            MSET test:1 value1 test:2 value2 other 3
            RPUSH list a b
            HSET hash f1 v1
            HSET hash f2 v2
            ZADD zset 1 a 2.5 b
            SADD set a
            XADD stream 1-0 a b
            SETEX temporary 100 x";
        self.0
            .query(script, &QueryOptions::default())
            .await
            .unwrap();
        let cases = [
            ("test:1", json!(["string", "value1", -1])),
            ("list", json!(["list", ["a", "b"], -1])),
            ("hash", json!(["hash", {"f1": "v1", "f2": "v2"}, -1])),
            (
                "zset",
                json!(["zset", [{"value": "a", "score": 1}, {"value": "b", "score": 2.5}], -1]),
            ),
            ("set", json!(["set", ["a"], -1])),
            (
                "stream",
                json!(["stream", [{"id": "1-0", "message": {"a": "b"}}], -1]),
            ),
        ];
        for (key, expected) in cases {
            assert_eq!(self.key(key).await, expected);
        }
        assert!(self.key("temporary").await[2].as_i64().unwrap() > 90);

        let condition = Condition {
            column: "key".into(),
            operator: Operator::Equal,
            values: vec!["test:*".into()],
            or: false,
        };
        let filter = Filter::Conditions(vec![condition]);
        assert_eq!(self.select(filter.clone(), 0, 10).await.len(), 2);
        let table = "keys".into();
        assert_eq!(self.0.count(&table, &filter).await.unwrap(), 2);
        assert_eq!(self.0.table_length(&table).await.unwrap(), 9);
        assert_eq!(self.0.table_properties(&table).await.unwrap().size, 9);

        let query = TableQuery {
            table: "keys".into(),
            limit: Some(50),
            columns: vec!["ttl".into(), "key".into()],
            ..TableQuery::default()
        };
        assert_eq!(
            self.0.select_sql(&query).unwrap(),
            "SCAN 0 MATCH * COUNT 50"
        );
        let rows = self.0.select(&query).await.unwrap();
        assert_eq!(
            (rows.fields.len(), rows.fields[1].name.as_str()),
            (2, "key")
        );

        let query = TableQuery {
            table: "info".into(),
            ..TableQuery::default()
        };
        let info = plain_rows(&self.0.select(&query).await.unwrap());
        assert_eq!(info.len(), 1);
        for name in ["redis_version", "os", "tcp_port"] {
            assert!(info[0][name].is_string(), "{name}");
        }
    }

    async fn reads_pages(&self) {
        self.rows("FLUSHDB").await;
        let words: Vec<String> = (0..5000)
            .map(|index| format!("key:{index} {index}"))
            .collect();
        self.rows(&format!("MSET {}", words.join(" "))).await;
        // The order of the keys changes until the server has moved them all to
        // a bigger table, which it does in the background.
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let mut keys = Vec::new();
        for page in 0..6 {
            let rows = self.select(Filter::default(), page * 1000, 1000).await;
            assert_eq!(rows.len(), if page < 5 { 1000 } else { 0 });
            keys.extend(rows.into_iter().map(|row| row["key"].to_string()));
        }
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), 5000);
        self.rows("FLUSHDB").await;
    }

    async fn update(&self, key: &str, column: &str, value: &str) -> Result<Vec<Rows>> {
        let changes = Changes {
            updates: vec![change(key, column, value)],
            ..Changes::default()
        };
        self.0.apply_changes(&changes, None).await
    }

    async fn updates_values(&self) {
        self.rows("FLUSHDB").await;
        let script = "
            SET text old
            SET number 1
            LPUSH list a
            HSET hash a b
            SADD set a
            ZADD zset 1 a
            XADD stream * a b";
        self.0
            .query(script, &QueryOptions::default())
            .await
            .unwrap();
        let cases = [
            ("text", json!("new value")),
            ("text", json!("")),
            ("number", json!("1.0")),
            ("list", json!(["new1", "", "new3"])),
            ("hash", json!({"f1": "", "f2": "v2"})),
            ("set", json!(["one"])),
            (
                "zset",
                json!([{"value": "a", "score": 0}, {"value": "b", "score": 0}, {"value": "c", "score": 1}]),
            ),
            (
                "stream",
                json!([{"id": "1-0", "message": {"a": "b", "c": "d"}}, {"id": "2-0", "message": {"e": "f"}}]),
            ),
        ];
        for (key, value) in cases {
            let text = value.as_str().map_or_else(|| value.to_string(), Into::into);
            let updated = self.update(key, "value", &text).await.unwrap();
            assert_eq!(plain_rows(&updated[0])[0]["value"], value);
            assert_eq!(self.key(key).await[1], value);
        }
        let entries = r#"[{"id": "*", "message": {"a": 1}}, {"id": "", "message": {"b": 2}}]"#;
        self.update("stream", "value", entries).await.unwrap();
        assert_eq!(self.one("XLEN stream").await, 2);
        for (key, empty) in [
            ("list", "[]"),
            ("set", "[]"),
            ("hash", "{}"),
            ("zset", "[]"),
        ] {
            self.update(key, "value", empty).await.unwrap();
            assert_eq!(self.one(&format!("EXISTS {key}")).await, 0, "{key}");
        }
        // A wrong value changes nothing.
        self.rows("RPUSH list a").await;
        assert!(self.update("list", "value", "{}").await.is_err());
        assert_eq!(self.one("LLEN list").await, 1);
    }

    async fn keeps_ttl_of_updated_values(&self) {
        self.rows("FLUSHDB").await;
        for (command, value) in [("SET k a", "b"), ("RPUSH k a", "[1]")] {
            self.rows("DEL k").await;
            self.rows(command).await;
            self.update("k", "ttl", "300").await.unwrap();
            self.update("k", "value", value).await.unwrap();
            let ttl = self.one("TTL k").await.as_i64().unwrap();
            assert!((290..=300).contains(&ttl), "{command}: {ttl}");
        }
        self.update("k", "ttl", "-1").await.unwrap();
        assert_eq!(self.one("TTL k").await, -1);
        assert!(self.update("k", "ttl", "soon").await.is_err());
        assert!(self.update("k", "type", "list").await.is_err());
    }

    async fn renames_keys(&self) {
        self.rows("FLUSHDB").await;
        self.rows("MSET a 1 b 2").await;
        let changes = Changes {
            updates: vec![change("a", "key", "c"), change("a", "value", "3")],
            ..Changes::default()
        };
        let rows = self.0.apply_changes(&changes, None).await.unwrap();
        for rows in &rows {
            let row = &plain_rows(rows)[0];
            assert_eq!((&row["key"], &row["value"]), (&json!("c"), &json!("3")));
        }
        assert_eq!(
            self.rows("MGET a b c").await,
            [json!(null), json!("2"), json!("3")]
        );
        // Another key is not overwritten.
        let error = self.update("c", "key", "b").await.unwrap_err();
        assert_eq!(error.to_string(), "The key b already exists");
        assert_eq!(self.rows("MGET b c").await, ["2", "3"]);
    }

    async fn changes_keys_together(&self) {
        self.rows("FLUSHDB").await;
        self.rows("MSET a 1 b 2").await;
        let new = |key: &str| insert("keys", vec![row([("key", key.into())])]);
        let values = [
            ("list", r#"["", "value", ""]"#, "list"),
            ("hash", r#"{"a": ""}"#, "hash"),
            ("zset", r#"[{"value": "a", "score": 0}]"#, "zset"),
            (
                "stream",
                r#"[{"id": "*", "message": {"a": "b"}}]"#,
                "stream",
            ),
            // Quotes keep text that looks like JSON as text.
            ("json", r#""[1,2,3]""#, "string"),
        ];
        let mut changes = Changes {
            inserts: vec![new("empty")],
            updates: vec![change("a", "value", "updated")],
            deletes: vec![Delete {
                table: "keys".into(),
                keys: vec![("key".into(), "b".into())],
            }],
        };
        for (key, value, _) in values {
            changes.inserts.push(new(key));
            changes.updates.push(change(key, "value", value));
        }
        self.0.apply_changes(&changes, None).await.unwrap();
        let rows = self.rows("MGET a b empty json").await;
        assert_eq!(
            rows,
            [json!("updated"), json!(null), json!(""), json!("[1,2,3]")]
        );
        for (key, _, kind) in values {
            assert_eq!(self.one(&format!("TYPE {key}")).await, kind);
        }
        let again = Changes {
            inserts: vec![new("a")],
            ..Changes::default()
        };
        let error = self.0.apply_changes(&again, None).await.unwrap_err();
        assert_eq!(error.to_string(), "The key a already exists");
        self.0.truncate_all(None).await.unwrap();
        assert_eq!(self.0.table_length(&"keys".into()).await.unwrap(), 0);
    }

    async fn edits_json(&self) {
        self.rows("FLUSHDB").await;
        self.rows(r#"JSON.SET doc . '{"b": [1, 2.50], "a": null}'"#)
            .await;
        assert_eq!(
            self.key("doc").await,
            json!(["ReJSON-RL", {"b": [1, 2.5], "a": null}, -1])
        );
        self.update("doc", "value", r#"{"c": "d"}"#).await.unwrap();
        assert_eq!(self.key("doc").await[1], json!({"c": "d"}));
        assert!(self.update("doc", "value", "{").await.is_err());
        // The value of an unknown type is left out.
        self.rows("VADD vector VALUES 2 1 1 a").await;
        assert_eq!(self.key("vector").await[1], json!(null));
    }

    async fn cancels(&self) {
        self.rows("FLUSHDB").await;
        self.rows("SELECT 4").await;
        let options = QueryOptions::default();
        let start = Instant::now();
        let stop = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            options.cancel.cancel();
        };
        let (result, ()) = tokio::join!(self.0.query("BLPOP none 20", &options), stop);
        assert!(matches!(result, Err(Error::Canceled)));
        let query = self
            .0
            .query("BLPOP none 20", &QueryOptions::default())
            .await_for(200)
            .await;
        assert!(query.is_none());
        // The next connection has the same database.
        let info = self.one("CLIENT LIST").await;
        assert_eq!(info["db"], 4, "{info}");
        assert!(start.elapsed() < Duration::from_secs(5));
        self.rows("SELECT 0").await;
    }

    /// Changes the whole server, so it only runs where no other test does.
    async fn needs_password(&self) {
        self.rows("CONFIG SET requirepass example").await;
        let mut locked = connection(OLD, 0);
        let refused = connect(&locked, &Limits::default()).await;
        locked.password = Some("example".into());
        let opened = connect(&locked, &Limits::default()).await;
        self.rows("AUTH example").await;
        self.rows("CONFIG SET requirepass \"\"").await;
        let error = refused.err().unwrap().to_string();
        assert!(error.contains("Authentication required"), "{error}");
        assert!(opened.is_ok());
    }

    async fn reconnects(&self) {
        self.rows("SET k 1").await;
        let _ = self.0.query("QUIT", &QueryOptions::default()).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(self.one("GET k").await, "1");
        self.0.disconnect().await;
        assert_eq!(self.one("PING").await, "PONG");
    }
}

trait AwaitFor: Future + Sized {
    /// Drops the future if it takes longer.
    async fn await_for(self, milliseconds: u64) -> Option<Self::Output> {
        tokio::time::timeout(Duration::from_millis(milliseconds), self)
            .await
            .ok()
    }
}

impl<F: Future> AwaitFor for F {}

fn change(key: &str, column: &str, value: &str) -> Update {
    Update {
        table: "keys".into(),
        keys: vec![("key".into(), key.into())],
        column: column.into(),
        value: value.into(),
    }
}

async fn run_all(port: u16, name: &str) {
    let suite = open(&connection(port, 0)).await;
    let mut report = Report::default();
    cases!(
        report,
        suite,
        runs_commands,
        runs_other_commands,
        runs_scripts,
        lists_objects,
        reads_keys,
        reads_pages,
        updates_values,
        keeps_ttl_of_updated_values,
        renames_keys,
        changes_keys_together,
        cancels,
        reconnects,
    );
    match port {
        NEW => {
            cases!(report, suite, runs_new_commands, edits_json);
        }
        _ => {
            cases!(report, suite, needs_password);
        }
    }
    report.finish(name);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a server"]
async fn redis() {
    run_all(NEW, "redis").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a server"]
async fn redis5() {
    run_all(OLD, "redis5").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a server"]
async fn read_only() {
    let mut connection = connection(NEW, 5);
    let writer = open(&connection).await;
    writer.rows("FLUSHDB").await;
    writer.rows("MSET a 1 b 2").await;
    writer.rows("RPUSH l 2 1").await;
    connection.read_only = true;
    let reader = open(&connection).await;
    let refused = json!([{"error": "This command is not allowed in Read-Only mode."}]);
    for line in [
        "SET a 2",
        "DEL a",
        "LPUSH l 1",
        "HSET h f v",
        "SADD s m",
        "ZADD z 1 m",
        "FLUSHDB",
        "FLUSHALL",
        "HMSET h f v",
        "MSET a 2",
        "GETDEL a",
        "RENAME a c",
        "SORT l STORE c",
        "JSON.SET j . 1",
        "EVAL \"return redis.call('DEL', 'a')\" 0",
        "CONFIG SET timeout 0",
        "MULTI",
        "BLPOP l 1",
        "INVALIDCOMMAND",
    ] {
        assert_eq!(Json::Array(reader.rows(line).await), refused, "{line}");
        let options = QueryOptions {
            read_only: true,
            ..QueryOptions::default()
        };
        let results = writer.0.query(line, &options).await.unwrap();
        assert_eq!(Json::Array(plain_rows(&results[0].data)), refused, "{line}");
    }
    for line in [
        "GET a",
        "SCAN 0",
        "INFO",
        "TTL a",
        "SORT l",
        "LRANGE l 0 -1",
        "CONFIG GET databases",
        "JSON.GET j",
        "OBJECT ENCODING a",
        "MEMORY USAGE a",
        "DBSIZE",
        "PING",
        "TYPE a",
    ] {
        let rows = reader.rows(line).await;
        assert!(
            rows.first().is_some_and(|row| row.get("error").is_none()),
            "{line}: {rows:?}"
        );
    }
    assert!(matches!(
        reader.update("a", "value", "2").await,
        Err(Error::ReadOnly)
    ));
    assert!(matches!(
        reader.0.truncate_all(None).await,
        Err(Error::ReadOnly)
    ));
    assert_eq!(writer.rows("MGET a b").await, ["1", "2"]);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a server"]
async fn encrypts() {
    let certificate = open(&connection(NEW, 15))
        .await
        .one("GET certificate")
        .await;
    let failed = async |connection: &SavedConnection| {
        connect(connection, &Limits::default())
            .await
            .err()
            .unwrap()
            .to_string()
    };
    let mut connection = connection(TLS, 0);
    let error = failed(&connection).await;
    assert!(error.starts_with("Database Connection Error: "), "{error}");
    connection.ssl = true;
    // Always checked, unless turned off.
    let error = failed(&connection).await;
    assert!(error.contains("certificate"), "{error}");
    connection.ssl_reject_unauthorized = false;
    assert_eq!(open(&connection).await.one("PING").await, "PONG");
    connection.ssl_reject_unauthorized = true;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("ca.pem");
    std::fs::write(&path, certificate.as_str().unwrap()).unwrap();
    connection.ssl_ca_file = path.to_str().map(Into::into);
    assert_eq!(open(&connection).await.one("PING").await, "PONG");
    std::fs::write(&path, include_str!("other-ca.pem")).unwrap();
    let error = failed(&connection).await;
    assert!(error.contains("certificate"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a server"]
async fn reports_connection_errors() {
    let failed = async |connection: &SavedConnection| {
        connect(connection, &Limits::default())
            .await
            .err()
            .unwrap()
            .to_string()
    };
    let mut reader = connection(NEW, 6);
    reader.username = Some("reader".into());
    reader.password = Some("wrong".into());
    let error = failed(&reader).await;
    assert!(error.contains("WRONGPASS"), "{error}");
    reader.password = Some("example".into());
    // This user may not run INFO, CONFIG and COMMAND.
    let reader = open(&reader).await;
    assert_eq!(reader.0.version(), "Unknown");
    assert_eq!(
        reader
            .0
            .list_databases(&NameFilter::default())
            .await
            .unwrap()
            .len(),
        16
    );
    let error = reader.one("SET a 1").await;
    assert!(
        error["error"].as_str().unwrap().starts_with("NOPERM"),
        "{error}"
    );
    let error = failed(&connection(NEW, 200)).await;
    assert!(error.contains("DB index is out of range"), "{error}");
    let mut refused = connection(NEW, 0);
    refused.port = Some(1);
    let error = failed(&refused).await;
    assert!(error.starts_with("Database Connection Error: "), "{error}");
}
