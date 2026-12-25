//! Splits a script into statements and tells what each one does, which is what
//! read-only mode and the editable grid rely on. This is not a full SQL parser.

use crate::sql::Dialect;
use std::collections::HashMap;
use std::ops::Range;

/// What running a statement does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Returns data.
    Listing,
    /// Tells something about the database or a statement.
    Information,
    Modification,
    Transaction,
    /// Not recognized, so it may change data.
    Unknown,
}

impl Kind {
    pub fn is_read_only(self) -> bool {
        matches!(self, Self::Listing | Self::Information)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Statement {
    /// Where it is in the script, in bytes, including the final semicolon.
    pub range: Range<usize>,
    pub text: String,
    pub kind: Kind,
    /// Such as `SELECT` or `CREATE_TABLE`.
    pub command: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    /// A keyword or a name without quotes.
    Word,
    /// A name in quotes.
    Quoted,
    Text,
    Number,
    /// A placeholder, such as `?`, `$1` or `:name`.
    Param,
    Comment,
    /// Anything else, one character each.
    Symbol,
}

#[derive(Clone, Debug)]
pub struct Token<'a> {
    pub kind: TokenKind,
    pub text: &'a str,
    pub start: usize,
}

impl Token<'_> {
    pub fn end(&self) -> usize {
        self.start + self.text.len()
    }

    pub fn is(&self, keyword: &str) -> bool {
        self.kind == TokenKind::Word && self.text.eq_ignore_ascii_case(keyword)
    }

    pub fn is_any(&self, keywords: &[&str]) -> bool {
        keywords.iter().any(|keyword| self.is(keyword))
    }

    pub fn is_symbol(&self, symbol: &str) -> bool {
        self.kind == TokenKind::Symbol && self.text == symbol
    }

    /// The name this token stands for, without quotes.
    pub fn name(&self) -> Option<String> {
        match self.kind {
            TokenKind::Word => Some(self.text.into()),
            TokenKind::Quoted => {
                let quote = &self.text[..1];
                let close = if quote == "[" { "]" } else { quote };
                let inner = self.text[1..].strip_suffix(close)?;
                Some(inner.replace(&close.repeat(2), close))
            }
            _ => None,
        }
    }
}

/// The tokens of a script. Comments and white space are left out.
pub(crate) fn tokens(dialect: Dialect, sql: &str) -> Vec<Token<'_>> {
    let mut tokens = lex(dialect, sql);
    tokens.retain(|token| token.kind != TokenKind::Comment);
    tokens
}

/// The tokens of a script with its comments. White space is left out.
pub fn lex(dialect: Dialect, sql: &str) -> Vec<Token<'_>> {
    let mut tokens: Vec<Token> = Vec::new();
    let mut at = 0;
    while let Some(char) = sql[at..].chars().next() {
        let rest = &sql[at..];
        if char.is_whitespace() {
            at += char.len_utf8();
            continue;
        }
        if let Some(length) = comment(dialect, rest) {
            tokens.push(Token {
                kind: TokenKind::Comment,
                text: &rest[..length],
                start: at,
            });
            at += length;
            continue;
        }
        let escapes = match dialect {
            Dialect::Mysql => true,
            // An `E` right before the quote.
            Dialect::Postgres => tokens
                .last()
                .is_some_and(|token| token.is("e") && token.end() == at),
            Dialect::Sqlite => false,
        };
        let (kind, length) = match char {
            '\'' => (TokenKind::Text, quoted(rest, '\'', escapes)),
            '"' if dialect == Dialect::Mysql => (TokenKind::Text, quoted(rest, '"', true)),
            '"' => (TokenKind::Quoted, quoted(rest, '"', false)),
            '`' if dialect != Dialect::Postgres => (TokenKind::Quoted, quoted(rest, '`', false)),
            '[' if dialect == Dialect::Sqlite => (
                TokenKind::Quoted,
                rest.find(']').map_or(rest.len(), |end| end + 1),
            ),
            '$' if dialect == Dialect::Postgres && dollar_quoted(rest).is_some() => {
                (TokenKind::Text, dollar_quoted(rest).unwrap_or(1))
            }
            // PostgreSQL's `value::type`.
            ':' if rest.starts_with("::") => (TokenKind::Symbol, 2),
            '?' | '$' | ':' | '@' => {
                let name = word(&rest[1..]);
                match (char, name) {
                    ('?', length) => (TokenKind::Param, 1 + length),
                    (_, 0) => (TokenKind::Symbol, 1),
                    (_, length) => (TokenKind::Param, 1 + length),
                }
            }
            _ if char.is_ascii_digit() => (TokenKind::Number, number(rest)),
            _ if is_word(char) => (TokenKind::Word, word(rest)),
            _ => (TokenKind::Symbol, char.len_utf8()),
        };
        tokens.push(Token {
            kind,
            text: &rest[..length],
            start: at,
        });
        at += length;
    }
    tokens
}

fn is_word(char: char) -> bool {
    char.is_alphanumeric() || char == '_'
}

fn word(text: &str) -> usize {
    // `$` can be inside a name, but not start it.
    text.find(|char| !is_word(char) && char != '$')
        .unwrap_or(text.len())
}

fn number(text: &str) -> usize {
    text.find(|char: char| !char.is_ascii_alphanumeric() && char != '.')
        .unwrap_or(text.len())
}

/// The length of the comment the text starts with.
fn comment(dialect: Dialect, text: &str) -> Option<usize> {
    let line = || text.find('\n').unwrap_or(text.len());
    if let Some(rest) = text.strip_prefix("--") {
        // In MySQL `5--3` is a subtraction.
        let starts = dialect != Dialect::Mysql
            || rest.chars().next().is_none_or(|char| char.is_whitespace());
        return starts.then(line);
    }
    if dialect == Dialect::Mysql {
        if text.starts_with('#') {
            return Some(line());
        }
        // MySQL runs what is inside `/*! */`, so only the marks are skipped.
        if let Some(rest) = text.strip_prefix("/*!") {
            let version = rest.find(|char: char| !char.is_ascii_digit());
            return Some(3 + version.unwrap_or(rest.len()));
        }
        if text.starts_with("*/") {
            return Some(2);
        }
    }
    let mut rest = text.strip_prefix("/*")?;
    let mut depth = 1;
    while depth > 0 {
        let Some(at) = rest.find(['/', '*']) else {
            return Some(text.len());
        };
        rest = &rest[at..];
        if rest.starts_with("*/") {
            depth -= 1;
            rest = &rest[2..];
        } else if rest.starts_with("/*") && dialect == Dialect::Postgres {
            depth += 1;
            rest = &rest[2..];
        } else {
            rest = &rest[1..];
        }
    }
    Some(text.len() - rest.len())
}

fn quoted(text: &str, quote: char, escapes: bool) -> usize {
    let mut chars = text.char_indices().skip(1).peekable();
    while let Some((at, char)) = chars.next() {
        if escapes && char == '\\' {
            chars.next();
        } else if char == quote {
            if chars.peek().is_some_and(|(_, next)| *next == quote) {
                chars.next();
            } else {
                return at + 1;
            }
        }
    }
    text.len()
}

/// The length of a `$tag$…$tag$` text.
fn dollar_quoted(text: &str) -> Option<usize> {
    let tag_end = 1 + text[1..].find(|char| !is_word(char))?;
    if !text[tag_end..].starts_with('$')
        || text[1..].starts_with(|char: char| char.is_ascii_digit())
    {
        return None;
    }
    let tag = &text[..=tag_end];
    let body = &text[tag.len()..];
    Some(
        body.find(tag)
            .map_or(text.len(), |end| tag.len() + end + tag.len()),
    )
}

pub fn split(dialect: Dialect, sql: &str) -> Vec<Statement> {
    let tokens = tokens(dialect, sql);
    let mut statements = Vec::new();
    let mut first = 0;
    let mut blocks = Blocks::default();
    for (index, token) in tokens.iter().enumerate() {
        if index == first {
            blocks = Blocks::new(dialect, &tokens[first..]);
        }
        blocks.add(&tokens, index);
        let last = index + 1 == tokens.len();
        if token.is_symbol(";") && blocks.depth == 0 || last {
            let body = &tokens[first..=index];
            first = index + 1;
            if body.iter().all(|token| token.is_symbol(";")) {
                continue;
            }
            let range = body[0].start..token.end();
            let (command, kind) = identify(body);
            statements.push(Statement {
                text: sql[range.clone()].into(),
                range,
                kind,
                command,
            });
        }
    }
    statements
}

/// Follows `BEGIN … END` in the body of a routine or trigger, where a
/// semicolon does not end the statement.
#[derive(Default)]
struct Blocks {
    has_body: bool,
    mysql: bool,
    depth: usize,
}

impl Blocks {
    fn new(dialect: Dialect, statement: &[Token]) -> Self {
        let creates = statement[0].is("CREATE");
        let body = ["TRIGGER", "FUNCTION", "PROCEDURE", "EVENT"];
        Self {
            // Between `CREATE` and the type there can be options such as
            // `OR REPLACE`, `TEMP` or `DEFINER = 'name'@'host'`.
            has_body: creates
                && statement
                    .iter()
                    .take(12)
                    .take_while(|token| !token.is_symbol(";") && !token.is_symbol("("))
                    .any(|token| token.is_any(&body)),
            mysql: dialect == Dialect::Mysql,
            depth: 0,
        }
    }

    fn add(&mut self, tokens: &[Token], index: usize) {
        if !self.has_body {
            return;
        }
        let token = &tokens[index];
        let previous = index.checked_sub(1).map(|index| &tokens[index]);
        if previous.is_some_and(|token| token.is("END")) {
            // The second word of `END IF`.
            if token.is_any(&["IF", "CASE", "LOOP", "WHILE", "REPEAT"]) {
                return;
            }
        }
        if token.is("END") {
            self.depth = self.depth.saturating_sub(1);
        } else if token.is_any(&["BEGIN", "CASE"]) {
            self.depth += 1;
        } else if self.mysql && token.is_any(&["IF", "LOOP", "WHILE", "REPEAT"]) {
            // These are also functions, but only a block starts a statement.
            let starts_statement = previous.is_some_and(|token| {
                token.is_symbol(";")
                    || token.is_symbol(":")
                    || token.is_any(&["BEGIN", "THEN", "ELSE", "DO", "LOOP", "REPEAT"])
            });
            if starts_statement {
                self.depth += 1;
            }
        }
    }
}

const WRITES: &[&str] = &["INSERT", "UPDATE", "DELETE", "MERGE", "REPLACE"];

fn identify(statement: &[Token]) -> (String, Kind) {
    let words = statement
        .iter()
        .filter(|token| token.kind == TokenKind::Word)
        .collect::<Vec<_>>();
    let first = words
        .first()
        .map(|token| token.text.to_ascii_uppercase())
        .unwrap_or_default();
    let second = words
        .get(1)
        .map(|token| token.text.to_ascii_uppercase())
        .unwrap_or_default();
    // A write inside a query, as in `WITH x AS (DELETE …) SELECT …`.
    let writes_inside = || {
        statement
            .windows(2)
            .any(|pair| pair[0].is_symbol("(") && pair[1].is_any(WRITES))
    };
    let main = match first.as_str() {
        "WITH" => match main_of_with(statement) {
            Some(main) if writes_inside() && main == "SELECT" => {
                return (main, Kind::Modification);
            }
            Some(main) => main,
            None => first,
        },
        // A query in parentheses.
        _ if statement[0].is_symbol("(") => match first.as_str() {
            "SELECT" | "WITH" | "VALUES" => first,
            _ => "UNKNOWN".into(),
        },
        _ => first,
    };
    let kind = match main.as_str() {
        "SELECT" if selects_into(statement) => {
            return ("SELECT_INTO".into(), Kind::Modification);
        }
        "SELECT" | "VALUES" | "TABLE" | "SHOW" => Kind::Listing,
        "EXPLAIN" | "DESCRIBE" | "DESC" => {
            // `EXPLAIN ANALYZE` runs the statement.
            let runs = words
                .iter()
                .take(8)
                .any(|word| word.is_any(&["ANALYZE", "ANALYSE"]));
            let writes = words
                .iter()
                .any(|word| word.is_any(WRITES) || word.is_any(&["CREATE", "INTO"]));
            if runs && writes {
                Kind::Modification
            } else {
                Kind::Information
            }
        }
        "USE" => Kind::Information,
        "BEGIN" | "COMMIT" | "ROLLBACK" | "START" | "SAVEPOINT" | "RELEASE" => Kind::Transaction,
        "INSERT" | "UPDATE" | "DELETE" | "REPLACE" | "MERGE" | "TRUNCATE" | "CREATE" | "DROP"
        | "ALTER" | "CALL" | "GRANT" | "REVOKE" | "COPY" | "COMMENT" | "RENAME" => {
            Kind::Modification
        }
        _ => Kind::Unknown,
    };
    let command = match main.as_str() {
        "BEGIN" | "START" => "BEGIN_TRANSACTION".into(),
        "CREATE" | "DROP" | "ALTER" => {
            let object = words
                .iter()
                .skip(1)
                .map(|word| word.text.to_ascii_uppercase());
            let object = object.take(12).find(|word| {
                [
                    "TABLE",
                    "VIEW",
                    "INDEX",
                    "TRIGGER",
                    "FUNCTION",
                    "PROCEDURE",
                    "SCHEMA",
                    "DATABASE",
                    "TYPE",
                    "SEQUENCE",
                    "EXTENSION",
                    "ROLE",
                    "USER",
                    "EVENT",
                ]
                .contains(&word.as_str())
            });
            object.map_or(main.clone(), |object| format!("{main}_{object}"))
        }
        "SHOW" if !second.is_empty() => format!("{main}_{second}"),
        _ => main,
    };
    (command, kind)
}

/// The command after the parts of a `WITH`.
fn main_of_with(statement: &[Token]) -> Option<String> {
    let mut depth = 0;
    for token in statement {
        if token.is_symbol("(") {
            depth += 1;
        } else if token.is_symbol(")") {
            depth -= 1;
        } else if depth == 0 && (token.is_any(WRITES) || token.is_any(&["SELECT", "VALUES"])) {
            return Some(token.text.to_ascii_uppercase());
        }
    }
    None
}

fn selects_into(statement: &[Token]) -> bool {
    let mut depth = 0;
    statement.iter().any(|token| {
        if token.is_symbol("(") {
            depth += 1;
        } else if token.is_symbol(")") {
            depth -= 1;
        }
        depth == 0 && token.is("INTO")
    })
}

/// Which placeholders the user is asked for, by the character they start with.
#[derive(Clone, Debug, Default)]
pub struct ParamTypes {
    /// `?`
    pub positional: bool,
    /// Such as `$` for `$1`.
    pub numbered: Vec<char>,
    /// Such as `:` for `:name`.
    pub named: Vec<char>,
}

/// The placeholders of a script. Those with a name are listed once.
pub fn find_params(dialect: Dialect, sql: &str, types: &ParamTypes) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for token in tokens(dialect, sql) {
        if token.kind != TokenKind::Param {
            continue;
        }
        let mut name = token.text.chars();
        let mark = name.next().unwrap_or_default();
        let name = name.as_str();
        let wanted = match name {
            "" => types.positional,
            _ if name.chars().all(|char| char.is_ascii_digit()) => types.numbered.contains(&mark),
            _ => types.named.contains(&mark),
        };
        if wanted && (name.is_empty() || !found.iter().any(|known| known == token.text)) {
            found.push(token.text.into());
        }
    }
    found
}

/// Values for the placeholders of a script, as SQL.
pub enum Params<'a> {
    /// For `?`, in order.
    Positional(&'a [&'a str]),
    /// For names with their mark, such as `:id` or `$1`.
    Named(HashMap<&'a str, &'a str>),
}

/// Puts the values in place of the placeholders. A placeholder without a value
/// stays as it is.
pub fn replace_params(dialect: Dialect, sql: &str, params: &Params) -> String {
    let mut result = String::with_capacity(sql.len());
    let mut copied = 0;
    let mut position = 0;
    for token in tokens(dialect, sql) {
        if token.kind != TokenKind::Param {
            continue;
        }
        let value = match params {
            Params::Positional(values) if token.text == "?" => {
                position += 1;
                values.get(position - 1)
            }
            Params::Positional(_) => None,
            Params::Named(values) => values.get(token.text),
        };
        if let Some(value) = value {
            result.push_str(&sql[copied..token.start]);
            result.push_str(value);
            copied = token.end();
        }
    }
    result.push_str(&sql[copied..]);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use Dialect::{Mysql, Postgres, Sqlite};

    fn texts(dialect: Dialect, sql: &str) -> Vec<String> {
        let statements = split(dialect, sql);
        statements
            .into_iter()
            .map(|statement| statement.text)
            .collect()
    }

    fn kind(dialect: Dialect, sql: &str) -> Kind {
        let statements = split(dialect, sql);
        assert_eq!(statements.len(), 1, "{sql}");
        statements[0].kind
    }

    #[test]
    fn splits_a_script() {
        assert_eq!(
            texts(
                Postgres,
                "-- a; b\nselect 1; ; select ';' /* ; */, \"a;b\"  "
            ),
            ["select 1;", "select ';' /* ; */, \"a;b\""]
        );
        assert!(split(Postgres, " ;; -- nothing\n").is_empty());
        assert_eq!(texts(Postgres, "select E'\\';'; select 2").len(), 2);
        assert_eq!(texts(Sqlite, "select '\\'; select 2").len(), 2);
        assert_eq!(
            texts(Mysql, "select '\\';'; select \";\" # ;\n; select 5--3").len(),
            3
        );
        assert_eq!(texts(Sqlite, "select [a;b]; select `a;b`").len(), 2);
        assert_eq!(
            texts(Postgres, "select /* /* ; */ ; */ 1; select 2").len(),
            2
        );
    }

    #[test]
    fn keeps_a_routine_in_one_piece() {
        let function = "CREATE FUNCTION f() RETURNS int AS $body$ BEGIN; RETURN 1; END $body$ LANGUAGE plpgsql;";
        assert_eq!(
            texts(Postgres, &format!("{function} select 1")),
            [function, "select 1"]
        );
        let trigger = "CREATE TEMP TRIGGER t AFTER INSERT ON x BEGIN \
            UPDATE x SET a = CASE WHEN 1 THEN 2 ELSE 3 END; DELETE FROM y; END;";
        assert_eq!(
            texts(Sqlite, &format!("{trigger} select 1")),
            [trigger, "select 1"]
        );
        let procedure = "CREATE DEFINER = 'a'@'%' PROCEDURE p(x INT) BEGIN \
            IF x > IF(1, 2, 3) THEN SELECT 1; ELSEIF x THEN SELECT 2; END IF; \
            l: LOOP LEAVE l; END LOOP l; WHILE x < 1 DO SET x = 1; END WHILE; \
            CASE x WHEN 1 THEN SELECT REPEAT('a', 2); END CASE; END;";
        assert_eq!(
            texts(Mysql, &format!("{procedure} select 1")),
            [procedure, "select 1"]
        );
        assert_eq!(
            texts(Mysql, "CREATE PROCEDURE p() SELECT 1; select 1").len(),
            2
        );
        assert_eq!(
            texts(Sqlite, "BEGIN; insert into a values (1); COMMIT").len(),
            3
        );
    }

    #[test]
    fn tells_reads_from_writes() {
        for sql in [
            "select 1",
            "(select 1) union (select 2)",
            "with a as (select 1) select * from a",
            "explain select 1",
            "explain delete from a",
            "values (1)",
        ] {
            assert!(kind(Postgres, sql).is_read_only(), "{sql}");
        }
        for sql in [
            "delete from a",
            "with a as (select 1) delete from b",
            "with a as (delete from b returning *) select * from a",
            "explain analyze delete from a",
            "explain (analyze, verbose) update a set b = 1",
            "select * into b from a",
            "begin",
            "do $$ begin end $$",
            "vacuum",
            "refresh materialized view a",
        ] {
            assert!(!kind(Postgres, sql).is_read_only(), "{sql}");
        }
        assert!(!kind(Mysql, "/*!50000 delete from a */").is_read_only());
        assert!(kind(Mysql, "show tables").is_read_only());
        assert!(!kind(Sqlite, "pragma journal_mode = wal").is_read_only());
    }

    #[test]
    fn names_the_command() {
        let command = |sql| split(Postgres, sql).remove(0).command;
        assert_eq!(command("select 1"), "SELECT");
        assert_eq!(command("create temp table a (b int)"), "CREATE_TABLE");
        assert_eq!(command("create unique index a on b (c)"), "CREATE_INDEX");
        assert_eq!(command("alter table a drop column view"), "ALTER_TABLE");
        assert_eq!(
            command("with a as (select 1) insert into b select 1"),
            "INSERT"
        );
    }

    #[test]
    fn finds_params() {
        let types = ParamTypes {
            positional: true,
            numbered: vec!['$'],
            named: vec![':'],
        };
        let sql = "select ?, ?, $1, $1, :a, @b, '?', x::int, :a -- ?";
        assert_eq!(find_params(Postgres, sql, &types), ["?", "?", "$1", ":a"]);
        assert!(find_params(Postgres, "select ?, :a", &ParamTypes::default()).is_empty());
    }

    #[test]
    fn replaces_params() {
        let sql = "select '?', a::text from t where a = ? and b = ?";
        assert_eq!(
            replace_params(Postgres, sql, &Params::Positional(&["1", "'x'"])),
            "select '?', a::text from t where a = 1 and b = 'x'"
        );
        let named = Params::Named([(":a", "1"), ("$1", "2")].into());
        assert_eq!(
            replace_params(Postgres, "select :a, $1, :b, :a", &named),
            "select 1, 2, :b, 1"
        );
    }
}
