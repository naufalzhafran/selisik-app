//! The text editor for queries: colors, completion, and Vim keys if they are on.

use crate::complete::Completer;
use crate::highlight::{Highlighter, Strong};
use crate::home::MONO;
use crate::vim::{Effect, Mappings, Mode, Vim};
use crate::{State, ToggleComment};
use gpui_kit::base::input::{
    Diagnostic, DiagnosticSeverity, InputHighlighter, Redo, RopeExt as _, Undo,
};
use gpui_kit::component::input::{Editor, EditorState, InputEvent};
use gpui_kit::component::{Sizable as _, Size as Density};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::settings::Keymap;
use selisik_db::sql::Dialect;
use selisik_ui::Theme;
use selisik_ui::controls::*;
use selisik_ui::theme;
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum EditorEvent {
    Changed,
    /// The cursor or the selection changed.
    Moved,
    /// A command of Vim, such as `w`.
    Command(String),
    QuickSearch,
    /// Enter in the shell.
    Submit,
    /// Another command of the shell: the one before, or the one after.
    Earlier(bool),
    /// The right mouse button was pressed here.
    Menu(Point<Pixels>),
}

pub(crate) struct SqlEditor {
    pub state: Entity<EditorState>,
    pub vim: Option<Vim>,
    mappings: Mappings,
    /// Without line numbers, for the shell.
    plain: bool,
    colors: Rc<Cell<&'static Theme>>,
    /// The query that would run on its own.
    strong: Strong,
    last: Range<usize>,
    _events: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for SqlEditor {}

/// The size of the text in the editors, as the user chose it.
pub(crate) fn font_size(cx: &App) -> f32 {
    State::get(cx).settings().editor_font_size.clamp(6, 60) as f32
}

/// The name of a key for Vim, or `None` if it cannot be for Vim.
fn vim_name(key: &Keystroke) -> Option<String> {
    let modifiers = key.modifiers;
    if modifiers.platform || modifiers.function {
        return None;
    }
    let letter = key.key.chars().count() == 1;
    if modifiers.control {
        return (!modifiers.alt).then(|| format!("ctrl-{}", key.key));
    }
    if key.key == "space" {
        return Some(" ".into());
    }
    if letter {
        let typed = key
            .key_char
            .clone()
            .filter(|_| !modifiers.alt || !cfg!(target_os = "macos"));
        let shifted = match modifiers.shift {
            true => key.key.to_uppercase(),
            false => key.key.clone(),
        };
        return (!modifiers.alt).then_some(typed.unwrap_or(shifted));
    }
    (!modifiers.alt && !modifiers.shift).then(|| key.key.clone())
}

impl SqlEditor {
    pub fn new(
        text: &str,
        dialect: Option<Dialect>,
        completer: Completer,
        plain: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = Rc::new(Cell::new(theme(cx)));
        let own = colors.clone();
        let strong = Strong::default();
        let bold = strong.clone();
        let state = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .language("sql")
                .line_number(!plain)
                .soft_wrap(plain)
                .folding(false)
                .default_value(text.to_string());
            let highlighter = move |_: SharedString| -> Option<Box<dyn InputHighlighter>> {
                Some(Box::new(Highlighter::new(
                    dialect,
                    own.clone(),
                    bold.clone(),
                )))
            };
            state.set_highlighter_factory(Rc::new(move |name| highlighter(name.into())), cx);
            state.lsp_mut().completion_provider = Some(Rc::new(completer));
            state.set_context_menu_enabled(false);
            state
        });
        let events = vec![
            cx.subscribe(&state, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.emit(EditorEvent::Changed);
                }
            }),
            cx.observe(&state, |this, state, cx| {
                let now = state.read(cx).selected_range();
                if this.last != now {
                    this.last = now;
                    cx.emit(EditorEvent::Moved);
                }
                cx.notify();
            }),
            // Runs before the shortcuts, so that Vim can take keys that the
            // editor has other uses for.
            {
                let this = cx.weak_entity();
                cx.intercept_keystrokes(move |event, window, cx| {
                    let done = this.update(cx, |this, cx| this.key(&event.keystroke, window, cx));
                    if done.unwrap_or(false) {
                        cx.stop_propagation();
                    }
                })
            },
        ];
        Self {
            state,
            vim: None,
            mappings: Mappings::default(),
            plain,
            colors,
            strong,
            last: 0..0,
            _events: events,
        }
    }

    pub fn set_mappings(&mut self, mappings: Mappings) {
        self.mappings = mappings;
    }

    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).text().to_string()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.focus(window, cx));
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.state.focus_handle(cx).is_focused(window)
    }

    /// Replaces a part so that it can be undone in one step.
    pub fn replace(
        &self,
        range: Range<usize>,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |state, cx| {
            state.set_selected_range(range, cx);
            state.replace(text, window, cx);
            state.dismiss_completion_overlay(cx);
        });
    }

    pub fn set_text(&self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let length = self.state.read(cx).text().len();
        self.replace(0..length, text, window, cx);
        self.state
            .update(cx, |state, cx| state.set_selected_range(0..0, cx));
    }

    /// Marks the query that would run on its own.
    pub fn show_current(&mut self, range: Option<Range<usize>>, cx: &mut Context<Self>) {
        let range = range.unwrap_or_default();
        if *self.strong.borrow() != range {
            *self.strong.borrow_mut() = range;
            self.state.update(cx, |_, cx| cx.notify());
        }
    }

    pub fn show_error(&self, error: Option<(Range<usize>, SharedString)>, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            let text = state.text().clone();
            let length = text.len();
            if let Some(known) = state.diagnostics_mut() {
                if known.is_empty() && error.is_none() {
                    return;
                }
                known.reset(&text);
                if let Some((range, message)) = error {
                    let from = text.offset_to_position(range.start.min(length));
                    let to = text.offset_to_position(range.end.min(length));
                    let mark = Diagnostic::new(from..to, message);
                    known.push(mark.with_severity(DiagnosticSeverity::Error));
                }
            }
            cx.notify();
        });
    }

    /// Closes what is open over the text. Returns whether there was something.
    pub fn close_popups(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.state.update(cx, |state, cx| {
            if state.completion_menu_state().open {
                state.dismiss_completion_overlay(cx);
                true
            } else if state.search_session().is_active() {
                state.close_search(cx);
                state.focus(window, cx);
                true
            } else {
                false
            }
        })
    }

    /// Starts or ends the lines of the selection with `--`.
    pub fn toggle_comment(&self, mark: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text(cx);
        let selected = self.state.read(cx).selected_range();
        let start = text[..selected.start].rfind('\n').map_or(0, |at| at + 1);
        let end = text[selected.end..]
            .find('\n')
            .map_or(text.len(), |at| selected.end + at);
        let (new, change) = comment(&text[start..end], mark);
        let from = selected.start.saturating_add_signed(change).max(start);
        let length = new.len();
        self.replace(start..end, new, window, cx);
        self.state.update(cx, |state, cx| {
            let range = match selected.is_empty() {
                true => from..from,
                false => start..start + length,
            };
            state.set_selected_range(range, cx);
        });
    }

    /// Gives a key to Vim. Returns whether Vim used it.
    fn key(&mut self, key: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.is_focused(window, cx) {
            return false;
        }
        if self.plain && !self.state.read(cx).completion_menu_state().open {
            let modifiers = key.modifiers;
            let event = match key.key.as_str() {
                "enter" if !modifiers.modified() => Some(EditorEvent::Submit),
                "up" if modifiers.control => Some(EditorEvent::Earlier(true)),
                "down" if modifiers.control => Some(EditorEvent::Earlier(false)),
                _ => None,
            };
            if let Some(event) = event {
                cx.emit(event);
                return true;
            }
        }
        let Some(name) = vim_name(key) else {
            return false;
        };
        let state = self.state.read(cx);
        let (text, cursor) = (state.text().to_string(), state.cursor());
        let selected = state.selected_range();
        let clipboard = cx.read_from_clipboard().filter(|_| {
            let vim = self.vim.as_ref();
            vim.is_some_and(|vim| vim.pending.contains('"'))
        });
        let Some(vim) = &mut self.vim else {
            return false;
        };
        if let Some(text) = clipboard.and_then(|item| item.text()) {
            vim.clipboard = text;
        }
        // Selected with the mouse.
        if vim.mode == Mode::Normal && !selected.is_empty() {
            vim.select(selected, &text);
        }
        let Some(effects) = vim.key(&name, &text, cursor) else {
            cx.notify();
            return false;
        };
        let normal = vim.mode != Mode::Insert;
        for effect in effects {
            match effect {
                Effect::Undo => window.dispatch_action(Box::new(Undo), cx),
                Effect::Redo => window.dispatch_action(Box::new(Redo), cx),
                Effect::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                Effect::Run(command) => cx.emit(EditorEvent::Command(command)),
                Effect::QuickSearch => cx.emit(EditorEvent::QuickSearch),
                Effect::Edit(range, new, cursor) => {
                    self.replace(range, new, window, cx);
                    self.state.update(cx, |state, cx| {
                        state.set_selected_range(cursor..cursor, cx);
                    });
                }
                Effect::Move(to) => self.state.update(cx, |state, cx| {
                    state.set_selected_range(to..to, cx);
                }),
                Effect::Select(range, back) => self.state.update(cx, |state, cx| {
                    state.set_selected_range_with_direction(range, back, cx);
                }),
            }
        }
        if normal {
            self.state
                .update(cx, |state, cx| state.dismiss_completion_overlay(cx));
        }
        cx.notify();
        true
    }

    fn render_vim(&self, vim: &Vim, cx: &App) -> AnyElement {
        let theme = theme(cx);
        let normal = (theme.editor_gutter_bg, theme.editor_linenumber_active_fg);
        let ((bg, fg), name) = match vim.mode {
            Mode::Normal => (normal, "NORMAL"),
            Mode::Insert => (
                (
                    theme.editor_vim_panel_insert_bg,
                    theme.editor_vim_panel_insert_fg,
                ),
                "INSERT",
            ),
            Mode::Visual => (
                (
                    theme.editor_vim_panel_visual_bg,
                    theme.editor_vim_panel_visual_fg,
                ),
                "VISUAL",
            ),
            Mode::VisualLine => (
                (
                    theme.editor_vim_panel_visual_bg,
                    theme.editor_vim_panel_visual_fg,
                ),
                "VISUAL LINE",
            ),
        };
        let line = vim.line.clone();
        div()
            .id("vim-panel")
            .aria_label(line.clone().unwrap_or_else(|| name.into()))
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(z(22.))
            .px(r(0.6))
            .border_t_1()
            .border_color(Hsla::from(theme.editor_vim_panel_border))
            .bg(Hsla::from(bg))
            .text_color(Hsla::from(fg))
            .font_family(MONO)
            .text_size(z(11.))
            .child(line.unwrap_or_else(|| format!("--{name}--")))
            .child(vim.pending.clone())
            .seen()
    }
}

/// Lines with the mark in front of each, or without it if all of them have it.
/// Also returns how far the first line moved.
fn comment(lines: &str, mark: &str) -> (String, isize) {
    let text = |line: &&str| !line.trim().is_empty();
    let all = lines.split('\n').filter(text);
    let marked =
        all.clone().count() > 0 && all.clone().all(|line| line.trim_start().starts_with(mark));
    let indent = all.map(|line| line.len() - line.trim_start().len()).min();
    let indent = indent.unwrap_or(0);
    let mut change = None;
    let mut new = Vec::new();
    for line in lines.split('\n') {
        let own = line.len() - line.trim_start().len();
        let done = if marked {
            let rest = line[own..].strip_prefix(mark).unwrap_or(&line[own..]);
            format!("{}{}", &line[..own], rest.strip_prefix(' ').unwrap_or(rest))
        } else if line.trim().is_empty() && lines.contains('\n') {
            line.into()
        } else {
            format!(
                "{}{mark} {}",
                &line[..indent.min(own)],
                &line[indent.min(own)..]
            )
        };
        change.get_or_insert(done.len() as isize - line.len() as isize);
        new.push(done);
    }
    (new.join("\n"), change.unwrap_or(0))
}

impl Render for SqlEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.colors.set(theme(cx));
        let wanted = State::get(cx).settings().keymap == Keymap::Vim;
        if wanted != self.vim.is_some() {
            // The shell is for typing.
            let mode = if self.plain {
                Mode::Insert
            } else {
                Mode::Normal
            };
            self.vim = wanted.then(|| Vim::new(mode, self.mappings.clone()));
        }
        let theme = theme(cx);
        let size = font_size(cx);
        let focused = self.is_focused(window, cx);
        // The cursor of Vim covers a character, which shows through it.
        let vim = self.vim.as_ref();
        let block = vim.is_some_and(|vim| vim.mode != Mode::Insert && focused);
        let block = block.then(|| {
            let state = self.state.clone();
            let color = Hsla::from(theme.editor_fatcursor_bg).opacity(0.5);
            let width = z(size * 0.6);
            let paint = move |_: Bounds<Pixels>, (): (), window: &mut Window, cx: &mut App| {
                // Where the text was just drawn.
                if let Some((bounds, height)) = state.read(cx).cursor_layout() {
                    let width = width.to_pixels(window.rem_size());
                    let cell = Bounds::new(bounds.origin, gpui_kit::size(width, height));
                    window.paint_quad(fill(cell, color));
                }
            };
            canvas(|_, _, _| {}, paint).absolute().size_full()
        });
        let editor = Editor::new(&self.state)
            .appearance(false)
            .size_full()
            .text_size(z(size))
            .line_height(relative(1.5))
            .font_family(MONO)
            // Next to the prompt of the shell.
            .when(self.plain, |this| this.with_size(Density::XSmall));
        let panel = self.vim.as_ref().filter(|_| !self.plain);
        div()
            .key_context("SqlEditor")
            .size_full()
            .flex()
            .flex_col()
            .bg(Hsla::from(theme.editor_bg))
            .text_color(Hsla::from(theme.editor_fg))
            .when(!self.plain, |this| this.pt(z(14.)))
            .on_action(cx.listener(|this, _: &ToggleComment, window, cx| {
                this.toggle_comment("--", window, cx);
            }))
            .child(
                div()
                    .id("editor")
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .child(editor)
                    .children(block)
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|_, event: &MouseDownEvent, _, cx| {
                            cx.emit(EditorEvent::Menu(event.position));
                        }),
                    )
                    .seen(),
            )
            .children(panel.map(|vim| self.render_vim(vim, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::comment;
    use core::prelude::v1::test;

    #[test]
    fn toggles_comments() {
        let lines = "  select 1\n\n    from a";
        let (on, moved) = comment(lines, "--");
        assert_eq!((on.as_str(), moved), ("  -- select 1\n\n  --   from a", 3));
        assert_eq!(comment(&on, "--"), (lines.into(), -3));
        assert_eq!(comment("", "--").0, "-- ");
    }
}
