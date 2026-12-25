//! The dialog that edits one value in a large text area.

use crate::grid::Grid;
use crate::overlay::{Dialog, Item};
use crate::{Workspace, cell};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_db::Value;
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Language {
    Text,
    Json,
    Html,
}

impl Language {
    const ALL: [Self; 3] = [Self::Text, Self::Json, Self::Html];

    pub fn name(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Json => "JSON",
            Self::Html => "HTML",
        }
    }

    /// What the text looks like.
    fn of(text: &str) -> Self {
        let trimmed = text.trim();
        if serde_json::from_str::<serde_json::Value>(trimmed).is_ok() {
            Self::Json
        } else if trimmed.starts_with('<') && trimmed.ends_with('>') && trimmed.contains("</") {
            Self::Html
        } else {
            Self::Text
        }
    }

    fn format(self, text: &str) -> Result<String, String> {
        match self {
            Self::Text => Ok(text.into()),
            Self::Json => {
                let value: serde_json::Value = serde_json::from_str(text).map_err(invalid)?;
                serde_json::to_string_pretty(&value).map_err(invalid)
            }
            Self::Html => Ok(format_html(text)),
        }
    }

    fn minify(self, text: &str) -> Result<String, String> {
        match self {
            Self::Text => Ok(text.into()),
            Self::Json => {
                let value: serde_json::Value = serde_json::from_str(text).map_err(invalid)?;
                Ok(value.to_string())
            }
            Self::Html => Ok(minify_html(text)),
        }
    }
}

fn invalid(_: serde_json::Error) -> String {
    "Invalid JSON content".into()
}

/// Puts every tag on a line of its own.
fn format_html(text: &str) -> String {
    let mut result = String::new();
    let mut depth = 0_usize;
    let mut rest = text.trim();
    while let Some(start) = rest.find('<') {
        result.push_str(rest[..start].trim_end());
        rest = &rest[start..];
        let end = rest.find('>').map_or(rest.len(), |end| end + 1);
        let tag = &rest[..end];
        let closes = tag.starts_with("</");
        if closes {
            depth = depth.saturating_sub(1);
        }
        if !result.is_empty() {
            result.push('\n');
        }
        result.push_str(&"    ".repeat(depth));
        result.push_str(tag);
        let name = tag[1..].split([' ', '>', '/', '\n']).next();
        let alone = ["area", "br", "col", "hr", "img", "input", "link", "meta"];
        let opens = !closes
            && !tag.starts_with("<!")
            && !tag.ends_with("/>")
            && !alone.contains(&name.unwrap_or_default());
        depth += usize::from(opens);
        rest = rest[end..].trim_start_matches('\n');
    }
    result.push_str(rest);
    result
}

/// Removes comments, and the space between tags.
fn minify_html(text: &str) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        let Some(end) = rest[start..].find("-->") else {
            break;
        };
        result.push_str(&rest[..start]);
        rest = &rest[start + end + 3..];
    }
    result.push_str(rest);
    let parts: Vec<_> = result.split('>').collect();
    let trimmed = parts.iter().enumerate().map(|(index, part)| {
        let after_tag = index > 0 && part.trim_start().starts_with('<');
        if after_tag { part.trim_start() } else { part }
    });
    trimmed.collect::<Vec<_>>().join(">")
}

pub(crate) struct ValueEditor {
    grid: Entity<Grid>,
    /// The id of the row.
    row: u64,
    column: usize,
    pub input: Entity<TextareaState>,
    language: Language,
    wrap: bool,
    error: Option<String>,
    pub editable: bool,
}

impl Workspace {
    fn value_form(&mut self) -> Option<&mut ValueEditor> {
        match &mut self.dialog {
            Some(Dialog::Value(form)) => Some(form),
            _ => None,
        }
    }

    /// Opens the dialog for the selected cell.
    pub(crate) fn open_value_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(grid) = self.active_grid().cloned() else {
            return;
        };
        let (row, column, text, editable) = {
            let grid = grid.read(cx);
            let Some((row, column)) = grid.active() else {
                return;
            };
            let content = &grid.sheet.rows[row];
            let text = cell::text(&content.values[column]);
            (content.id, column, text, grid.can_edit(row, column))
        };
        let language = Language::of(&text);
        let text = language.format(&text).unwrap_or(text);
        let wrap = language == Language::Text;
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(15)
                .soft_wrap(wrap)
                .default_value(text)
        });
        input.update(cx, |input, cx| input.set_readonly(!editable, cx));
        let form = ValueEditor {
            grid,
            row,
            column,
            input,
            language,
            wrap,
            error: None,
            editable,
        };
        self.open_dialog(Dialog::Value(form), window, cx);
    }

    /// Rewrites the text in the dialog.
    fn rewrite_value(
        &mut self,
        change: impl Fn(Language, &str) -> Result<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self.value_form() else {
            return;
        };
        let text = form.input.read(cx).value();
        match change(form.language, &text) {
            Ok(text) => {
                form.error = None;
                let input = form.input.clone();
                input.update(cx, |input, cx| input.set_value(text, window, cx));
            }
            Err(error) => form.error = Some(error),
        }
        cx.notify();
    }

    pub(crate) fn apply_value(
        &mut self,
        minify: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self.value_form() else {
            return;
        };
        if !form.editable {
            return;
        }
        let typed = form.input.read(cx).value().to_string();
        let text = match minify {
            true => form.language.minify(&typed),
            false => Ok(typed),
        };
        let (grid, id, column) = (form.grid.clone(), form.row, form.column);
        let result = text.and_then(|text| {
            let sheet = &grid.read(cx).sheet;
            let Some(row) = sheet.rows.iter().position(|row| row.id == id) else {
                return Ok(None);
            };
            let before = &sheet.rows[row].values[column];
            if text.is_empty() && before.is_null() {
                return Ok(None);
            }
            let value: Value = cell::parse(&text, &sheet.columns[column], before)?;
            Ok(Some((row, column, value)))
        });
        match result {
            Ok(edit) => {
                self.close_dialog(window, cx);
                grid.update(cx, |grid, cx| grid.set(edit.into_iter().collect(), cx));
            }
            Err(error) => {
                if let Some(form) = self.value_form() {
                    form.error = Some(error);
                }
                cx.notify();
            }
        }
    }

    pub(crate) fn render_value_editor(
        &self,
        form: &ValueEditor,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = theme(cx);
        let languages = |_: &Self, _: &mut Window, _: &mut Context<Self>| {
            let item = |language: Language| {
                Item::new(
                    language.name(),
                    move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                        if let Some(form) = this.value_form() {
                            form.language = language;
                            form.error = None;
                        }
                        cx.notify();
                    },
                )
            };
            Language::ALL.map(item).into()
        };
        let (language, wrap) = (form.language, form.wrap);
        let options = move |_: &Self, _: &mut Window, _: &mut Context<Self>| {
            let mut items = Vec::new();
            if language != Language::Text {
                let label = format!("Format {}", language.name());
                items.push(Item::new(label, |this, window, cx| {
                    this.rewrite_value(Language::format, window, cx);
                }));
            }
            items.push(Item::new("Minify text", |this, window, cx| {
                this.rewrite_value(Language::minify, window, cx);
            }));
            items.push(
                Item::new("Wrap Text", |this, window, cx| {
                    if let Some(form) = this.value_form() {
                        form.wrap = !form.wrap;
                        let (input, wrap) = (form.input.clone(), form.wrap);
                        input.update(cx, |input, cx| input.set_soft_wrap(wrap, window, cx));
                    }
                })
                .checked(wrap),
            );
            items
        };
        let settings = icon_button("value-options", icons::SETTINGS, "Actions", 17., cx);
        let top = div()
            .flex()
            .items_center()
            .gap(r(0.5))
            .child(div().w(z(160.)).child(self.select(
                "value-language",
                language.name(),
                languages,
                cx,
            )))
            .child(div().flex_1())
            .child(self.with_menu("value-options", settings, options, cx));
        let area = div()
            .id("value-text")
            .key_context("ValueEditor")
            .h(z(300.))
            .rounded(z(4.))
            .border_1()
            .border_color(Hsla::from(theme.input_border))
            .overflow_hidden()
            .font_family(crate::home::MONO)
            .child(
                Textarea::new(&form.input)
                    .appearance(false)
                    .bordered(false)
                    .h_full()
                    .text_size(r(0.85)),
            )
            .seen();
        let error = form.error.clone().map(|error| {
            alert(Tone::Danger, Some(icons::ERROR_OUTLINE), error, cx).into_any_element()
        });
        let mut body = vec![top.into_any_element(), area];
        body.extend(error);
        body
    }

    /// The buttons besides "Cancel".
    pub(crate) fn value_buttons(
        &self,
        form: &ValueEditor,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let copy = button("value-copy", "Copy", ButtonKind::Flat, cx)
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(form) = this.value_form() {
                    let text = form.input.read(cx).value().to_string();
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    let done = "Copied the data to your clipboard!";
                    this.toast(Tone::Success, done, window, cx);
                }
            }))
            .seen();
        let mut buttons = vec![copy];
        if !form.editable {
            return buttons;
        }
        if form.language == Language::Text {
            let apply = button("dialog-accept", "Apply", ButtonKind::Primary, cx)
                .on_click(cx.listener(|this, _, window, cx| this.apply_value(false, window, cx)));
            buttons.push(apply.seen());
            return buttons;
        }
        let apply = button("dialog-accept", "Minify & Apply", ButtonKind::Primary, cx)
            .rounded_r_none()
            .on_click(cx.listener(|this, _, window, cx| this.apply_value(true, window, cx)))
            .seen();
        let more = button("value-apply-menu", "", ButtonKind::Primary, cx)
            .rounded_l_none()
            .min_w(px(0.))
            .px(z(4.))
            .border_l_1()
            .child(icon(icons::ARROW_DROP_DOWN).text_size(z(16.)));
        let items = |_: &Self, _: &mut Window, _: &mut Context<Self>| {
            vec![Item::new("Apply (no minify)", |this, window, cx| {
                this.apply_value(false, window, cx);
            })]
        };
        let joined =
            div()
                .flex()
                .child(apply)
                .child(self.with_menu("value-apply-menu", more, items, cx));
        buttons.push(joined.into_any_element());
        buttons
    }
}

#[cfg(test)]
mod tests {
    use super::Language;

    #[test]
    fn knows_languages() {
        assert_eq!(Language::of("hello"), Language::Text);
        assert_eq!(Language::of(" {\"a\": 1}"), Language::Json);
        assert_eq!(Language::of("<p>a</p>"), Language::Html);
        assert_eq!(Language::of("<3"), Language::Text);
    }

    #[test]
    fn formats_text() {
        let json = Language::Json.format("{\"b\":1,\"a\":[]}").unwrap();
        assert_eq!(json, "{\n  \"b\": 1,\n  \"a\": []\n}");
        assert_eq!(Language::Json.minify(&json).unwrap(), "{\"b\":1,\"a\":[]}");
        assert!(Language::Json.format("{").is_err());
        let html = "<ul><li>a<br></li></ul>";
        let formatted = Language::Html.format(html).unwrap();
        let lines = "<ul>\n    <li>a\n        <br>\n    </li>\n</ul>";
        assert_eq!(formatted, lines);
        let minified = Language::Html.minify("<!-- x --><ul>\n  <li>a b</li>\n</ul>");
        assert_eq!(minified.unwrap(), "<ul><li>a b</li></ul>");
    }
}
