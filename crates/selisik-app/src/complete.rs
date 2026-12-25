//! What the editor suggests while typing: tables, columns, functions and keywords.

use crate::State;
use gpui_kit::base::input::{CompletionProvider, Rope, RopeExt as _};
use gpui_kit::{App, Result, Task, Window};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit,
    CompletionTriggerKind, TextEdit,
};
use selisik_core::config::Config;
use selisik_db::sql::Dialect;
use selisik_db::statement::{self, Token, TokenKind};
use selisik_db::{Driver, TableRef, words};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// More would not be looked at.
const MOST: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Casing {
    Preserve,
    Upper,
    Lower,
}

/// The names in the open database.
#[derive(Clone, Debug)]
pub(crate) struct Names {
    /// `None` for Redis.
    pub dialect: Option<Dialect>,
    pub default_schema: Option<String>,
    pub tables: Vec<TableRef>,
    /// Those that were needed so far.
    pub columns: HashMap<TableRef, Vec<String>>,
    pub casing: Casing,
    pub always_quote: bool,
    pub keywords: bool,
    pub schema: bool,
    pub while_typing: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Item {
    label: String,
    insert: String,
    detail: String,
}

#[derive(Debug, Default)]
struct Found {
    /// Where the word being typed starts.
    start: usize,
    typed: String,
    items: Vec<Item>,
    /// Tables whose columns have to be read first.
    missing: Vec<TableRef>,
}

/// A table in a statement, with the name it has there.
struct Used {
    alias: String,
    path: Vec<String>,
}

fn is_word(char: char) -> bool {
    char.is_alphanumeric() || char == '_' || char == '$'
}

fn is_name(token: &Token) -> bool {
    matches!(token.kind, TokenKind::Word | TokenKind::Quoted)
}

fn unquote(name: &str) -> String {
    let Some(quote @ ('"' | '`' | '[')) = name.chars().next() else {
        return name.into();
    };
    let close = if quote == '[' { ']' } else { quote };
    let inner = name[1..].strip_suffix(close).unwrap_or(&name[1..]);
    inner.replace(&format!("{close}{close}"), &close.to_string())
}

/// Reads `schema.table`. Returns how many tokens it has.
fn path(tokens: &[Token]) -> (Vec<String>, usize) {
    let mut path = Vec::new();
    let mut at = 0;
    while let Some(token) = tokens.get(at).filter(|token| is_name(token)) {
        path.push(unquote(token.text));
        at += 1;
        if tokens.get(at).is_none_or(|token| token.text != ".") {
            break;
        }
        at += 1;
    }
    (path, at)
}

const BEFORE_TABLE: [&str; 5] = ["FROM", "JOIN", "UPDATE", "INTO", "TABLE"];

fn is_one_of(token: &Token, list: &[&str]) -> bool {
    token.kind == TokenKind::Word
        && list
            .iter()
            .any(|word| word.eq_ignore_ascii_case(token.text))
}

fn used_tables(tokens: &[Token]) -> Vec<Used> {
    let mut used = Vec::new();
    let mut at = 0;
    while at < tokens.len() {
        let list = is_one_of(&tokens[at], &["FROM"]);
        if !is_one_of(&tokens[at], &BEFORE_TABLE) {
            at += 1;
            continue;
        }
        loop {
            at += 1;
            if tokens
                .get(at)
                .is_some_and(|token| is_one_of(token, &["ONLY", "IF", "NOT", "EXISTS"]))
            {
                continue;
            }
            let (path, length) = path(&tokens[at.min(tokens.len())..]);
            let Some(name) = path.last() else {
                break;
            };
            at += length;
            if tokens
                .get(at)
                .is_some_and(|token| is_one_of(token, &["AS"]))
            {
                at += 1;
            }
            let alias = tokens.get(at).filter(|token| {
                is_name(token)
                    && !(token.kind == TokenKind::Word && words::has(words::KEYWORDS, token.text))
            });
            let alias = alias.map(|token| unquote(token.text));
            at += usize::from(alias.is_some());
            used.push(Used {
                alias: alias.unwrap_or_else(|| name.clone()),
                path,
            });
            if !list || tokens.get(at).is_none_or(|token| token.text != ",") {
                break;
            }
        }
    }
    used
}

/// The names given with `WITH name AS (`.
fn with_names(tokens: &[Token]) -> Vec<String> {
    let names = tokens
        .windows(3)
        .filter(|part| is_name(&part[0]) && is_one_of(&part[1], &["AS"]) && part[2].text == "(");
    names.map(|part| unquote(part[0].text)).collect()
}

/// Collects what fits to the typed text, the best first.
struct Matches {
    typed: String,
    /// Starting with it, and only containing it.
    first: Vec<Item>,
    others: Vec<Item>,
}

impl Matches {
    fn add(&mut self, label: &str, insert: String, detail: &str) {
        let name = label.to_lowercase();
        let list = if name.starts_with(&self.typed) {
            &mut self.first
        } else if self.typed.len() > 1 && detail != "keyword" && name.contains(&self.typed) {
            &mut self.others
        } else {
            return;
        };
        if !list.iter().any(|item| item.insert == insert) {
            list.push(Item {
                label: label.into(),
                insert,
                detail: detail.into(),
            });
        }
    }

    fn finish(mut self) -> Vec<Item> {
        self.first.append(&mut self.others);
        // Typed already, so that Enter keeps it.
        let exact = self
            .first
            .iter()
            .position(|item| item.label.to_lowercase() == self.typed);
        if let Some(index) = exact {
            let item = self.first.remove(index);
            if !self.first.is_empty() {
                self.first.insert(0, item);
            }
        }
        self.first.truncate(MOST);
        self.first
    }
}

impl Names {
    pub fn new(dialect: Option<Dialect>, config: &Config) -> Self {
        let path = |key: &str| format!("ui.queryEditor.autocomplete.{key}");
        Self {
            dialect,
            default_schema: None,
            tables: vec![],
            columns: HashMap::new(),
            casing: match config.text(&path("keywordCasing")) {
                "upper" => Casing::Upper,
                "lower" => Casing::Lower,
                _ => Casing::Preserve,
            },
            always_quote: config.text(&path("quoteIdentifiers")) == "always",
            keywords: !config.bool(&path("disableKeywordCompletion")),
            schema: !config.bool(&path("disableSchemaCompletion")),
            while_typing: config.bool(&path("activateOnTyping")),
        }
    }

    fn quoted(&self, name: &str) -> String {
        let Some(dialect) = self.dialect else {
            return name.into();
        };
        let plain = name.chars().all(is_word)
            && !name.starts_with(|char: char| char.is_ascii_digit() || char == '$')
            && !(dialect == Dialect::Postgres && name.chars().any(char::is_uppercase))
            && !words::has(words::KEYWORDS, name);
        match plain && !self.always_quote {
            true => name.into(),
            false => dialect.quote(name),
        }
    }

    fn is_default(&self, table: &TableRef) -> bool {
        table.schema.is_none() || table.schema == self.default_schema
    }

    fn table(&self, path: &[String]) -> Option<&TableRef> {
        let (name, schema) = (
            path.last()?,
            path.len().checked_sub(2).map(|index| &path[index]),
        );
        let same = |table: &&TableRef| {
            table.name.eq_ignore_ascii_case(name)
                && schema.is_none_or(|schema| {
                    let own = table.schema.as_ref();
                    own.is_some_and(|own| own.eq_ignore_ascii_case(schema))
                })
        };
        let found = || self.tables.iter().filter(same);
        found()
            .find(|table| self.is_default(table))
            .or_else(|| found().next())
    }

    fn casing(&self, word: &str, typed: &str) -> String {
        let lower = match self.casing {
            Casing::Preserve => typed.starts_with(char::is_lowercase),
            Casing::Upper => false,
            Casing::Lower => true,
        };
        if lower {
            word.to_lowercase()
        } else {
            word.into()
        }
    }

    fn complete(&self, text: &str, offset: usize, asked: bool) -> Found {
        match self.dialect {
            Some(dialect) => self.complete_sql(dialect, text, offset, asked),
            None => self.complete_redis(text, offset, asked),
        }
    }

    fn complete_redis(&self, text: &str, offset: usize, asked: bool) -> Found {
        let start = text[..offset].rfind('\n').map_or(0, |found| found + 1);
        let line = &text[start..offset];
        let start = offset - line.trim_start().len();
        let typed = &text[start..offset];
        let commands = words::REDIS.iter();
        let upper = typed.to_uppercase();
        let commands = commands.filter(|command| command.starts_with(&upper) && **command != upper);
        let commands = commands.map(|command| {
            let insert = self.casing(command, typed);
            Item {
                label: insert.clone(),
                insert,
                detail: String::new(),
            }
        });
        let asked = asked || !typed.is_empty();
        Found {
            start,
            typed: typed.into(),
            items: if asked { commands.collect() } else { vec![] },
            missing: vec![],
        }
    }

    fn complete_sql(&self, dialect: Dialect, text: &str, offset: usize, asked: bool) -> Found {
        let tokens = statement::lex(dialect, text);
        let mut start = offset - {
            let word = text[..offset]
                .chars()
                .rev()
                .take_while(|char| is_word(*char));
            word.map(char::len_utf8).sum::<usize>()
        };
        let mut quote = false;
        let end = |token: &Token| token.start + token.text.len();
        if let Some(token) = tokens
            .iter()
            .find(|token| token.start < offset && offset <= end(token))
        {
            let open = token.text.len() == 1 || !token.text.ends_with(&token.text[..1]);
            let inside = offset < end(token) || open;
            match token.kind {
                TokenKind::Comment if inside => return Found::default(),
                TokenKind::Text if inside => return Found::default(),
                TokenKind::Number | TokenKind::Param => return Found::default(),
                TokenKind::Quoted if inside => {
                    start = token.start;
                    quote = true;
                }
                _ => {}
            }
        }
        let typed = &text[start + usize::from(quote)..offset];
        let tokens: Vec<_> = tokens
            .into_iter()
            .filter(|token| token.kind != TokenKind::Comment)
            .collect();
        let before = tokens.partition_point(|token| token.start < start);
        let from = tokens[..before].iter().rposition(|token| token.text == ";");
        let to = tokens[before..].iter().position(|token| token.text == ";");
        let from = from.map_or(0, |index| index + 1);
        let statement = &tokens[from..to.map_or(tokens.len(), |index| before + index)];
        let before = &tokens[from..before];

        // What is before the last dots.
        let mut owner = Vec::new();
        let mut rest = before;
        let mut edge = start;
        while let [head @ .., name, dot] = rest
            && dot.text == "."
            && end(dot) == edge
            && is_name(name)
        {
            owner.insert(0, unquote(name.text));
            edge = name.start;
            rest = head;
        }
        let last = rest.last();
        let clauses = ["SELECT", "WHERE", "SET", "ON", "BY", "HAVING", "VALUES"];
        let clause = rest
            .iter()
            .rev()
            .find(|token| is_one_of(token, &BEFORE_TABLE) || is_one_of(token, &clauses));
        let after = last.is_some_and(|token| is_one_of(token, &BEFORE_TABLE));
        let in_list = last.is_some_and(|token| token.text == ",")
            && clause.is_some_and(|token| is_one_of(token, &["FROM"]));
        let for_table = after || in_list;
        let space = text[..offset].ends_with(' ');
        let wanted = asked
            || self.while_typing && (!typed.is_empty() || quote || !owner.is_empty())
            || self.while_typing && after && space;
        if !wanted {
            return Found::default();
        }

        let mut found = Matches {
            typed: typed.to_lowercase(),
            first: vec![],
            others: vec![],
        };
        let name = |name: &str| match quote {
            true => dialect.quote(name),
            false => self.quoted(name),
        };
        let mut missing = Vec::new();
        let used = used_tables(statement);
        let mut add_columns = |table: &TableRef, found: &mut Matches| match self.columns.get(table)
        {
            Some(columns) => {
                for column in columns {
                    found.add(column, name(column), &table.name);
                }
            }
            None => missing.push(table.clone()),
        };
        if !self.schema {
        } else if !owner.is_empty() {
            // While `from staff.` is typed, `staff` looks like a table.
            let alias = used
                .iter()
                .find(|used| owner.len() == 1 && used.alias.eq_ignore_ascii_case(&owner[0]))
                .filter(|used| self.table(&used.path).is_some());
            let path = alias.map_or(&owner, |used| &used.path);
            if !for_table && let Some(table) = self.table(path) {
                add_columns(table, &mut found);
            }
            for table in &self.tables {
                let schema = table.schema.as_deref().unwrap_or_default();
                if alias.is_none() && schema.eq_ignore_ascii_case(&owner[0]) && owner.len() == 1 {
                    found.add(&table.name, name(&table.name), "table");
                }
            }
        } else {
            if !for_table && last.is_some() {
                for used in &used {
                    if let Some(table) = self.table(&used.path) {
                        add_columns(table, &mut found);
                    }
                }
                for used in used
                    .iter()
                    .filter(|used| Some(&used.alias) != used.path.last())
                {
                    found.add(&used.alias, name(&used.alias), "alias");
                }
            }
            if last.is_some() {
                for with in with_names(statement) {
                    found.add(&with, name(&with), "with");
                }
                let mut tables: Vec<_> = self.tables.iter().collect();
                tables.sort_by_key(|table| !self.is_default(table));
                for table in tables {
                    let schema = table.schema.as_deref().filter(|_| !self.is_default(table));
                    let insert = match schema {
                        Some(schema) if !quote => {
                            format!("{}.{}", self.quoted(schema), name(&table.name))
                        }
                        _ => name(&table.name),
                    };
                    found.add(&table.name, insert, schema.unwrap_or("table"));
                }
                let mut schemas: Vec<_> = self
                    .tables
                    .iter()
                    .filter_map(|t| t.schema.as_ref())
                    .collect();
                schemas.sort();
                schemas.dedup();
                for schema in schemas.iter().filter(|_| schemas.len() > 1) {
                    found.add(schema, name(schema), "schema");
                }
            }
        }
        let mut items = found.finish();
        if self.keywords && owner.is_empty() && !quote {
            let mut found = Matches {
                typed: typed.to_lowercase(),
                first: vec![],
                others: vec![],
            };
            let lists: &[(&[&str], &str)] = match (for_table, last.is_none()) {
                (true, _) => &[],
                (_, true) => &[(words::KEYWORDS, "keyword")],
                _ => &[
                    (words::KEYWORDS, "keyword"),
                    (words::FUNCTIONS, "function"),
                    (words::TYPES, "type"),
                ],
            };
            for (list, detail) in lists {
                for word in *list {
                    found.add(word, self.casing(word, typed), detail);
                }
            }
            let known: Vec<_> = items.iter().map(|item| item.insert.clone()).collect();
            let more = found.finish().into_iter();
            items.extend(more.filter(|item| !known.contains(&item.insert)));
            items.truncate(MOST);
        }
        Found {
            start,
            typed: typed.into(),
            items,
            missing,
        }
    }
}

/// Names that are shared by the editors of a connection.
#[derive(Clone)]
pub(crate) struct Completer {
    pub names: Rc<RefCell<Names>>,
    /// Changes when the connection is opened again.
    pub driver: Rc<RefCell<Arc<dyn Driver>>>,
}

fn response(text: &Rope, offset: usize, found: Found) -> CompletionResponse {
    let range = lsp_types::Range::new(
        text.offset_to_position(found.start),
        text.offset_to_position(offset),
    );
    let items = found.items.into_iter().map(|item| {
        let same = item
            .label
            .to_lowercase()
            .starts_with(&found.typed.to_lowercase());
        let length = if same { found.typed.chars().count() } else { 0 };
        CompletionItem {
            // How much of the label is marked.
            filter_text: Some(item.label.chars().take(length).collect()),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(range, item.insert))),
            detail: Some(item.detail).filter(|detail| !detail.is_empty()),
            label: item.label,
            ..CompletionItem::default()
        }
    });
    CompletionResponse::Array(items.collect())
}

impl CompletionProvider for Completer {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        context: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let asked = context.trigger_kind == CompletionTriggerKind::INVOKED;
        let found = self
            .names
            .borrow()
            .complete(&text.to_string(), offset, asked);
        if found.missing.is_empty() {
            return Task::ready(Ok(response(text, offset, found)));
        }
        let driver = self.driver.borrow().clone();
        let missing = found.missing;
        let work = State::run(cx, async move {
            let mut columns = Vec::new();
            for table in missing {
                let names = driver.list_columns(Some(&table)).await;
                let names = names.map(|list| list.into_iter().map(|column| column.name).collect());
                // Nothing is suggested for a table that cannot be read.
                columns.push((table, names.unwrap_or_default()));
            }
            columns
        });
        let (names, text) = (self.names.clone(), text.clone());
        cx.spawn(async move |_| {
            // Before the names are borrowed.
            let found = work.await.unwrap_or_default();
            names.borrow_mut().columns.extend(found);
            let found = names.borrow().complete(&text.to_string(), offset, asked);
            Ok(response(&text, offset, found))
        })
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        // Others close the list.
        self.names.borrow().while_typing && !new_text.contains('\n') && new_text.len() < 5
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn names() -> Names {
        let table = |schema: &str, name: &str| TableRef::new(Some(schema), name);
        let columns = [
            (
                table("public", "film"),
                vec!["film_id".to_string(), "title".into(), "Rating".into()],
            ),
            (
                table("public", "actor"),
                vec!["actor_id".into(), "order".into()],
            ),
        ];
        Names {
            dialect: Some(Dialect::Postgres),
            default_schema: Some("public".into()),
            tables: vec![
                table("public", "film"),
                table("public", "film_actor"),
                table("public", "actor"),
                table("staff", "people"),
            ],
            columns: columns.into(),
            casing: Casing::Preserve,
            always_quote: false,
            keywords: true,
            schema: true,
            while_typing: true,
        }
    }

    /// What is suggested at `|`.
    fn at(names: &Names, text: &str, asked: bool) -> Vec<String> {
        let offset = text.find('|').unwrap();
        let found = names.complete(&text.replacen('|', "", 1), offset, asked);
        found.items.into_iter().map(|item| item.insert).collect()
    }

    fn typed(text: &str) -> Vec<String> {
        at(&names(), text, false)
    }

    #[test]
    fn suggests_tables() {
        assert_eq!(typed("select * from fi|"), ["film", "film_actor"]);
        assert_eq!(typed("select * from film|"), ["film", "film_actor"]);
        assert_eq!(
            typed("select * from |")[..3],
            ["film", "film_actor", "actor"]
        );
        assert_eq!(typed("select * from film, act|"), ["actor", "film_actor"]);
        assert_eq!(typed("select * from peo|"), ["staff.people"]);
        assert_eq!(typed("select * from staff.|"), ["people"]);
        assert_eq!(typed("select * from \"peo|"), ["\"people\""]);
        assert_eq!(typed("with mine as (select 1) select * from mi|"), ["mine"]);
    }

    #[test]
    fn suggests_columns() {
        let film = ["film_id", "title", "\"Rating\""];
        assert_eq!(typed("select f.| from film f"), film);
        assert_eq!(typed("select x.| from public.film as x where"), film);
        // The start of a name comes before the middle of one.
        assert_eq!(typed("select film.ti| from film"), ["title", "\"Rating\""]);
        assert_eq!(
            typed("select * from film join actor a on a.or|"),
            ["\"order\"", "actor_id"]
        );
        assert_eq!(typed("select tit| from film")[0], "title");
        assert_eq!(
            typed("select 1; select titl| from film; select 2"),
            ["title"]
        );
        // Of another statement.
        assert!(typed("select titl|; select * from film").is_empty());
        let found = names().complete("select people. from staff.people", 14, false);
        assert_eq!(found.missing, [TableRef::new(Some("staff"), "people")]);
    }

    #[test]
    fn suggests_keywords() {
        assert_eq!(typed("sel|"), ["select"]);
        assert_eq!(typed("SEL|"), ["SELECT"]);
        assert!(typed("select coal|").contains(&"coalesce".into()));
        for nothing in [
            "|",
            "select 'fi|",
            "select 1 -- fi|",
            "select 'a'|",
            "select 1|",
            "select |",
        ] {
            assert!(typed(nothing).is_empty(), "{nothing}");
        }
        assert!(at(&names(), "|", true).contains(&"SELECT".into()));
        let mut names = names();
        names.keywords = false;
        assert!(at(&names, "sel|", false).is_empty());
    }

    #[test]
    fn suggests_redis_commands() {
        let names = Names {
            dialect: None,
            ..names()
        };
        assert_eq!(at(&names, "get a\nhget|", false), ["hgetall"]);
        assert_eq!(at(&names, "CONFIG |", false), ["CONFIG GET", "CONFIG SET"]);
        assert!(at(&names, "get k|", false).is_empty());
    }
}
