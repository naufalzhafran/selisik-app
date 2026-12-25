//! The SQL editor: highlighting, schema completion, multiple cursors, Vim.
use crate::{
    palette::dark as p,
    theme::c,
    vim::{Effect, Mode, Vim},
};
use gpui_kit::base::input::{CompletionProvider, Redo, Rope, RopeExt, Undo};
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit,
    TextEdit,
};
use std::rc::Rc;

const KEYWORDS: &[&str] = &[
    "SELECT", "FROM", "WHERE", "JOIN", "LEFT JOIN", "ON", "GROUP BY", "ORDER BY", "LIMIT", "INSERT",
    "UPDATE", "DELETE", "VALUES", "SET", "AND", "OR", "NOT", "NULL", "AS", "DISTINCT", "COUNT",
];

pub struct Schema(pub Vec<(&'static str, Vec<&'static str>)>);

impl Schema {
    /// Columns after `table.` or `alias.`, otherwise tables, columns and keywords.
    pub fn complete(&self, text: &str, offset: usize) -> (usize, Vec<(String, CompletionItemKind)>) {
        let before = &text[..offset];
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let start = before.rfind(|c| !word(c)).map_or(0, |i| {
            i + before[i..].chars().next().map_or(1, char::len_utf8)
        });
        let typed = before[start..].to_lowercase();
        let hit = |s: &str| s.to_lowercase().starts_with(&typed) && s.to_lowercase() != typed;
        let mut out = Vec::new();
        if let Some(owner) = before[..start].strip_suffix('.') {
            let name = owner.rsplit(|c| !word(c)).next().unwrap_or("");
            let words: Vec<&str> = text.split(|c| !word(c)).filter(|w| !w.is_empty()).collect();
            let table = self.0.iter().find(|(t, _)| {
                *t == name
                    || words.windows(2).any(|w| w[0] == *t && w[1] == name)
                    || words.windows(3).any(|w| {
                        w[0] == *t && w[1].eq_ignore_ascii_case("as") && w[2] == name
                    })
            });
            for col in table.iter().flat_map(|(_, cols)| cols).filter(|s| hit(s)) {
                out.push((col.to_string(), CompletionItemKind::FIELD));
            }
        } else if !typed.is_empty() {
            for (t, _) in self.0.iter().filter(|(t, _)| hit(t)) {
                out.push((t.to_string(), CompletionItemKind::CLASS));
            }
            for (t, cols) in self.0.iter().filter(|(t, _)| text.contains(t)) {
                let _ = t;
                for col in cols.iter().filter(|s| hit(s)) {
                    if !out.iter().any(|(o, _)| o == col) {
                        out.push((col.to_string(), CompletionItemKind::FIELD));
                    }
                }
            }
            let upper = before[start..].chars().next().is_some_and(char::is_uppercase);
            for k in KEYWORDS.iter().filter(|k| hit(k)) {
                let k = if upper { k.to_string() } else { k.to_lowercase() };
                out.push((k, CompletionItemKind::KEYWORD));
            }
        }
        (start, out)
    }
}

impl CompletionProvider for Schema {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _: CompletionContext,
        _: &mut Window,
        _: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let (start, items) = self.complete(&text.to_string(), offset);
        let range = lsp_types::Range::new(
            text.offset_to_position(start),
            text.offset_to_position(offset),
        );
        let typed = offset - start;
        let items = items
            .into_iter()
            .map(|(label, kind)| CompletionItem {
                filter_text: Some(label[..typed.min(label.len())].to_string()),
                text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(range, label.clone()))),
                label,
                kind: Some(kind),
                ..Default::default()
            })
            .collect();
        Task::ready(Ok(CompletionResponse::Array(items)))
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        new_text.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')
    }
}

pub struct SqlEditor {
    pub state: Entity<EditorState>,
    pub vim: Option<Vim>,
    _keys: Subscription,
}

impl SqlEditor {
    pub fn new(sql: &str, schema: Schema, vim: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .language("sql")
                .line_number(true)
                .soft_wrap(false)
                .default_value(sql.to_string());
            state.set_highlighter_factory(
                Rc::new(|_| Some(Box::new(crate::highlight::Sql::default()))),
                cx,
            );
            state.lsp_mut().completion_provider = Some(Rc::new(schema));
            state
        });
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        // Runs before key bindings, so Vim can claim keys the editor also uses.
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let handled = this.update(cx, |this, cx| this.vim_key(&event.keystroke, window, cx));
            if handled.unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        Self { state, vim: vim.then(Vim::default), _keys: keys }
    }

    fn vim_key(&mut self, key: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(vim) = &mut self.vim else { return false };
        if !self.state.focus_handle(cx).is_focused(window) || key.modifiers.platform || key.modifiers.alt {
            return false;
        }
        let name = if key.modifiers.control {
            format!("ctrl-{}", key.key)
        } else if key.key == "space" {
            " ".into()
        } else if key.key.chars().count() == 1 {
            key.key_char.clone().unwrap_or_else(|| {
                if key.modifiers.shift { key.key.to_uppercase() } else { key.key.clone() }
            })
        } else {
            key.key.clone()
        };
        let (text, cursor) = {
            let state = self.state.read(cx);
            (state.text().to_string(), state.cursor())
        };
        let Some(effects) = vim.key(&name, &text, cursor) else { return false };
        for effect in effects {
            match effect {
                Effect::Undo => window.dispatch_action(Box::new(Undo), cx),
                Effect::Redo => window.dispatch_action(Box::new(Redo), cx),
                effect => self.state.update(cx, |state, cx| match effect {
                    Effect::Edit(range, text, cursor) => {
                        state.set_selected_range(range, cx);
                        state.replace(text, window, cx);
                        state.set_selected_range(cursor..cursor, cx);
                    }
                    Effect::Move(to) => state.set_selected_range(to..to, cx),
                    Effect::Select(range, back) => {
                        state.set_selected_range_with_direction(range, back, cx)
                    }
                    _ => {}
                }),
            }
        }
        cx.notify();
        true
    }
}

impl Render for SqlEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let mode = self.vim.as_ref().map(|v| v.mode);
        // Vim's block cursor, drawn over the character under the caret.
        let block = (mode == Some(Mode::Normal))
            .then(|| state.cursor_layout())
            .flatten()
            .map(|(bounds, line)| {
                div()
                    .absolute()
                    .left(bounds.origin.x)
                    .top(bounds.origin.y)
                    .w(px(8.))
                    .h(line)
                    .bg(c(p::PRIMARY_A8))
            });
        div()
            .size_full()
            .relative()
            .child(Editor::new(&self.state).appearance(false).size_full())
            .children(block)
            .when_some(mode, |s, mode| {
                s.child(
                    div()
                        .absolute()
                        .bottom_1()
                        .right_2()
                        .text_size(px(10.5))
                        .text_color(c(p::GRAY_10))
                        .child(match mode {
                            Mode::Normal => "NORMAL",
                            Mode::Insert => "INSERT",
                            Mode::Visual => "VISUAL",
                            Mode::VisualLine => "V-LINE",
                        }),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn completion_uses_the_schema() {
        let schema = Schema(vec![("film", vec!["film_id", "title"]), ("actor", vec!["actor_id"])]);
        let labels = |sql: &str, at: usize| -> Vec<String> {
            schema.complete(sql, at).1.into_iter().map(|(l, _)| l).collect()
        };
        assert_eq!(labels("select * from fi", 16), ["film"]);
        assert_eq!(labels("select f. from film f", 9), ["film_id", "title"]);
        assert_eq!(labels("select f.ti from film as f", 11), ["title"]);
        assert_eq!(labels("SEL", 3), ["SELECT"]);
        assert_eq!(labels("sel", 3), ["select"]);
        assert!(labels("select é.", 10).is_empty());
    }
}
