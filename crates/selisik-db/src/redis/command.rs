//! What the user writes: one command on each line, as in `redis-cli`.

/// Commands with subcommands. Their name has two words.
const CONTAINERS: [&str; 15] = [
    "acl", "client", "cluster", "command", "config", "function", "latency", "memory", "module",
    "object", "pubsub", "script", "slowlog", "xgroup", "xinfo",
];

/// Read nothing that belongs to a key, so that the server does not list them as
/// reading.
const SAFE: [&str; 58] = [
    "acl cat",
    "acl getuser",
    "acl list",
    "acl users",
    "acl whoami",
    "auth",
    "client getname",
    "client id",
    "client info",
    "client list",
    "cluster info",
    "cluster keyslot",
    "cluster links",
    "cluster myid",
    "cluster myshardid",
    "cluster nodes",
    "cluster shards",
    "cluster slots",
    "command",
    "command count",
    "command docs",
    "command getkeys",
    "command getkeysandflags",
    "command info",
    "command list",
    "config get",
    "dbsize",
    "echo",
    "function list",
    "hello",
    "info",
    "lastsave",
    "latency doctor",
    "latency history",
    "latency latest",
    "memory doctor",
    "memory stats",
    "memory usage",
    "module list",
    "object encoding",
    "object freq",
    "object idletime",
    "object refcount",
    "ping",
    "pubsub channels",
    "pubsub numpat",
    "pubsub numsub",
    "pubsub shardchannels",
    "pubsub shardnumsub",
    "quit",
    "role",
    "script exists",
    "select",
    "slowlog get",
    "slowlog len",
    "time",
    "wait",
    "xinfo stream",
];

/// The server sends messages after these instead of one reply.
const ENDLESS: [&str; 10] = [
    "client reply",
    "monitor",
    "psubscribe",
    "psync",
    "punsubscribe",
    "ssubscribe",
    "subscribe",
    "sunsubscribe",
    "sync",
    "unsubscribe",
];

#[derive(Debug, PartialEq)]
pub(super) struct Command {
    /// In lower case, with the subcommand.
    pub name: String,
    /// All words, with the name.
    pub words: Vec<Vec<u8>>,
}

impl Command {
    /// `None` if a quote is not closed.
    pub fn parse(line: &str) -> Option<Self> {
        let words = split(line.as_bytes())?;
        let lower = |index| {
            let word: Option<&Vec<u8>> = words.get(index);
            word.map(|word| String::from_utf8_lossy(word).to_lowercase())
        };
        let mut name = lower(0)?;
        if let (true, Some(second)) = (CONTAINERS.contains(&name.as_str()), lower(1)) {
            name = format!("{name} {second}");
        }
        Some(Self { name, words })
    }

    pub fn has(&self, option: &str) -> bool {
        let is_option = |word: &Vec<u8>| word.eq_ignore_ascii_case(option.as_bytes());
        self.words.iter().skip(1).any(is_option)
    }

    pub fn is_endless(&self) -> bool {
        ENDLESS.contains(&self.name.as_str())
    }

    /// Whether it only reads. `None` if only the server can tell.
    pub fn is_read_only(&self) -> Option<bool> {
        match self.name.as_str() {
            name if SAFE.contains(&name) || name.ends_with(" help") => Some(true),
            "xinfo groups" | "xinfo consumers" => Some(true),
            "sort" | "georadius" | "georadiusbymember" => {
                Some(!self.has("store") && !self.has("storedist"))
            }
            _ => None,
        }
    }
}

/// Splits a line into words, with the rules of `redis-cli` for quotes.
fn split(line: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut words = Vec::new();
    let mut rest = line.trim_ascii_start();
    while let Some(&first) = rest.first() {
        let mut word = Vec::new();
        let mut quote = None;
        // A quote can also start in the middle of a word.
        let mut next = Some(first);
        while let Some(byte) = next {
            let mut length = 1;
            match (quote, byte) {
                (None, b'"' | b'\'') => quote = Some(byte),
                (None, byte) if byte.is_ascii_whitespace() => break,
                (Some(open), byte) if byte == open => {
                    rest = &rest[1..];
                    if rest.first().is_some_and(|byte| !byte.is_ascii_whitespace()) {
                        return None;
                    }
                    quote = None;
                    break;
                }
                (Some(b'"'), b'\\') => {
                    let (escaped, used) = escape(&rest[1..])?;
                    word.push(escaped);
                    length += used;
                }
                (Some(b'\''), b'\\') if rest.get(1) == Some(&b'\'') => {
                    word.push(b'\'');
                    length = 2;
                }
                (_, byte) => word.push(byte),
            }
            rest = &rest[length..];
            next = rest.first().copied();
        }
        if quote.is_some() {
            return None;
        }
        words.push(word);
        rest = rest.trim_ascii_start();
    }
    Some(words)
}

/// The byte that an escape stands for, and how many it takes.
fn escape(text: &[u8]) -> Option<(u8, usize)> {
    if let [b'x', high, low, ..] = text {
        let digit = |byte: u8| (byte as char).to_digit(16);
        if let (Some(high), Some(low)) = (digit(*high), digit(*low)) {
            return Some(((high * 16 + low) as u8, 3));
        }
    }
    let byte = match text.first()? {
        b'n' => b'\n',
        b'r' => b'\r',
        b't' => b'\t',
        b'b' => 8,
        b'a' => 7,
        other => *other,
    };
    Some((byte, 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_words() {
        let words = |line: &str| {
            let words = Command::parse(line)?.words;
            Some(
                words
                    .iter()
                    .map(|word| String::from_utf8_lossy(word).into_owned())
                    .collect(),
            )
        };
        let cases: [(&str, Option<Vec<String>>); 8] = [
            ("GET a", Some(vec!["GET".into(), "a".into()])),
            (
                "SET  a \"b c\" ",
                Some(vec!["SET".into(), "a".into(), "b c".into()]),
            ),
            (
                r#"SET a "\"b\"\n\x41""#,
                Some(vec!["SET".into(), "a".into(), "\"b\"\nA".into()]),
            ),
            (
                r"SET a 'it\'s \n'",
                Some(vec!["SET".into(), "a".into(), r"it's \n".into()]),
            ),
            ("SET a ''", Some(vec!["SET".into(), "a".into(), "".into()])),
            ("SET a \"b", None),
            ("SET a \"b\"c", None),
            ("SET ä ö", Some(vec!["SET".into(), "ä".into(), "ö".into()])),
        ];
        for (line, expected) in cases {
            assert_eq!(words(line), expected, "{line}");
        }
        assert_eq!(Command::parse(r#"SET a "\xff""#).unwrap().words[2], [255]);
    }

    #[test]
    fn names_commands() {
        let command = |line| Command::parse(line).unwrap();
        assert_eq!(command("Config GET x").name, "config get");
        assert_eq!(command("GET config").name, "get");
        assert_eq!(command("CONFIG GET x").is_read_only(), Some(true));
        assert_eq!(command("SORT a").is_read_only(), Some(true));
        assert_eq!(command("SORT a STORE b").is_read_only(), Some(false));
        assert_eq!(command("SET a b").is_read_only(), None);
        assert!(command("SUBSCRIBE a").is_endless());
    }
}
