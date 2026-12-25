//! Formats SQL: each clause on a line of its own, and what belongs to it
//! indented below. The text stays as it was if formatting would change what it
//! says.

use crate::sql::Dialect;
use crate::statement::{self, Token, TokenKind};
use crate::words::{self, FUNCTIONS, KEYWORDS, TYPES};
use serde_json::{Value as Json, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Case {
    #[default]
    Preserve,
    Upper,
    Lower,
}

impl Case {
    pub const ALL: [Self; 3] = [Self::Preserve, Self::Upper, Self::Lower];

    /// How it is stored.
    pub fn id(self) -> &'static str {
        match self {
            Self::Preserve => "preserve",
            Self::Upper => "upper",
            Self::Lower => "lower",
        }
    }

    fn apply(self, text: &str) -> String {
        match self {
            Self::Preserve => text.into(),
            Self::Upper => text.to_uppercase(),
            Self::Lower => text.to_lowercase(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub tab_width: usize,
    pub use_tabs: bool,
    pub keyword_case: Case,
    pub type_case: Case,
    pub function_case: Case,
    /// `AND` and `OR` start a line instead of ending it.
    pub operator_first: bool,
    /// How long an expression in parentheses can be on one line.
    pub expression_width: usize,
    /// Empty lines.
    pub lines_between: usize,
    /// No spaces around operators.
    pub dense_operators: bool,
    pub newline_before_semicolon: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            tab_width: 2,
            use_tabs: false,
            keyword_case: Case::Preserve,
            type_case: Case::Preserve,
            function_case: Case::Preserve,
            operator_first: true,
            expression_width: 50,
            lines_between: 1,
            dense_operators: false,
            newline_before_semicolon: false,
        }
    }
}

impl Options {
    /// Reads a stored preset. What is missing has the default value.
    pub fn from_json(json: &Json) -> Self {
        let default = Self::default();
        let number = |name: &str, default: usize, max: u64| {
            let value = json[name].as_u64();
            value.map_or(default, |value| value.min(max) as usize)
        };
        let case = |name: &str| {
            let id = json[name].as_str().unwrap_or_default();
            let case = Case::ALL.into_iter().find(|case| case.id() == id);
            case.unwrap_or_default()
        };
        let on = |name: &str| json[name].as_bool().unwrap_or(false);
        Self {
            tab_width: number("tabWidth", default.tab_width, 20),
            use_tabs: on("useTabs"),
            keyword_case: case("keywordCase"),
            type_case: case("dataTypeCase"),
            function_case: case("functionCase"),
            operator_first: json["logicalOperatorNewline"] != "after",
            expression_width: number("expressionWidth", default.expression_width, 1000),
            lines_between: number("linesBetweenQueries", default.lines_between, 20),
            dense_operators: on("denseOperators"),
            newline_before_semicolon: on("newlineBeforeSemicolon"),
        }
    }

    pub fn to_json(&self) -> Json {
        json!({
            "tabWidth": self.tab_width,
            "useTabs": self.use_tabs,
            "keywordCase": self.keyword_case.id(),
            "dataTypeCase": self.type_case.id(),
            "functionCase": self.function_case.id(),
            "logicalOperatorNewline": if self.operator_first { "before" } else { "after" },
            "expressionWidth": self.expression_width,
            "linesBetweenQueries": self.lines_between,
            "denseOperators": self.dense_operators,
            "newlineBeforeSemicolon": self.newline_before_semicolon,
        })
    }
}

pub fn format(dialect: Dialect, sql: &str, options: &Options) -> String {
    let result = format_script(dialect, sql, options);
    match says_the_same(dialect, sql, &result) {
        true => result,
        false => sql.into(),
    }
}

/// Only white space and the case of words may differ.
fn says_the_same(dialect: Dialect, before: &str, after: &str) -> bool {
    let (old, new) = (
        statement::lex(dialect, before),
        statement::lex(dialect, after),
    );
    let touching = |tokens: &[Token], index: usize| {
        let next = tokens.get(index + 1);
        next.is_some_and(|next| {
            next.start == tokens[index].end() && is_operator(&tokens[index]) && is_operator(next)
        })
    };
    let same = |index: usize| {
        let (a, b) = (&old[index], &new[index]);
        let text = match a.kind {
            TokenKind::Word => a.text.eq_ignore_ascii_case(b.text),
            // The end of a line is not a part of it.
            TokenKind::Comment => a.text.trim_end() == b.text.trim_end(),
            _ => a.text == b.text,
        };
        // Two operators must not become one.
        a.kind == b.kind && text && (touching(&old, index) || !touching(&new, index))
    };
    old.len() == new.len() && (0..old.len()).all(same)
}

fn format_script(dialect: Dialect, sql: &str, options: &Options) -> String {
    let tokens = statement::lex(dialect, sql);
    let mut rest = tokens.as_slice();
    let mut parts: Vec<String> = Vec::new();
    let mut ends: Vec<usize> = statement::split(dialect, sql)
        .iter()
        .map(|statement| statement.range.end)
        .collect();
    ends.push(sql.len());
    for end in ends {
        let count = rest.partition_point(|token| token.start < end);
        let (mut own, after) = rest.split_at(count);
        rest = after;
        // What follows a statement on its line belongs to it.
        if let (Some(first), Some(last)) = (own.first(), parts.last_mut())
            && first.kind == TokenKind::Comment
        {
            let before = &sql[..first.start];
            let gap = &before[before.trim_end().len()..];
            if !gap.contains('\n') {
                last.push(' ');
                last.push_str(first.text);
                own = &own[1..];
            }
        }
        let (Some(first), Some(last)) = (own.first(), own.last()) else {
            continue;
        };
        if has_body(own) {
            parts.push(sql[first.start..last.end()].into());
            continue;
        }
        let mut writer = Writer::new(sql, options);
        writer.sequence(&nodes(&mut own.iter().peekable(), None), 0);
        parts.push(writer.text.trim_end().into());
    }
    parts.join(&"\n".repeat(options.lines_between + 1))
}

/// A routine or trigger, whose body is a program.
fn has_body(tokens: &[Token]) -> bool {
    let mut words = tokens.iter().filter(|token| token.kind == TokenKind::Word);
    words.next().is_some_and(|token| token.is("CREATE"))
        && words
            .take(12)
            .any(|token| token.is_any(&["FUNCTION", "PROCEDURE", "TRIGGER", "EVENT"]))
}

enum Node<'a> {
    Token(&'a Token<'a>),
    /// With the opening token, and the closing one if there is one.
    Group(&'a Token<'a>, Vec<Node<'a>>, Option<&'a Token<'a>>),
    /// From `CASE` to `END`.
    Case(&'a Token<'a>, Vec<Node<'a>>, Option<&'a Token<'a>>),
}

impl<'a> Node<'a> {
    fn first(&self) -> &'a Token<'a> {
        match self {
            Self::Token(token) | Self::Group(token, ..) | Self::Case(token, ..) => token,
        }
    }

    fn word(&self) -> Option<&'a Token<'a>> {
        match self {
            Self::Token(token) if token.kind == TokenKind::Word => Some(token),
            _ => None,
        }
    }

    fn is(&self, word: &str) -> bool {
        self.word().is_some_and(|token| token.is(word))
    }
}

type Tokens<'a> = std::iter::Peekable<std::slice::Iter<'a, Token<'a>>>;

/// The nodes up to the token that ends them, which stays.
fn nodes<'a>(tokens: &mut Tokens<'a>, end: Option<&str>) -> Vec<Node<'a>> {
    let mut found = Vec::new();
    let ends = |token: &Token| {
        end.is_some_and(|end| token.is_symbol(end) || end == "END" && token.is(end))
    };
    while let Some(token) = tokens.next_if(|token| !ends(token)) {
        if token.is_symbol("(") || token.is_symbol("[") {
            let close = if token.text == "(" { ")" } else { "]" };
            let inner = nodes(tokens, Some(close));
            found.push(Node::Group(token, inner, tokens.next()));
        } else if token.is("CASE") {
            let inner = nodes(tokens, Some("END"));
            found.push(Node::Case(token, inner, tokens.next()));
        } else {
            found.push(Node::Token(token));
        }
    }
    found
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phrase {
    /// Its content is indented on the next lines.
    Clause,
    /// Its content follows on the same line.
    Line,
    /// Between two queries.
    Between,
    Join,
}

/// The first that fits is used, so longer ones come first.
const PHRASES: &[(&str, Phrase)] = &[
    ("SELECT DISTINCT", Phrase::Clause),
    ("SELECT ALL", Phrase::Clause),
    ("SELECT", Phrase::Clause),
    ("WITH RECURSIVE", Phrase::Clause),
    ("WITH", Phrase::Clause),
    ("FROM", Phrase::Clause),
    ("WHERE", Phrase::Clause),
    ("GROUP BY", Phrase::Clause),
    ("HAVING", Phrase::Clause),
    ("WINDOW", Phrase::Clause),
    ("ORDER BY", Phrase::Clause),
    ("LIMIT", Phrase::Clause),
    ("OFFSET", Phrase::Clause),
    ("INSERT INTO", Phrase::Clause),
    ("REPLACE INTO", Phrase::Clause),
    ("VALUES", Phrase::Clause),
    ("SET", Phrase::Clause),
    ("RETURNING", Phrase::Clause),
    ("DELETE FROM", Phrase::Line),
    ("UPDATE", Phrase::Line),
    ("ON CONFLICT", Phrase::Line),
    ("ON DUPLICATE KEY UPDATE", Phrase::Clause),
    ("FOR UPDATE", Phrase::Line),
    ("FOR SHARE", Phrase::Line),
    ("FETCH FIRST", Phrase::Line),
    ("FETCH NEXT", Phrase::Line),
    ("UNION ALL", Phrase::Between),
    ("UNION DISTINCT", Phrase::Between),
    ("UNION", Phrase::Between),
    ("INTERSECT ALL", Phrase::Between),
    ("INTERSECT", Phrase::Between),
    ("EXCEPT ALL", Phrase::Between),
    ("EXCEPT", Phrase::Between),
    ("JOIN", Phrase::Join),
    ("STRAIGHT_JOIN", Phrase::Join),
    ("INNER JOIN", Phrase::Join),
    ("CROSS JOIN", Phrase::Join),
    ("LEFT JOIN", Phrase::Join),
    ("LEFT OUTER JOIN", Phrase::Join),
    ("RIGHT JOIN", Phrase::Join),
    ("RIGHT OUTER JOIN", Phrase::Join),
    ("FULL JOIN", Phrase::Join),
    ("FULL OUTER JOIN", Phrase::Join),
    ("NATURAL JOIN", Phrase::Join),
    ("NATURAL INNER JOIN", Phrase::Join),
    ("NATURAL LEFT JOIN", Phrase::Join),
    ("NATURAL RIGHT JOIN", Phrase::Join),
];

/// What a query can start with. Clauses mean nothing in other statements.
const QUERIES: &[&str] = &[
    "SELECT", "WITH", "VALUES", "INSERT", "REPLACE", "UPDATE", "DELETE", "MERGE",
];

/// The phrase that nodes start with, and how many words it has.
fn phrase(nodes: &[Node], before: Option<&Token>) -> Option<(Phrase, usize)> {
    let first = nodes[0].word()?;
    // The name of a column, or a part of another phrase.
    let part = before.is_some_and(|token| {
        token.is_symbol(".")
            || token.is_any(&["AS"])
            || first.is("FROM") && token.is("DISTINCT")
            || first.is("UPDATE") && token.is_any(&["FOR", "DO", "ON", "KEY", "NO"])
    });
    if part {
        return None;
    }
    let fits = |(words, _): &&(&str, Phrase)| {
        let mut nodes = nodes.iter();
        words
            .split(' ')
            .all(|word| nodes.next().is_some_and(|node| node.is(word)))
    };
    let (words, phrase) = PHRASES.iter().find(fits)?;
    Some((*phrase, words.split(' ').count()))
}

fn is_operator(token: &Token) -> bool {
    let symbols = "<>=!+-*/%|&^~#";
    token.kind == TokenKind::Symbol && token.text.chars().all(|char| symbols.contains(char))
}

/// Operators of more than one character, which stay in one piece.
const OPERATORS: &[&str] = &[
    "<=>", "->>", "#>>", "<->", "!~~*", "!~~", "~~*", "!~*", "||/", "->", "#>", "#-", "||", "<=",
    ">=", "<>", "!=", "==", "<<", ">>", "~~", "~*", "!~", "&&", "|/", "=>", "&<", "&>", "*=", "+=",
    "-=", "/=", "%=",
];

struct Writer<'a> {
    source: &'a str,
    options: &'a Options,
    text: String,
    /// The token that was written last.
    last: Option<&'a Token<'a>>,
    /// The next token starts a line with this indentation.
    line: Option<usize>,
    /// The next token follows without a space.
    glue: bool,
    /// How much of the source belongs to an operator that was started.
    operator_end: usize,
    /// Everything on one line, up to this length.
    limit: Option<usize>,
    /// Whether what is written does not fit into one line.
    too_long: bool,
}

impl<'a> Writer<'a> {
    fn new(source: &'a str, options: &'a Options) -> Self {
        Self {
            source,
            options,
            text: String::new(),
            last: None,
            line: None,
            glue: false,
            operator_end: 0,
            limit: None,
            too_long: false,
        }
    }

    fn new_line(&mut self, indent: usize) {
        self.line = Some(indent);
        self.too_long = true;
    }

    fn cased(&self, token: &Token, called: bool) -> String {
        if token.kind != TokenKind::Word || self.last.is_some_and(|last| last.is_symbol(".")) {
            return token.text.into();
        }
        let case = if called && words::has(FUNCTIONS, token.text) {
            self.options.function_case
        } else if words::has(TYPES, token.text) {
            self.options.type_case
        } else if words::has(KEYWORDS, token.text) {
            self.options.keyword_case
        } else {
            Case::Preserve
        };
        case.apply(token.text)
    }

    fn touches(&self, token: &Token) -> bool {
        self.last.is_some_and(|last| last.end() == token.start)
    }

    fn needs_space(&self, token: &Token) -> bool {
        let Some(last) = self.last else {
            return false;
        };
        let is =
            |token: &Token, symbols: &[&str]| symbols.iter().any(|symbol| token.is_symbol(symbol));
        if token.start < self.operator_end {
            return false;
        }
        // Would start a comment.
        if last.is_symbol("-") && token.is_symbol("-") {
            return true;
        }
        if self.glue
            || is(token, &[",", ";", ".", "::", ")", "]"])
            || is(last, &["(", "[", ".", "::"])
        {
            return false;
        }
        if is_operator(token) || is_operator(last) {
            let all = last.is_symbol("*") || token.is_symbol("*");
            return !self.options.dense_operators
                || all
                || words::has(KEYWORDS, last.text)
                || words::has(KEYWORDS, token.text);
        }
        let as_written = |token: &Token| {
            token.kind == TokenKind::Symbol && !is(token, &["(", ")", "[", "]", ",", ";"])
        };
        if token.is_symbol("[") || token.kind == TokenKind::Text && last.kind == TokenKind::Word {
            // `ARRAY[1]` and `E'\n'`
            return !self.touches(token);
        }
        if token.is_symbol("(") {
            // The arguments of a function.
            let called = last.kind == TokenKind::Quoted
                || last.kind == TokenKind::Word
                    && (!words::has(KEYWORDS, last.text) || words::has(FUNCTIONS, last.text));
            return !(called && self.touches(token));
        }
        !((as_written(token) || as_written(last)) && self.touches(token))
    }

    fn token(&mut self, token: &'a Token<'a>, called: bool) {
        let text = self.cased(token, called);
        if let Some(indent) = self.line.take() {
            if !self.text.is_empty() {
                self.text.truncate(self.text.trim_end().len());
                self.text.push('\n');
            }
            match self.options.use_tabs {
                true => self.text.extend(std::iter::repeat_n('\t', indent)),
                false => {
                    let spaces = indent * self.options.tab_width;
                    self.text.extend(std::iter::repeat_n(' ', spaces));
                }
            }
        } else if self.needs_space(token) {
            self.text.push(' ');
        }
        self.glue = false;
        if is_operator(token) && token.start >= self.operator_end {
            let rest = &self.source[token.start..];
            let known = OPERATORS.iter().find(|known| rest.starts_with(**known));
            self.operator_end = token.start + known.map_or(1, |known| known.len());
            // A sign, not a calculation.
            let sign = matches!(token.text, "-" | "+" | "~" | "!") && known.is_none();
            self.glue = sign
                && self.last.is_none_or(|last| {
                    is_operator(last)
                        || last.is_symbol("(")
                        || last.is_symbol(",")
                        || last.kind == TokenKind::Word && words::has(KEYWORDS, last.text)
                });
        }
        self.text.push_str(&text);
        self.last = Some(token);
        if self.limit.is_some_and(|limit| self.text.len() > limit) {
            self.too_long = true;
        }
    }

    fn comment(&mut self, token: &'a Token<'a>, indent: usize) {
        let before = &self.source[..token.start];
        let gap = &before[before.trim_end().len()..];
        let own_line = self.last.is_none() || gap.contains('\n');
        if own_line && self.line.is_none() {
            self.new_line(indent);
        }
        let line = !token.text.starts_with("/*") && token.text != "*/";
        // After `select -- why`, the comment stays on the line.
        if !own_line && line {
            self.line = None;
        }
        self.token(token, false);
        let after = &self.source[token.end()..];
        let ends_line = after[..after.len() - after.trim_start().len()].contains('\n');
        if line || own_line && ends_line {
            self.new_line(indent);
        }
    }

    fn sequence(&mut self, nodes: &[Node<'a>], indent: usize) {
        let first = nodes
            .iter()
            .find(|node| node.first().kind != TokenKind::Comment);
        let mut is_query = first.is_some_and(|node| {
            matches!(node, Node::Group(..)) || QUERIES.iter().any(|word| node.is(word))
        });
        let mut body = indent;
        // Whether a comma ends the line.
        let mut list = true;
        let mut between = false;
        let mut skip = 0;
        // Where the line after a phrase starts.
        let mut next_line = None;
        for (index, node) in nodes.iter().enumerate() {
            if skip > 0 {
                skip -= 1;
                if let Node::Token(token) = node {
                    self.token(token, false);
                }
                if skip == 0
                    && let Some(indent) = next_line
                {
                    self.new_line(indent);
                }
                continue;
            }
            // Such as `CREATE VIEW a AS SELECT …`.
            is_query |= node.is("SELECT") || node.is("WITH") && index == 0;
            let found = match is_query {
                true => phrase(&nodes[index..], self.last.filter(|_| index > 0)),
                false => None,
            };
            if let (Some((phrase, count)), Node::Token(token)) = (found, node) {
                match phrase {
                    Phrase::Join => self.new_line(body),
                    _ if index > 0 || !self.text.is_empty() => self.new_line(indent),
                    // A query does not fit into a line.
                    _ => self.too_long = true,
                }
                body = match phrase {
                    Phrase::Clause => indent + 1,
                    Phrase::Join => body,
                    Phrase::Line | Phrase::Between => indent,
                };
                list = !token.is("LIMIT") && phrase != Phrase::Line;
                between = false;
                self.token(token, false);
                skip = count - 1;
                next_line = matches!(phrase, Phrase::Clause | Phrase::Between).then_some(body);
                if skip == 0
                    && let Some(indent) = next_line
                {
                    self.new_line(indent);
                }
                continue;
            }
            match node {
                Node::Token(token) if token.kind == TokenKind::Comment => {
                    self.comment(token, body);
                }
                Node::Token(token) if token.is_symbol(";") => {
                    if self.options.newline_before_semicolon
                        || self.last.is_some_and(|last| last.text.starts_with("--"))
                    {
                        self.new_line(indent);
                    } else {
                        self.line = None;
                    }
                    self.token(token, false);
                }
                Node::Token(token) if token.is_symbol(",") => {
                    self.token(token, false);
                    if list && self.limit.is_none() {
                        self.new_line(body);
                    }
                }
                Node::Token(token) if token.is_any(&["AND", "OR"]) && !between => {
                    let (first, inline) = (self.options.operator_first, self.limit.is_some());
                    if first && !inline && is_query | (body > 0) {
                        self.new_line(body);
                    }
                    self.token(token, false);
                    if !first && !inline {
                        self.new_line(body);
                    }
                }
                Node::Token(token) => {
                    if token.is("BETWEEN") {
                        between = true;
                    } else if token.is("AND") {
                        between = false;
                    }
                    let next = nodes.get(index + 1).map(Node::first);
                    let called = next.is_some_and(|next| next.is_symbol("("));
                    self.token(token, called);
                }
                Node::Group(open, inner, close) => {
                    self.token(open, false);
                    self.group(inner, *close, if is_query { body } else { indent });
                }
                Node::Case(start, inner, end) => self.case(start, inner, *end, body),
            }
            if index == 0 && !is_query {
                // The changes of an `ALTER TABLE` are on lines of their own.
                body = indent + usize::from(indent == 0);
            }
        }
    }

    /// What is in parentheses, on one line if it fits.
    fn group(&mut self, inner: &[Node<'a>], close: Option<&'a Token<'a>>, indent: usize) {
        let mut line = Writer {
            limit: Some(self.options.expression_width),
            last: self.last,
            operator_end: self.operator_end,
            ..Writer::new(self.source, self.options)
        };
        line.sequence(inner, 0);
        if !line.too_long && line.line.is_none() {
            self.text.push_str(&line.text);
            if self.limit.is_some_and(|limit| self.text.len() > limit) {
                self.too_long = true;
            }
            self.last = line.last;
        } else {
            self.new_line(indent + 1);
            self.sequence(inner, indent + 1);
            self.new_line(indent);
        }
        if let Some(close) = close {
            self.token(close, false);
        }
    }

    fn case(
        &mut self,
        start: &'a Token<'a>,
        inner: &[Node<'a>],
        end: Option<&'a Token<'a>>,
        indent: usize,
    ) {
        self.token(start, false);
        let starts = |node: &Node| node.is("WHEN") || node.is("ELSE");
        let mut rest = inner;
        while !rest.is_empty() {
            if starts(&rest[0]) {
                self.new_line(indent + 1);
            }
            let count = 1 + rest[1..].iter().take_while(|node| !starts(node)).count();
            for node in &rest[..count] {
                match node {
                    Node::Token(token) if token.kind == TokenKind::Comment => {
                        self.comment(token, indent + 1);
                    }
                    Node::Token(token) => self.token(token, false),
                    Node::Group(open, inner, close) => {
                        self.token(open, false);
                        self.group(inner, *close, indent + 1);
                    }
                    Node::Case(start, inner, end) => self.case(start, inner, *end, indent + 1),
                }
            }
            rest = &rest[count..];
        }
        self.new_line(indent);
        if let Some(end) = end {
            self.token(end, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Dialect::{Mysql, Postgres, Sqlite};

    fn default(sql: &str) -> String {
        format(Postgres, sql, &Options::default())
    }

    #[test]
    fn formats_queries() {
        assert_eq!(
            default(
                "select a.id, count(*) as n, b.* from users a left join orders o on o.user_id=a.id \
                 and o.id>-1 where a.id in (1,2) and (a.x between 1 and 2 or a.y is null) \
                 group by 1 order by n desc limit 10, 5"
            ),
            "\
select
  a.id,
  count(*) as n,
  b.*
from
  users a
  left join orders o on o.user_id = a.id
  and o.id > -1
where
  a.id in (1, 2)
  and (a.x between 1 and 2 or a.y is null)
group by
  1
order by
  n desc
limit
  10, 5"
        );
        assert_eq!(
            default("with a as (select 1) select * from a union all select 2; select 3"),
            "\
with
  a as (
    select
      1
  )
select
  *
from
  a
union all
select
  2;

select
  3"
        );
    }

    #[test]
    fn formats_changes() {
        assert_eq!(
            default("update t set a=1,b='x' where id=$1 returning id"),
            "\
update t
set
  a = 1,
  b = 'x'
where
  id = $1
returning
  id"
        );
        assert_eq!(
            default(
                "insert into t(a,b) values (1,2),(3,4) on conflict (a) do update set b=excluded.b"
            ),
            "\
insert into
  t(a, b)
values
  (1, 2),
  (3, 4)
on conflict (a) do update
set
  b = excluded.b"
        );
        assert_eq!(
            default(
                "create table a (id int primary key, name varchar(20) not null default 'x', \
                 b int references b (id) on delete set null)"
            ),
            "\
create table a (
  id int primary key,
  name varchar(20) not null default 'x',
  b int references b (id) on delete set null
)"
        );
        assert_eq!(default("delete from t"), "delete from t");
    }

    #[test]
    fn formats_cases_and_comments() {
        assert_eq!(
            default(
                "-- all\nselect case when a then 1 else 2 end as x, -- why\n b /* c */ from t; -- end\n"
            ),
            "\
-- all
select
  case
    when a then 1
    else 2
  end as x, -- why
  b /* c */
from
  t; -- end"
        );
    }

    #[test]
    fn follows_options() {
        let options = Options {
            keyword_case: Case::Upper,
            type_case: Case::Lower,
            function_case: Case::Lower,
            use_tabs: true,
            operator_first: false,
            dense_operators: true,
            newline_before_semicolon: true,
            lines_between: 0,
            ..Options::default()
        };
        assert_eq!(
            format(
                Mysql,
                "select SUM(a)+1, `select` from t where a=1 and b::INT = 2;select 1",
                &options
            ),
            "SELECT\n\tsum(a)+1,\n\t`select`\nFROM\n\tt\nWHERE\n\ta=1 AND\n\tb::int=2\n;\nSELECT\n\t1"
        );
        assert_eq!(Options::from_json(&options.to_json()), options);
        assert_eq!(Options::from_json(&json!({})), Options::default());
    }

    #[test]
    fn never_changes_what_it_says() {
        let scripts = [
            "select a->>'b', c || d, e::text[], f[1:2], - -1, 5 - -3, @x := 1, a <=> b, a!=-1",
            "select E'\\n', 'it''s', \"a b\".\"c\", $$x;y$$, a is distinct from b",
            "create function f() returns int as $$ begin; return 1; end $$ language plpgsql; select 1",
            "select (((1)))) from (",
            "case when",
            "end",
            ")",
            "select 1 -- a\n;",
            "select /*! straight_join */ * from a # x\n where b",
            ";;",
            "",
            "é ü",
            "select @@global.a, 'u'@'h', x'ff', a ? 'b', a ?| b, a @> b",
            "select row_number() over (partition by a order by b), extract(year from c)",
            "a\n--b\n--c\n,d",
            "insert into a select * from b; -- x\n-- y\nselect 1",
        ];
        for dialect in [Postgres, Mysql, Sqlite] {
            for options in [
                Options::default(),
                Options {
                    dense_operators: true,
                    expression_width: 1,
                    ..Options::default()
                },
            ] {
                for sql in scripts {
                    let result = format_script(dialect, sql, &options);
                    assert!(
                        says_the_same(dialect, sql, &result),
                        "{dialect:?}\n{sql}\n--->\n{result}"
                    );
                    let again = format_script(dialect, &result, &options);
                    assert_eq!(again, result, "{dialect:?} {sql}");
                }
            }
        }
        assert!(!says_the_same(Postgres, "a - -1", "a --1"));
        assert!(!says_the_same(Postgres, "a = - 1 < - 2", "a =- 1 <- 2"));
    }
}
