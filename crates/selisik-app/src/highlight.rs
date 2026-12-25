//! The colors of SQL and of Redis commands. Works on tokens alone, so that a
//! query which is not finished has its colors too.

use gpui_kit::base::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, Rope,
};
use gpui_kit::{Context, FontWeight, HighlightStyle, SharedString, Window};
use selisik_db::sql::Dialect;
use selisik_db::statement::{self, TokenKind};
use selisik_db::words;
use selisik_ui::theme::{Color, Theme};
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Class {
    Keyword,
    Type,
    Function,
    Name,
    QuotedName,
    Text,
    Number,
    Bool,
    Null,
    Param,
    Comment,
    Operator,
    Other,
}

impl Class {
    fn color(self, theme: &Theme) -> Color {
        match self {
            Self::Keyword => theme.editor_keyword_fg,
            Self::Type => theme.editor_type_fg,
            Self::Function => theme.editor_function_fg,
            Self::Name => theme.editor_name_fg,
            Self::QuotedName => theme.editor_special_string_fg,
            Self::Text => theme.editor_string_fg,
            Self::Number => theme.editor_number_fg,
            Self::Bool => theme.editor_bool_fg,
            Self::Null => theme.editor_null_fg,
            Self::Param => theme.editor_variable_fg,
            Self::Comment => theme.editor_comment_fg,
            Self::Operator => theme.editor_operator_fg,
            Self::Other => theme.editor_punctuation_fg,
        }
    }
}

type Part = (Range<usize>, Class);
/// The part of the text that is bold.
pub(crate) type Strong = Rc<RefCell<Range<usize>>>;

pub(crate) fn sql(dialect: Dialect, text: &str) -> Vec<Part> {
    let tokens = statement::lex(dialect, text);
    let mut parts = Vec::with_capacity(tokens.len());
    for (index, token) in tokens.iter().enumerate() {
        let after_dot = index > 0 && tokens[index - 1].text == ".";
        let called = tokens.get(index + 1).is_some_and(|next| next.text == "(");
        let class = match token.kind {
            TokenKind::Comment => Class::Comment,
            TokenKind::Text => Class::Text,
            TokenKind::Quoted => Class::QuotedName,
            TokenKind::Number => Class::Number,
            TokenKind::Param => Class::Param,
            TokenKind::Symbol if "<>=!+-*/%|&^~#".contains(token.text) => Class::Operator,
            TokenKind::Symbol => Class::Other,
            TokenKind::Word if after_dot => Class::Name,
            TokenKind::Word => match token.text {
                word if word.eq_ignore_ascii_case("null") => Class::Null,
                word if word.eq_ignore_ascii_case("true") => Class::Bool,
                word if word.eq_ignore_ascii_case("false") => Class::Bool,
                word if called && words::has(words::FUNCTIONS, word) => Class::Function,
                word if words::has(words::KEYWORDS, word) => Class::Keyword,
                word if words::has(words::TYPES, word) => Class::Type,
                _ => Class::Name,
            },
        };
        parts.push((token.start..token.start + token.text.len(), class));
    }
    parts
}

/// The first word of each line is a command.
pub(crate) fn redis(text: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let mut at = start;
        start += line.len();
        if line.trim_start().starts_with('#') {
            parts.push((at..at + line.trim_end().len(), Class::Comment));
            continue;
        }
        let mut command = String::new();
        let mut rest = line;
        while let Some(first) = rest.chars().next() {
            if first.is_whitespace() {
                at += first.len_utf8();
                rest = &rest[first.len_utf8()..];
                continue;
            }
            let length = match first {
                '"' | '\'' => {
                    let mut escaped = false;
                    let end = rest[1..].char_indices().find(|(_, char)| {
                        let ends = *char == first && !escaped;
                        escaped = *char == '\\' && !escaped;
                        ends
                    });
                    end.map_or(rest.trim_end().len(), |(end, _)| end + 2)
                }
                _ => rest.find(char::is_whitespace).unwrap_or(rest.len()),
            };
            let word = &rest[..length];
            let upper = word.to_ascii_uppercase();
            let two = format!("{command} {upper}");
            let class = if command.is_empty() {
                command = upper;
                Class::Keyword
            } else if words::REDIS.contains(&two.as_str()) {
                command = "-".into();
                Class::Keyword
            } else {
                command = "-".into();
                match first {
                    '"' | '\'' => Class::Text,
                    _ if word.parse::<f64>().is_ok() => Class::Number,
                    _ => Class::Name,
                }
            };
            parts.push((at..at + length, class));
            at += length;
            rest = &rest[length..];
        }
    }
    parts
}

/// Makes what is in a range bold.
fn embolden(
    styles: Vec<(Range<usize>, HighlightStyle)>,
    strong: &Range<usize>,
) -> Vec<(Range<usize>, HighlightStyle)> {
    if strong.is_empty() {
        return styles;
    }
    let parts = styles.into_iter().flat_map(|(range, style)| {
        let from = strong.start.clamp(range.start, range.end);
        let to = strong.end.clamp(from, range.end);
        let bold = HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            ..style
        };
        [
            (range.start..from, style),
            (from..to, bold),
            (to..range.end, style),
        ]
    });
    parts.filter(|(range, _)| !range.is_empty()).collect()
}

pub(crate) struct Highlighter {
    /// `None` for Redis.
    dialect: Option<Dialect>,
    theme: Rc<Cell<&'static Theme>>,
    strong: Strong,
    parts: Vec<Part>,
}

impl Highlighter {
    pub fn new(dialect: Option<Dialect>, theme: Rc<Cell<&'static Theme>>, strong: Strong) -> Self {
        Self {
            dialect,
            theme,
            strong,
            parts: vec![],
        }
    }
}

impl InputHighlighter for Highlighter {
    fn language(&self) -> SharedString {
        "sql".into()
    }

    fn update(
        &mut self,
        _: Option<InputEdit>,
        text: &Rope,
        _: bool,
        _: &mut Window,
        _: &mut Context<EditorState>,
    ) {
        let text = text.to_string();
        self.parts = match self.dialect {
            Some(dialect) => sql(dialect, &text),
            None => redis(&text),
        };
    }

    fn styles(
        &self,
        range: &Range<usize>,
        _: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let theme = self.theme.get();
        let mut styles = Vec::new();
        let mut at = range.start;
        let first = self.parts.partition_point(|(part, _)| part.end <= at);
        let parts = self.parts[first..].iter();
        for (part, class) in parts.take_while(|(part, _)| part.start < range.end) {
            let (start, end) = (part.start.max(range.start), part.end.min(range.end));
            if at < start {
                styles.push((at..start, HighlightStyle::default()));
            }
            let style = HighlightStyle {
                color: Some(class.color(theme).into()),
                ..HighlightStyle::default()
            };
            styles.push((start..end, style));
            at = end;
        }
        if at < range.end {
            styles.push((at..range.end, HighlightStyle::default()));
        }
        embolden(styles, &self.strong.borrow())
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        vec![]
    }
}

#[cfg(test)]
mod tests {
    use super::{Class, embolden, redis, sql};
    use core::prelude::v1::test;
    use selisik_db::sql::Dialect;

    #[test]
    fn colors_unfinished_sql() {
        let text = "select count(*), a.key, null where é = 'open -- x";
        let parts = sql(Dialect::Postgres, text);
        let find = |wanted: &str| {
            let mut parts = parts.iter();
            parts
                .find(|(range, _)| &text[range.clone()] == wanted)
                .unwrap()
                .1
        };
        assert_eq!(find("select"), Class::Keyword);
        assert_eq!(find("count"), Class::Function);
        assert_eq!(find("*"), Class::Operator);
        assert_eq!(find("key"), Class::Name);
        assert_eq!(find("null"), Class::Null);
        assert_eq!(find("é"), Class::Name);
        assert_eq!(find("'open -- x"), Class::Text);
    }

    #[test]
    fn makes_a_part_bold() {
        let styles = vec![(0..4, Default::default()), (4..9, Default::default())];
        let bold = |strong| {
            let parts = embolden(styles.clone(), &strong).into_iter();
            let parts = parts.map(|(range, style)| (range, style.font_weight.is_some()));
            parts.collect::<Vec<_>>()
        };
        assert_eq!(bold(0..0), [(0..4, false), (4..9, false)]);
        assert_eq!(
            bold(2..6),
            [(0..2, false), (2..4, true), (4..6, true), (6..9, false)]
        );
        assert_eq!(bold(4..20), [(0..4, false), (4..9, true)]);
    }

    #[test]
    fn colors_redis_commands() {
        let text = "# all\nhset k 'a b' 5\nCONFIG get \"x";
        let parts = redis(text);
        let parts: Vec<_> = parts
            .iter()
            .map(|(range, class)| (&text[range.clone()], *class))
            .collect();
        assert_eq!(
            parts,
            [
                ("# all", Class::Comment),
                ("hset", Class::Keyword),
                ("k", Class::Name),
                ("'a b'", Class::Text),
                ("5", Class::Number),
                ("CONFIG", Class::Keyword),
                ("get", Class::Keyword),
                ("\"x", Class::Text),
            ]
        );
    }
}
