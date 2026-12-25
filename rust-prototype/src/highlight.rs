//! SQL colouring by a plain lexer. The bundled grammar needs valid SQL, so it
//! drops colours while a statement is half written or uses a dialect feature.
use gpui_kit::base::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, Rope,
};
use gpui_kit::{Context, HighlightStyle, SharedString, Window};
use std::ops::Range;

const KEYWORDS: &str = " add all alter and any as asc begin between by cascade case check column commit \
constraint create cross database default delete desc distinct drop else end except exists explain \
fetch first following foreign from full group having if ilike in index inner insert intersect into \
is join key last lateral left like limit natural not nulls offset on or order outer over partition \
preceding primary recursive references replace returning right rollback row rows select set show \
table temporary then to transaction trigger truncate union unique update using values view when \
where window with ";

type Token = (Range<usize>, &'static str);

pub fn lex(sql: &str) -> Vec<Token> {
    let b = sql.as_bytes();
    let until = |from: usize, end: &str| sql[from..].find(end).map_or(b.len(), |i| from + i + end.len());
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let start = i;
        let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80;
        let kind = match b[i] {
            b'-' if b.get(i + 1) == Some(&b'-') => {
                i = sql[i..].find('\n').map_or(b.len(), |n| i + n);
                "comment"
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = until(i + 2, "*/");
                "comment"
            }
            b'\'' => {
                i = until(i + 1, "'");
                "string"
            }
            b'"' => {
                i = until(i + 1, "\"");
                "variable"
            }
            b'`' => {
                i = until(i + 1, "`");
                "variable"
            }
            c if c.is_ascii_digit() => {
                while i < b.len() && (word(b[i]) || b[i] == b'.') {
                    i += 1;
                }
                "number"
            }
            c if word(c) => {
                while i < b.len() && word(b[i]) {
                    i += 1;
                }
                match sql[start..i].to_ascii_lowercase().as_str() {
                    "null" | "true" | "false" => "boolean",
                    w if KEYWORDS.contains(&format!(" {w} ")) => "keyword",
                    _ => "variable",
                }
            }
            c => {
                i += 1;
                if b"=<>!+-*/%|".contains(&c) { "operator" } else { continue }
            }
        };
        out.push((start..i, kind));
    }
    out
}

#[derive(Default)]
pub struct Sql(Vec<Token>);

impl InputHighlighter for Sql {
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
        self.0 = lex(&text.to_string());
    }
    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let mut out = Vec::new();
        let mut at = range.start;
        let first = self.0.partition_point(|(r, _)| r.end <= range.start);
        for (r, kind) in self.0[first..].iter().take_while(|(r, _)| r.start < range.end) {
            let (start, end) = (r.start.max(range.start), r.end.min(range.end));
            if at < start {
                out.push((at..start, HighlightStyle::default()));
            }
            out.push((start..end, resolver.style(kind).unwrap_or_default()));
            at = end;
        }
        if at < range.end {
            out.push((at..range.end, HighlightStyle::default()));
        }
        out
    }
    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::lex;
    use core::prelude::v1::test;

    #[test]
    fn colours_unfinished_sql() {
        let sql = "where é = 'open -- x";
        let got: Vec<_> = lex(sql).into_iter().map(|(r, k)| (&sql[r], k)).collect();
        let want = [("where", "keyword"), ("é", "variable"), ("=", "operator"), ("'open -- x", "string")];
        assert_eq!(got, want);
    }
}
