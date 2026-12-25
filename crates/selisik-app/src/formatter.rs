//! Formatting queries, and the dialog with the options for it.

use crate::editor::SqlEditor;
use crate::overlay::{Dialog, Item, Prompt};
use crate::{State, Workspace};
use gpui_kit::base::input;
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::query::Preset;
use selisik_db::TabId;
use selisik_db::format::{Case, Options, format};
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};
use std::rc::Rc;

pub(crate) struct FormatterForm {
    key: TabId,
    text: String,
    presets: Vec<Preset>,
    preset: Option<i64>,
    options: Options,
    preview: Entity<SqlEditor>,
}

#[derive(Clone, Copy)]
enum Number {
    TabWidth,
    ExpressionWidth,
    LinesBetween,
}

impl Number {
    fn of(self, options: &mut Options) -> &mut usize {
        match self {
            Self::TabWidth => &mut options.tab_width,
            Self::ExpressionWidth => &mut options.expression_width,
            Self::LinesBetween => &mut options.lines_between,
        }
    }

    fn most(self) -> usize {
        if let Self::ExpressionWidth = self {
            100
        } else {
            20
        }
    }
}

#[derive(Clone, Copy)]
enum Words {
    Keywords,
    Types,
    Functions,
}

impl Words {
    fn of(self, options: &mut Options) -> &mut Case {
        match self {
            Self::Keywords => &mut options.keyword_case,
            Self::Types => &mut options.type_case,
            Self::Functions => &mut options.function_case,
        }
    }
}

impl Workspace {
    fn presets(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Preset> {
        let presets = State::get(cx).database.presets();
        self.check(presets, window, cx).unwrap_or_default()
    }

    /// The preset from the configuration, or the first one.
    fn default_preset<'a>(&self, presets: &'a [Preset], cx: &App) -> Option<&'a Preset> {
        let name = State::get(cx)
            .config
            .text("ui.queryEditor.defaultFormatter");
        let found = presets.iter().find(|preset| preset.name == name);
        found.or(presets.first())
    }

    /// Formats the selection, or everything.
    pub(crate) fn format_query(
        &mut self,
        preset: Option<&Preset>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let presets = self.presets(window, cx);
        let preset = preset.or_else(|| self.default_preset(&presets, cx));
        let options = preset.map(|preset| Options::from_json(&preset.config));
        let dialect = self.session.as_ref().and_then(|s| s.driver.dialect());
        let (Some(dialect), Some(query)) = (dialect, self.active_query()) else {
            return;
        };
        let selected = query.editor.read(cx).state.read(cx).selected_range();
        let part = query.text.get(selected.clone());
        let part = part.filter(|part| !part.trim().is_empty());
        let new = format(
            dialect,
            part.unwrap_or(&query.text),
            &options.unwrap_or_default(),
        );
        let whole = part.is_none();
        let editor = query.editor.clone();
        editor.update(cx, |editor, cx| match whole {
            true => editor.set_text(new, window, cx),
            false => editor.replace(selected, new, window, cx),
        });
    }

    pub(crate) fn editor_menu(&mut self, cx: &mut Context<Self>) -> Vec<Item> {
        let Some(query) = self.active_query() else {
            return vec![];
        };
        fn act(label: &'static str, action: impl Action + Clone) -> Item {
            Item::new(label, move |this, window, cx| {
                this.focus_tab(window, cx);
                let action = action.clone();
                // Once the editor has the focus again.
                window.defer(cx, move |window, cx| {
                    window.dispatch_action(Box::new(action), cx);
                });
            })
        }
        let mac = cfg!(target_os = "macos");
        let fixed = |on_mac: &str, other: &str| Some(if mac { on_mac } else { other }.into());
        let editor = query.editor.read(cx).state.read(cx);
        let nothing = editor.selected_range().is_empty();
        let mut items = vec![
            act("Undo", input::Undo).shortcut(fixed("⌘Z", "Ctrl+Z")),
            act("Redo", input::Redo).shortcut(fixed("⇧⌘Z", "Ctrl+Shift+Z")),
            Item::separator(),
            act("Cut", input::Cut)
                .shortcut(fixed("⌘X", "Ctrl+X"))
                .disabled(nothing),
            act("Copy", input::Copy)
                .shortcut(fixed("⌘C", "Ctrl+C"))
                .disabled(nothing),
            act("Paste", input::Paste).shortcut(fixed("⌘V", "Ctrl+V")),
            act("Delete", input::Delete).disabled(nothing),
            Item::separator(),
            act("Select All", input::SelectAll).shortcut(fixed("⌘A", "Ctrl+A")),
        ];
        if query.shell.is_some() {
            return items;
        }
        items.push(act("Find & Replace", input::Replace).shortcut(fixed("⌘F", "Ctrl+F")));
        let saved = query.saved.is_some();
        let sql = self
            .session
            .as_ref()
            .is_some_and(|s| s.driver.dialect().is_some());
        if sql {
            let presets = State::get(cx).database.presets().unwrap_or_default();
            let current = self.default_preset(&presets, cx).map(|preset| preset.id);
            let mut choices = vec![
                Item::new("Format with current config", |this, window, cx| {
                    this.format_query(None, window, cx);
                })
                .shortcut(fixed("⇧⌘F", "Ctrl+Shift+F")),
                Item::separator(),
            ];
            choices.extend(presets.into_iter().map(|preset| {
                let mark = if Some(preset.id) == current { " *" } else { "" };
                Item::new(format!("{}{mark}", preset.name), move |this, window, cx| {
                    this.format_query(Some(&preset), window, cx);
                })
            }));
            items.extend([
                Item::separator(),
                Item::submenu("Format Query", choices),
                Item::new("Open Query Formatter", |this, window, cx| {
                    this.open_formatter(window, cx);
                }),
            ]);
        }
        if saved {
            items.push(Item::separator());
            items.push(Item::new("View Edit History", |this, window, cx| {
                this.open_versions(window, cx);
            }));
        }
        items
    }

    fn open_formatter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let presets = self.presets(window, cx);
        let chosen = self.default_preset(&presets, cx);
        let (preset, options) = (
            chosen.map(|preset| preset.id),
            chosen.map(|preset| Options::from_json(&preset.config)),
        );
        let (Some(session), Some(query)) = (&self.session, self.active_query()) else {
            return;
        };
        let (key, text) = (query.key, query.text.clone());
        let (dialect, completer) = (session.driver.dialect(), session.completer.clone());
        let preview = cx.new(|cx| {
            let editor = SqlEditor::new("", dialect, completer, false, window, cx);
            let state = editor.state.clone();
            state.update(cx, |state, cx| state.set_readonly(true, cx));
            editor
        });
        let form = FormatterForm {
            key,
            text,
            presets,
            preset,
            options: options.unwrap_or_default(),
            preview,
        };
        self.open_dialog(Dialog::Formatter(form), window, cx);
        self.show_preview(window, cx);
    }

    fn formatter(&mut self) -> Option<&mut FormatterForm> {
        match &mut self.dialog {
            Some(Dialog::Formatter(form)) => Some(form),
            _ => None,
        }
    }

    fn formatted(&self) -> Option<String> {
        let Some(Dialog::Formatter(form)) = &self.dialog else {
            return None;
        };
        let dialect = self.session.as_ref()?.driver.dialect()?;
        Some(format(dialect, &form.text, &form.options))
    }

    fn show_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.formatted() else {
            return;
        };
        if let Some(form) = self.formatter() {
            let state = form.preview.read(cx).state.clone();
            state.update(cx, |state, cx| state.set_value(text, window, cx));
        }
        cx.notify();
    }

    fn change_options(
        &mut self,
        change: impl FnOnce(&mut Options),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = self.formatter() {
            change(&mut form.options);
        }
        self.show_preview(window, cx);
    }

    fn choose_preset(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(form) = self.formatter() {
            let found = form.presets.iter().find(|preset| preset.id == id);
            if let Some(found) = found {
                form.options = Options::from_json(&found.config);
                form.preset = Some(id);
            }
        }
        self.show_preview(window, cx);
    }

    /// Puts the formatted text into the editor.
    pub(crate) fn apply_formatter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(text), Some(form)) = (self.formatted(), self.formatter()) else {
            return;
        };
        let key = form.key;
        self.close_dialog(window, cx);
        if let Some(query) = self.query(key) {
            let editor = query.editor.clone();
            editor.update(cx, |editor, cx| editor.set_text(text, window, cx));
        }
    }

    fn save_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.formatter() else {
            return;
        };
        let Some(id) = form.preset else {
            return;
        };
        let config = form.options.to_json();
        let saved = State::get(cx).database.update_preset(id, &config);
        if self.check(saved, window, cx).is_none() {
            return;
        }
        let presets = self.presets(window, cx);
        if let Some(form) = self.formatter() {
            form.presets = presets;
        }
        self.toast(Tone::Success, "Updating preset complete", window, cx);
    }

    /// Asks for a name, then comes back to the formatter.
    fn ask_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Formatter(form)) = self.dialog.take() else {
            return;
        };
        let form = Rc::new(std::cell::RefCell::new(Some(form)));
        let back = form.clone();
        let prompt = Prompt {
            title: "Add New Preset".into(),
            warning: None,
            label: "Name",
            input: cx.new(|cx| InputState::new(window, cx)),
            yes: "Add Preset",
            submit: Rc::new(move |this, name, window, cx| {
                if name.is_empty() {
                    return Err("Name is required".into());
                }
                let Some(mut form) = form.borrow_mut().take() else {
                    return Ok(());
                };
                let config = form.options.to_json();
                let added = State::get(cx).database.add_preset(&name, &config);
                if let Some(id) = this.check(added, window, cx) {
                    form.preset = Some(id);
                    form.presets = this.presets(window, cx);
                    this.toast(Tone::Success, "Add new preset complete", window, cx);
                }
                this.open_dialog(Dialog::Formatter(form), window, cx);
                Ok(())
            }),
            other: Some((
                "Back",
                Rc::new(move |this, _, window, cx| {
                    if let Some(form) = back.borrow_mut().take() {
                        this.open_dialog(Dialog::Formatter(form), window, cx);
                    }
                    Ok(())
                }),
            )),
            error: None,
        };
        self.open_dialog(Dialog::Prompt(prompt), window, cx);
    }

    fn ask_delete_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.formatter().and_then(|form| form.preset) else {
            return;
        };
        let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let deleted = State::get(cx).database.delete_preset(id);
            if this.check(deleted, window, cx).is_some() {
                let text = "Formatter Configuration successfully deleted";
                this.toast(Tone::Success, text, window, cx);
            }
            this.open_formatter(window, cx);
        };
        let title = "Are you sure you want to delete this configuation?";
        self.confirm(
            title,
            "This change cannot be undone",
            "Delete",
            run,
            window,
            cx,
        );
    }

    pub(crate) fn formatter_buttons(
        &self,
        form: &FormatterForm,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let preset = form.presets.iter().find(|p| Some(p.id) == form.preset);
        let own = preset.is_some_and(|preset| !preset.built_in);
        let delete = own.then(|| {
            button("formatter-delete", "Delete Config", ButtonKind::Flat, cx)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.ask_delete_preset(window, cx);
                }))
                .seen()
        });
        let save = own.then(|| {
            button("formatter-save", "Save Preset", ButtonKind::Flat, cx)
                .on_click(cx.listener(|this, _, window, cx| this.save_preset(window, cx)))
                .seen()
        });
        let clipboard = button("formatter-copy", "Copy to Clipboard", ButtonKind::Flat, cx)
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(text) = this.formatted() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    this.toast(Tone::Success, "Copied to the clipboard", window, cx);
                }
            }))
            .seen();
        delete.into_iter().chain(save).chain([clipboard]).collect()
    }

    pub(crate) fn render_formatter(
        &self,
        form: &FormatterForm,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme(cx);
        let mut options = form.options.clone();
        let name = form.presets.iter().find(|p| Some(p.id) == form.preset);
        let name = name.map(|preset| preset.name.clone()).unwrap_or_default();
        let presets = |this: &Self, _: &mut Window, _: &mut Context<Self>| {
            let Some(Dialog::Formatter(form)) = &this.dialog else {
                return vec![];
            };
            let items = form.presets.iter().map(|preset| {
                let id = preset.id;
                Item::new(
                    preset.name.clone(),
                    move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        this.choose_preset(id, window, cx);
                    },
                )
                .checked(Some(id) == form.preset)
            });
            items.collect()
        };
        let add = hint_button(
            "formatter-add",
            icons::ADD,
            "Add New Preset",
            "Add New Preset",
            18.,
            cx,
        )
        .on_click(cx.listener(|this, _, window, cx| this.ask_preset(window, cx)))
        .seen();
        let mut rows = vec![
            div()
                .flex_none()
                .child(labeled(
                    "Preset",
                    div()
                        .flex()
                        .items_center()
                        .gap(r(0.4))
                        .child(self.select("formatter-preset", name, presets, cx))
                        .child(add),
                ))
                .into_any_element(),
        ];
        let row = |label: &'static str, field: AnyElement| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(r(0.6))
                .min_h(z(28.))
                .child(label)
                .child(field)
                .into_any_element()
        };
        let toggle = |id: &'static str,
                      label: &'static str,
                      on: bool,
                      change: fn(&mut Options),
                      cx: &mut Context<Self>| {
            let field = switch(id, label, on, cx)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.change_options(change, window, cx);
                }))
                .seen();
            row(label, field)
        };
        let mut number = |label: &'static str, which: Number, cx: &mut Context<Self>| {
            let value = *which.of(&mut options);
            let step = |glyph: char, name: &'static str, by: isize, cx: &mut Context<Self>| {
                let id = SharedString::from(format!("{label} {name}"));
                icon_button(id, glyph, name, 14., cx)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let change = |options: &mut Options| {
                            let value = which.of(options);
                            let new = value.saturating_add_signed(by);
                            *value = new.clamp(1, which.most());
                        };
                        this.change_options(change, window, cx);
                    }))
                    .seen()
            };
            let field = div()
                .flex()
                .items_center()
                .gap(r(0.2))
                .child(step(icons::REMOVE, "Less", -1, cx))
                .child(div().w(z(26.)).text_center().child(value.to_string()))
                .child(step(icons::ADD, "More", 1, cx));
            row(label, field.into_any_element())
        };
        rows.push(toggle(
            "format-tabs",
            "Use Tabs",
            form.options.use_tabs,
            |options| options.use_tabs = !options.use_tabs,
            cx,
        ));
        rows.push(number("Tab Width", Number::TabWidth, cx));
        let mut cases = form.options.clone();
        for (id, label, which) in [
            ("format-keywords", "Keyword Case", Words::Keywords),
            ("format-types", "Data Type Case", Words::Types),
            ("format-functions", "Function Case", Words::Functions),
        ] {
            let now = *which.of(&mut cases);
            let choices = move |_: &Self, _: &mut Window, _: &mut Context<Self>| {
                let items = Case::ALL.into_iter().map(|case| {
                    Item::new(
                        case.id(),
                        move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                            this.change_options(|options| *which.of(options) = case, window, cx);
                        },
                    )
                });
                items.collect()
            };
            let select = div().w(r(8.)).child(self.select(id, now.id(), choices, cx));
            rows.push(row(label, select.into_any_element()));
        }
        rows.push(number("Expression Width", Number::ExpressionWidth, cx));
        rows.push(number("Lines Between Queries", Number::LinesBetween, cx));
        rows.push(toggle(
            "format-operators",
            "Logical Operator New Line",
            form.options.operator_first,
            |options| options.operator_first = !options.operator_first,
            cx,
        ));
        rows.push(toggle(
            "format-semicolon",
            "New Line Before Semicolon",
            form.options.newline_before_semicolon,
            |options| options.newline_before_semicolon = !options.newline_before_semicolon,
            cx,
        ));
        rows.push(toggle(
            "format-dense",
            "Dense Operators",
            form.options.dense_operators,
            |options| options.dense_operators = !options.dense_operators,
            cx,
        ));
        div()
            .flex()
            .gap(r(1.2))
            .h(r(30.))
            .child(
                div()
                    .id("formatter-options")
                    .flex_none()
                    .w(r(19.))
                    .flex()
                    .flex_col()
                    .gap(r(0.3))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .rounded(z(6.))
                    .border_1()
                    .border_color(Hsla::from(theme.palette.gray.alpha(5)))
                    .overflow_hidden()
                    .child(form.preview.clone()),
            )
            .into_any_element()
    }
}
