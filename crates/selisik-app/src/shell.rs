//! The Redis shell: commands and their output above a line to type in.

use crate::cell;
use crate::home::MONO;
use crate::overlay::Item;
use crate::query::{QueryTab, Running, session_id};
use crate::{State, Workspace};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_db::{CancellationToken, QueryOptions, QueryResult, TabId, Value};
use selisik_ui::controls::*;
use selisik_ui::theme;
use std::time::Instant;

/// How many commands are kept on the screen.
const KEPT: usize = 500;

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    prompt: String,
    command: String,
    /// `None` while the command runs.
    output: Option<String>,
    failed: bool,
}

#[derive(Default)]
pub(crate) struct Shell {
    entries: Vec<Entry>,
    /// Commands that were run, the last one at the end.
    history: Vec<String>,
    /// Which command of the history is shown.
    at: Option<usize>,
    /// What was typed before going through the history.
    typed: String,
    scroll: ScrollHandle,
}

impl Shell {
    /// The command that runs will not have an answer.
    pub fn stopped(&mut self) {
        if let Some(entry) = self.entries.last_mut().filter(|e| e.output.is_none()) {
            entry.output = Some("The connection was closed".into());
            entry.failed = true;
        }
    }

    /// The command to show after going back or forward from what is there.
    fn step(&mut self, back: bool, typed: &str) -> Option<String> {
        if self.at.is_none() {
            self.typed = typed.into();
        }
        let count = self.history.len();
        let to = match (self.at, back) {
            (None, true) => count.checked_sub(1)?,
            (None, false) => return None,
            (Some(at), true) => at.checked_sub(1)?,
            (Some(at), false) => at + 1,
        };
        self.at = (to < count).then_some(to);
        Some(match self.at {
            Some(at) => self.history[at].clone(),
            None => self.typed.clone(),
        })
    }
}

/// What the shell prints for a result.
fn output(result: &QueryResult) -> String {
    let rows = &result.data.rows;
    let fields = &result.data.fields;
    let print = |value: &Value| match value {
        Value::Null => "null".into(),
        Value::Json(_) | Value::Array(_) => {
            serde_json::to_string_pretty(&cell::json(value)).unwrap_or_default()
        }
        _ => cell::text(value),
    };
    let one = fields.len() == 1;
    match rows.as_slice() {
        [] => "[]".into(),
        [row] if one => print(&row[0]),
        _ if one => {
            let list: Vec<_> = rows.iter().map(|row| cell::json(&row[0])).collect();
            serde_json::to_string_pretty(&list).unwrap_or_default()
        }
        _ if fields[0].name == "field" => {
            let pairs = rows
                .iter()
                .map(|row| (cell::text(&row[0]), cell::json(&row[1])));
            let object: serde_json::Map<_, _> = pairs.collect();
            serde_json::to_string_pretty(&object).unwrap_or_default()
        }
        _ => {
            let object = |row: &Vec<Value>| {
                let pairs = fields.iter().zip(row);
                let pairs = pairs.map(|(field, value)| (field.name.clone(), cell::json(value)));
                serde_json::Value::Object(pairs.collect())
            };
            let list: Vec<_> = rows.iter().map(object).collect();
            serde_json::to_string_pretty(&list).unwrap_or_default()
        }
    }
}

fn is_error(result: &QueryResult) -> bool {
    matches!(result.data.fields.as_slice(), [field] if field.name == "error")
}

impl Workspace {
    fn prompt(&self) -> String {
        let database = self.session.as_ref().and_then(|s| s.database.clone());
        format!("redis:{}>", database.unwrap_or_default())
    }

    /// Runs what is typed in the shell.
    pub(crate) fn run_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.prompt();
        let max_rows = State::get(cx).config.number("ui.queryEditor.maxResults") as usize;
        let Some(driver) = self.session.as_ref().map(|s| s.driver.clone()) else {
            return;
        };
        let Some(query) = self
            .active_query_mut()
            .filter(|query| query.running.is_none())
        else {
            return;
        };
        let (key, editor) = (query.key, query.editor.clone());
        let command = query.text.trim().to_string();
        let Some(shell) = &mut query.shell else {
            return;
        };
        editor.update(cx, |editor, cx| editor.set_text(String::new(), window, cx));
        shell.at = None;
        shell.scroll.scroll_to_bottom();
        if command.eq_ignore_ascii_case("clear") {
            shell.entries.clear();
            query.results.clear();
            query.took = None;
            return cx.notify();
        }
        let mut entry = Entry {
            prompt,
            command: command.clone(),
            output: None,
            failed: false,
        };
        if command.is_empty() {
            entry.output = Some(String::new());
            shell.entries.push(entry);
            return cx.notify();
        }
        shell.entries.push(entry);
        let extra = shell.entries.len().saturating_sub(KEPT);
        shell.entries.drain(..extra);
        if shell.history.last() != Some(&command) {
            shell.history.push(command.clone());
        }
        let token = CancellationToken::new();
        query.running = Some(Running {
            token: token.clone(),
            started: Instant::now(),
            what: "Running (1 command)".into(),
        });
        (query.error, query.took) = (None, None);
        self.start_clock(key, window, cx);
        cx.notify();
        let options = QueryOptions {
            tab: None,
            cancel: token,
            read_only: false,
            max_rows: (max_rows > 0).then_some(max_rows),
        };
        let sent = command.clone();
        let work = async move { driver.query(&sent, &options).await };
        let id = session_id(self);
        let done = move |this: &mut Self,
                         result: selisik_db::Result<Vec<QueryResult>>,
                         window: &mut Window,
                         cx: &mut Context<Self>| {
            if session_id(this) == id {
                this.finish_command(key, &command, result, window, cx);
            }
        };
        self.run(work, done, window, cx);
    }

    fn finish_command(
        &mut self,
        key: TabId,
        command: &str,
        result: selisik_db::Result<Vec<QueryResult>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(query) = self.query_mut(key) else {
            return;
        };
        let running = query.running.take();
        query.took = running.map(|running| running.started.elapsed());
        let entry = query.shell.as_mut().and_then(|shell| {
            shell.scroll.scroll_to_bottom();
            shell.entries.last_mut()
        });
        let results = match result {
            Ok(results) => results,
            Err(error) => {
                if let Some(entry) = entry {
                    entry.output = Some(error.to_string());
                    entry.failed = true;
                }
                if matches!(error, selisik_db::Error::Connect(_)) {
                    self.check_driver::<()>(Err(error), window, cx);
                }
                return cx.notify();
            }
        };
        if let Some(entry) = entry {
            let outputs: Vec<_> = results.iter().map(output).collect();
            entry.output = Some(outputs.join("\n"));
            entry.failed = results.iter().any(is_error);
        }
        self.record(command, &results, window, cx);
        self.after_commands(&results, window, cx);
        // Errors are only text. Earlier results stay.
        let good: Vec<_> = results.into_iter().filter(|r| !is_error(r)).collect();
        if let Some(query) = self.query_mut(key)
            && good.iter().any(|result| !result.data.rows.is_empty())
        {
            let mut all = std::mem::take(&mut query.results);
            all.extend(good.into_iter().filter(|r| !r.data.rows.is_empty()));
            let extra = all.len().saturating_sub(KEPT);
            all.drain(..extra);
            self.show_results(key, all, window, cx);
        }
    }

    /// Goes through the commands that were run.
    pub(crate) fn show_command(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = self.active_query_mut() else {
            return;
        };
        let text = query.text.clone();
        let editor = query.editor.clone();
        let shown = query
            .shell
            .as_mut()
            .and_then(|shell| shell.step(back, &text));
        if let Some(shown) = shown {
            editor.update(cx, |editor, cx| {
                let end = shown.len();
                editor.set_text(shown, window, cx);
                let state = editor.state.clone();
                state.update(cx, |state, cx| state.set_selected_range(end..end, cx));
            });
        }
    }

    pub(crate) fn render_shell(
        &self,
        query: &QueryTab,
        shell: &Shell,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme(cx);
        let accent = Hsla::from(theme.palette.primary.solid(11));
        let red = Hsla::from(theme.palette.red.solid(11));
        let size = crate::editor::font_size(cx);
        let lines = query.text.split('\n').count().max(1);
        let prompt = |text: String| {
            div()
                .flex_none()
                .font_weight(FontWeight::BOLD)
                .text_color(accent)
                .child(text)
        };
        let entries = shell.entries.iter().enumerate().map(|(index, entry)| {
            let text = entry.output.clone().unwrap_or_default();
            let (command, copied) = (entry.command.clone(), text.clone());
            div()
                .id(("shell-entry", index))
                .aria_label(format!("{} {}\n{text}", entry.prompt, entry.command))
                .child(
                    div()
                        .flex()
                        .gap(r(0.6))
                        .child(prompt(entry.prompt.clone()))
                        .child(div().min_w(px(0.)).child(entry.command.clone())),
                )
                .when(!text.is_empty(), |this| {
                    this.child(
                        div()
                            .when(entry.failed, |this| this.text_color(red))
                            .child(text),
                    )
                })
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        let copy = |label: &'static str, text: &str| {
                            let text = text.to_string();
                            Item::new(label, move |_, _, cx| {
                                let text = text.clone();
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                            })
                        };
                        let items = vec![
                            copy("Copy Output", &copied),
                            copy("Copy Command", &command),
                            Item::separator(),
                            Item::new("Clear", |this, _, cx| {
                                let query = this.active_query_mut();
                                if let Some(shell) = query.and_then(|q| q.shell.as_mut()) {
                                    shell.entries.retain(|entry| entry.output.is_none());
                                }
                                cx.notify();
                            }),
                        ];
                        this.open_context_menu(event.position, items, cx);
                    }),
                )
                .seen()
        });
        let input = div()
            .flex()
            .gap(r(0.6))
            .child(prompt(self.prompt()))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h(z(size * 1.5 * lines as f32))
                    .child(query.editor.clone()),
            )
            // Typed text would not run until the command is done.
            .when(query.running.is_some(), |this| this.opacity(0.5));
        let editor = query.editor.clone();
        div()
            .id("shell")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&shell.scroll)
            .p(r(0.6))
            .font_family(MONO)
            .text_size(z(size))
            .line_height(relative(1.5))
            .bg(Hsla::from(theme.editor_bg))
            .text_color(Hsla::from(theme.editor_fg))
            .on_click(move |_, window, cx| {
                editor.update(cx, |editor, cx| editor.focus(window, cx));
            })
            .children(entries)
            .child(input)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use selisik_db::{Field, Rows};

    fn result(names: &[&str], rows: Vec<Vec<Value>>) -> QueryResult {
        let field = |name: &&str| Field {
            name: name.to_string(),
            ..Field::default()
        };
        QueryResult {
            row_count: rows.len() as u64,
            data: Rows {
                fields: names.iter().map(field).collect(),
                rows,
            },
            affected_rows: None,
            command: String::new(),
            text: String::new(),
        }
    }

    #[test]
    fn prints_results() {
        let print = |names: &[&str], rows| output(&result(names, rows));
        assert_eq!(print(&["result"], vec![vec!["hello".into()]]), "hello");
        assert_eq!(print(&["result"], vec![vec![Value::Null]]), "null");
        assert_eq!(print(&["result"], vec![]), "[]");
        assert_eq!(
            print(&["result"], vec![vec!["a".into()], vec![2.into()]]),
            "[\n  \"a\",\n  2\n]"
        );
        assert_eq!(
            print(&["field", "value"], vec![vec!["a".into(), "1".into()]]),
            "{\n  \"a\": \"1\"\n}"
        );
        assert!(is_error(&result(&["error"], vec![vec!["ERR".into()]])));
    }

    #[test]
    fn goes_through_commands() {
        let mut shell = Shell {
            history: vec!["get a".into(), "get b".into()],
            ..Shell::default()
        };
        assert_eq!(shell.step(false, "typed"), None);
        assert_eq!(shell.step(true, "typed").as_deref(), Some("get b"));
        assert_eq!(shell.step(true, "get b").as_deref(), Some("get a"));
        assert_eq!(shell.step(true, "get a"), None);
        assert_eq!(shell.step(false, "get a").as_deref(), Some("get b"));
        assert_eq!(shell.step(false, "get b").as_deref(), Some("typed"));
        assert_eq!(shell.step(false, "typed"), None);
    }
}
