//! What is drawn over the window: menus, dialogs and notifications.

use crate::connections::MoveTarget;
use crate::exporting::ExportForm;
use crate::formatter::FormatterForm;
use crate::import_connections::ConnectionImport;
use crate::lock::PinForm;
use crate::picture::PictureForm;
use crate::query::{ParamsForm, SaveQuery};
use crate::table::ColumnsForm;
use crate::value_editor::ValueEditor;
use crate::versions::Versions;
use crate::{State, Workspace};
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::ConnectionKind;
use selisik_ui::controls::*;
use selisik_ui::{icons, metrics, theme};
use std::rc::Rc;
use std::time::Duration;

pub(crate) type Run = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;
pub(crate) type PromptSubmit =
    Rc<dyn Fn(&mut Workspace, String, &mut Window, &mut Context<Workspace>) -> Result<(), String>>;

/// One line of a menu.
#[derive(Clone, Default)]
pub(crate) struct Item {
    label: SharedString,
    icon: Option<char>,
    shortcut: Option<String>,
    /// Why it is off, or how it differs.
    hint: Option<SharedString>,
    checked: Option<bool>,
    disabled: bool,
    danger: bool,
    heading: bool,
    run: Option<Run>,
    items: Vec<Item>,
}

impl Item {
    pub fn new(
        label: impl Into<SharedString>,
        run: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            run: Some(Rc::new(run)),
            ..Self::default()
        }
    }

    pub fn separator() -> Self {
        Self::default()
    }

    pub fn heading(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            heading: true,
            ..Self::default()
        }
    }

    pub fn submenu(label: impl Into<SharedString>, items: Vec<Self>) -> Self {
        Self {
            label: label.into(),
            items,
            ..Self::default()
        }
    }

    pub fn icon(mut self, icon: char) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn shortcut(mut self, shortcut: Option<String>) -> Self {
        self.shortcut = shortcut;
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Turns the item off if there is a reason to.
    pub fn off(mut self, reason: Option<String>) -> Self {
        self.disabled |= reason.is_some();
        self.hint = reason.map(Into::into);
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

pub(crate) enum MenuPlace {
    Point(Point<Pixels>),
    /// Below the button with this id, which draws it.
    Button(SharedString),
}

pub(crate) struct OpenMenu {
    pub(crate) place: MenuPlace,
    pub(crate) items: Vec<Item>,
    /// Which submenu is open.
    open: Option<usize>,
}

pub(crate) struct Confirm {
    pub title: SharedString,
    pub message: SharedString,
    pub yes: SharedString,
    pub danger: bool,
    pub run: Run,
}

/// Asks for one line of text.
pub(crate) struct Prompt {
    pub title: SharedString,
    pub warning: Option<&'static str>,
    pub label: &'static str,
    pub input: Entity<InputState>,
    pub yes: &'static str,
    /// Closes the dialog, unless it returns what is wrong.
    pub submit: PromptSubmit,
    /// Another thing to do with the text.
    pub other: Option<(&'static str, PromptSubmit)>,
    pub error: Option<String>,
}

pub(crate) struct AddDatabase {
    pub name: Entity<InputState>,
    pub charsets: Vec<String>,
    pub charset: String,
    pub collations: Vec<String>,
    pub collation: String,
    pub error: Option<String>,
}

pub(crate) struct SaveOpen {
    pub name: Entity<InputState>,
    pub color: String,
    pub remember_password: bool,
    pub folder: Option<i64>,
    pub error: Option<String>,
}

pub(crate) enum Dialog {
    Confirm(Confirm),
    Prompt(Prompt),
    TypePicker {
        filter: Entity<InputState>,
        selected: ConnectionKind,
    },
    AddDatabase(AddDatabase),
    /// Saves the open connection, or changes how it is saved.
    Save(SaveOpen),
    Move(MoveTarget, Option<i64>),
    Hidden,
    /// Which columns a table shows.
    Columns(ColumnsForm),
    /// One value of a table.
    Value(ValueEditor),
    /// The values of placeholders in a query.
    Params(ParamsForm),
    SaveQuery(SaveQuery),
    Formatter(FormatterForm),
    /// The edit history of a saved query.
    Versions(Versions),
    Appearance,
    /// The keyboard shortcuts, and a search for them.
    Shortcuts(Entity<InputState>),
    Pin(PinForm),
    /// Imports saved connections.
    Connections(ConnectionImport),
    /// A diagram as an image.
    Picture(PictureForm),
    /// How a table or query is written to a file.
    Export(ExportForm),
    Lost(String),
    About,
}

pub(crate) struct Toast {
    id: u64,
    tone: Tone,
    title: Option<&'static str>,
    text: SharedString,
    buttons: Vec<(&'static str, Run)>,
}

/// The names of the database types.
pub(crate) fn kind_name(kind: ConnectionKind) -> &'static str {
    match kind {
        ConnectionKind::Postgres => "PostgreSQL",
        ConnectionKind::Mysql => "MySQL",
        ConnectionKind::Mariadb => "MariaDB",
        ConnectionKind::Sqlite => "SQLite",
        ConnectionKind::Redis => "Redis",
    }
}

fn matching_kinds(filter: &str) -> Vec<ConnectionKind> {
    let filter = filter.trim().to_lowercase();
    let mut kinds: Vec<_> = ConnectionKind::ALL.into();
    kinds.retain(|kind| kind_name(*kind).to_lowercase().contains(&filter));
    kinds.sort_by_key(|kind| kind_name(*kind));
    kinds
}

impl Workspace {
    pub(crate) fn open_context_menu(
        &mut self,
        position: Point<Pixels>,
        items: Vec<Item>,
        cx: &mut Context<Self>,
    ) {
        self.menu = Some(OpenMenu {
            place: MenuPlace::Point(position),
            items,
            open: None,
        });
        cx.notify();
    }

    /// Adds a menu to a button, below it.
    pub(crate) fn menu_is_open(&self, id: &str) -> bool {
        self.menu.as_ref().is_some_and(
            |menu| matches!(&menu.place, MenuPlace::Button(button) if button.as_ref() == id),
        )
    }

    pub(crate) fn with_menu(
        &self,
        id: impl Into<SharedString>,
        button: Stateful<Div>,
        items: impl Fn(&Self, &mut Window, &mut Context<Self>) -> Vec<Item> + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = id.into();
        let own = id.clone();
        let button = button.on_click(cx.listener(move |this, _, window, cx| {
            let items = items(this, window, cx);
            this.menu = Some(OpenMenu {
                place: MenuPlace::Button(own.clone()),
                items,
                open: None,
            });
            cx.notify();
        }));
        let open = self
            .menu
            .as_ref()
            .filter(|menu| matches!(&menu.place, MenuPlace::Button(button) if *button == id));
        let menu = open.map(|menu| {
            // Has no size, so that the button stays where it is.
            div().h(px(0.)).child(
                deferred(
                    anchored()
                        .snap_to_window_with_margin(px(4.))
                        .child(self.render_menu(menu, r(34.).into(), cx)),
                )
                .with_priority(4),
            )
        });
        div().flex().flex_col().child(button.seen()).children(menu)
    }

    fn render_menu(
        &self,
        menu: &OpenMenu,
        max_height: AbsoluteLength,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let submenu = menu.open.map(|open| (open, &menu.items[open]));
        div()
            .flex()
            .items_start()
            .child(self.render_menu_items(&menu.items, None, max_height, cx))
            .children(submenu.map(|(index, submenu)| {
                self.render_menu_items(&submenu.items, Some(index), max_height, cx)
            }))
            .into_any_element()
    }

    fn render_menu_items(
        &self,
        items: &[Item],
        parent: Option<usize>,
        max_height: AbsoluteLength,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme(cx);
        let gray = &theme.palette.gray;
        let rows = items.iter().enumerate().map(|(index, item)| {
            let line = item.run.is_none() && item.items.is_empty() && !item.heading;
            if line {
                return div()
                    .my(r(0.3))
                    .h(px(1.))
                    .bg(Hsla::from(gray.solid(6)))
                    .into_any_element();
            }
            if item.heading {
                return div()
                    .px(r(0.8))
                    .h(z(24.))
                    .flex()
                    .items_center()
                    .text_size(z(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(Hsla::from(gray.solid(10)))
                    .child(item.label.clone())
                    .into_any_element();
            }
            let fg = match (item.disabled, item.danger) {
                (true, _) => gray.solid(10),
                (_, true) => theme.palette.red.solid(11),
                _ => theme.menu_fg,
            };
            let open = parent.is_none() && self.menu.as_ref().and_then(|m| m.open) == Some(index);
            let hover = Hsla::from(theme.menu_bg_hover);
            let run = item.run.clone();
            let id = match parent {
                Some(parent) => format!("menu-{parent}-{index}"),
                None => format!("menu-{index}"),
            };
            div()
                .id(SharedString::from(id))
                .role(Role::MenuItem)
                .aria_label(item.label.clone())
                .flex()
                .items_center()
                .px(r(0.8))
                .min_h(z(28.))
                .whitespace_nowrap()
                .text_color(Hsla::from(fg))
                .when(open, |this| this.bg(hover))
                .children(item.checked.map(|checked| {
                    let mark = checked.then(|| icon(icons::CHECK).text_size(z(16.)));
                    div().w(z(22.)).children(mark)
                }))
                .children(item.icon.map(|glyph| {
                    icon(glyph)
                        .text_size(z(18.))
                        .mr(r(0.4))
                        .opacity(if item.danger { 1. } else { 0.6 })
                }))
                .child(div().flex_1().child(item.label.clone()))
                .children(item.shortcut.clone().map(|keys| {
                    div()
                        .ml(r(1.))
                        .text_color(Hsla::from(gray.solid(10)))
                        .child(keys)
                }))
                .when(!item.items.is_empty(), |this| {
                    this.child(icon(icons::KEYBOARD_ARROW_RIGHT).opacity(0.6).ml(r(0.4)))
                })
                .children(
                    item.hint
                        .clone()
                        .map(|hint| div().ml(r(0.8)).text_size(r(0.8)).child(hint)),
                )
                .when(!item.disabled, |this| {
                    this.cursor_pointer()
                        .hover(move |style| style.bg(hover))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if let Some(menu) = &mut this.menu
                                && *hovered
                                && parent.is_none()
                            {
                                let open = (!menu.items[index].items.is_empty()).then_some(index);
                                if menu.open != open {
                                    menu.open = open;
                                    cx.notify();
                                }
                            }
                        }))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(run) = &run {
                                this.menu = None;
                                run(this, window, cx);
                            } else if let Some(menu) = &mut this.menu {
                                menu.open = Some(index);
                            }
                            cx.notify();
                        }))
                })
                .seen()
        });
        div()
            .id(("menu", parent.map_or(0, |parent| parent + 1)))
            .occlude()
            .min_w(z(150.))
            .max_h(max_height)
            .overflow_y_scroll()
            .py(r(0.3))
            .rounded(metrics::RADIUS_MENU)
            .border_1()
            .border_color(Hsla::from(gray.solid(6)))
            .bg(Hsla::from(theme.menu_bg))
            .text_color(Hsla::from(theme.menu_fg))
            .text_size(r(0.9))
            .font_weight(FontWeight::NORMAL)
            .shadow_lg()
            .children(rows)
            .into_any_element()
    }

    pub(crate) fn toast(
        &mut self,
        tone: Tone,
        text: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toast_with(tone, text, vec![], window, cx);
    }

    /// Puts a title with the logo above the text of the newest notification.
    pub(crate) fn title_last_toast(&mut self, title: &'static str) {
        if let Some(toast) = self.toasts.last_mut() {
            toast.title = Some(title);
        }
    }

    pub(crate) fn close_titled_toasts(&mut self) {
        self.toasts.retain(|toast| toast.title.is_none());
    }

    /// Shows a notification. One with buttons stays until it is closed.
    pub(crate) fn toast_with(
        &mut self,
        tone: Tone,
        text: impl Into<SharedString>,
        buttons: Vec<(&'static str, Run)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.next_toast += 1;
        let id = self.next_toast;
        // Good news does not wait for an answer.
        let stays = !buttons.is_empty() && tone != Tone::Success;
        let time = if buttons.is_empty() { 2300 } else { 8000 };
        self.toasts.push(Toast {
            id,
            tone,
            title: None,
            text: text.into(),
            buttons,
        });
        cx.notify();
        if stays {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let timer = cx.background_executor().timer(Duration::from_millis(time));
            timer.await;
            this.update(cx, |this, cx| {
                this.toasts.retain(|toast| toast.id != id);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Returns the value, or shows what went wrong with saved data.
    pub(crate) fn check<T>(
        &mut self,
        result: selisik_core::Result<T>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                tracing::error!("{error}");
                self.toast(Tone::Danger, error.to_string(), window, cx);
                None
            }
        }
    }

    pub(crate) fn confirm(
        &mut self,
        title: impl Into<SharedString>,
        message: impl Into<SharedString>,
        yes: impl Into<SharedString>,
        run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialog = Dialog::Confirm(Confirm {
            title: title.into(),
            message: message.into(),
            yes: yes.into(),
            danger: true,
            run: Rc::new(run),
        });
        self.open_dialog(dialog, window, cx);
    }

    pub(crate) fn open_dialog(
        &mut self,
        dialog: Dialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(&self.dialog, Some(Dialog::Pin(form)) if form.stays()) {
            // Has to be answered first.
            return;
        }
        self.menu = None;
        self.quick_search = None;
        let input = match &dialog {
            Dialog::Shortcuts(search) => Some(search),
            Dialog::Pin(form) => Some(&form.first),
            Dialog::Prompt(prompt) => Some(&prompt.input),
            Dialog::TypePicker { filter, .. } => Some(filter),
            Dialog::AddDatabase(form) => Some(&form.name),
            Dialog::Save(form) => Some(&form.name),
            Dialog::Columns(form) => Some(&form.filter),
            Dialog::SaveQuery(form) => Some(&form.title),
            Dialog::Params(form) => form.inputs.first().map(|(_, input)| input),
            _ => None,
        };
        if let Dialog::Value(form) = &dialog {
            form.input.update(cx, |input, cx| input.focus(window, cx));
            self.dialog = Some(dialog);
            cx.notify();
            return;
        }
        match input {
            Some(input) => input.update(cx, |input, cx| input.focus(window, cx)),
            None => self.dialog_focus.focus(window, cx),
        }
        self.dialog = Some(dialog);
        cx.notify();
    }

    pub(crate) fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog = None;
        self.focus_tab(window, cx);
        cx.notify();
    }

    pub(crate) fn pick_type(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.form.as_ref().map(|form| form.draft.kind);
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search connection types"));
        // The list follows what is typed.
        cx.observe(&filter, |this, filter, cx| {
            let kinds = matching_kinds(&filter.read(cx).value());
            if let Some(Dialog::TypePicker { selected, .. }) = &mut this.dialog
                && !kinds.contains(selected)
                && let Some(first) = kinds.first()
            {
                *selected = *first;
            }
            cx.notify();
        })
        .detach();
        let selected = selected.unwrap_or_else(|| matching_kinds("")[0]);
        self.open_dialog(Dialog::TypePicker { filter, selected }, window, cx);
    }

    pub(crate) fn dialog_move(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(Dialog::TypePicker { filter, selected }) = &mut self.dialog else {
            return;
        };
        let kinds = matching_kinds(&filter.read(cx).value());
        let Some(index) = kinds.iter().position(|kind| kind == selected) else {
            return;
        };
        let count = kinds.len();
        *selected = kinds[(index + if down { 1 } else { count - 1 }) % count];
        cx.notify();
    }

    /// Does what the main button of the dialog does.
    pub(crate) fn accept_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.dialog {
            Some(Dialog::Confirm(confirm)) => {
                let run = confirm.run.clone();
                self.close_dialog(window, cx);
                run(self, window, cx);
            }
            Some(Dialog::Prompt(prompt)) => {
                let submit = prompt.submit.clone();
                self.submit_prompt(submit, window, cx);
            }
            Some(Dialog::TypePicker { filter, selected }) => {
                let kind = *selected;
                if matching_kinds(&filter.read(cx).value()).contains(&kind) {
                    self.close_dialog(window, cx);
                    self.choose_kind(kind, window, cx);
                }
            }
            Some(Dialog::AddDatabase(_)) => self.add_database(window, cx),
            Some(Dialog::Save(_)) => self.save_open_connection(window, cx),
            Some(Dialog::Move(target, folder)) => {
                let (target, folder) = (target.clone(), *folder);
                self.close_dialog(window, cx);
                self.move_to_folder(target, folder, window, cx);
            }
            Some(Dialog::Columns(_)) => self.apply_columns(window, cx),
            Some(Dialog::Value(_)) => self.apply_value(true, window, cx),
            Some(Dialog::Params(_)) => self.submit_params(window, cx),
            Some(Dialog::SaveQuery(_)) => self.submit_query(window, cx),
            Some(Dialog::Formatter(_)) => self.apply_formatter(window, cx),
            Some(Dialog::Versions(_)) => self.ask_restore(window, cx),
            Some(Dialog::Export(_)) => self.submit_export(window, cx),
            Some(Dialog::Picture(_)) => self.save_picture(window, cx),
            Some(Dialog::Lost(_)) => {
                self.close_dialog(window, cx);
                self.reconnect(window, cx);
            }
            Some(Dialog::Pin(_)) => self.submit_pin(window, cx),
            Some(Dialog::Connections(_)) => self.submit_connection_import(window, cx),
            Some(Dialog::Shortcuts(_)) => {}
            Some(Dialog::Hidden | Dialog::Appearance | Dialog::About) => {
                self.close_dialog(window, cx)
            }
            None => {}
        }
    }

    fn submit_prompt(&mut self, submit: PromptSubmit, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Prompt(prompt)) = &self.dialog else {
            return;
        };
        let text = prompt.input.read(cx).value().trim().to_string();
        let before = self.dialog.take();
        let result = submit(self, text, window, cx);
        // The action may have opened the next dialog.
        if self.dialog.is_none() {
            match (result, before) {
                (Err(message), Some(Dialog::Prompt(mut prompt))) => {
                    prompt.error = Some(message);
                    self.dialog = Some(Dialog::Prompt(prompt));
                }
                _ => self.close_dialog(window, cx),
            }
        }
        cx.notify();
    }

    /// Escape: closes what is on top.
    pub(crate) fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
        } else if matches!(self.dialog, Some(Dialog::Lost(_)))
            || matches!(&self.dialog, Some(Dialog::Pin(form)) if form.stays())
        {
            // Has to be answered.
        } else if self.dialog.is_some() {
            self.close_dialog(window, cx);
        } else if self.quick_search.take().is_some() || self.renaming.take().is_some() {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn render_overlays(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut layers = Vec::new();
        if self.quick_search.is_some() {
            let search = self.render_quick_search(cx);
            layers.push(deferred(search).with_priority(1).into_any_element());
        }
        if let Some(dialog) = &self.dialog {
            let dialog = self.render_dialog(dialog, window, cx);
            layers.push(deferred(dialog).with_priority(2).into_any_element());
        }
        if let Some(menu) = &self.menu {
            let backdrop = div()
                .id("menu-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    cx.notify();
                }));
            layers.push(deferred(backdrop).with_priority(3).into_any_element());
            if let MenuPlace::Point(position) = menu.place {
                let menu = anchored()
                    .position(position)
                    .snap_to_window_with_margin(px(4.))
                    .child(self.render_menu(
                        menu,
                        (window.viewport_size().height * 0.9).into(),
                        cx,
                    ));
                layers.push(deferred(menu).with_priority(4).into_any_element());
            }
        }
        if !self.toasts.is_empty() || !self.exports.is_empty() {
            let toasts = self.render_toasts(cx);
            layers.push(deferred(toasts).with_priority(5).into_any_element());
        }
        layers
    }

    fn render_toasts(&self, cx: &mut Context<Self>) -> AnyElement {
        let exports = self.render_exports(cx);
        let theme = theme(cx);
        let toasts = self.toasts.iter().map(|toast| {
            let id = toast.id;
            let color = match toast.tone {
                Tone::Plain => theme.notif_fg,
                Tone::Info => theme.notif_info_fg,
                Tone::Success => theme.notif_success_fg,
                Tone::Warning => theme.notif_warning_fg,
                Tone::Danger => theme.notif_error_fg,
            };
            let buttons = toast
                .buttons
                .iter()
                .enumerate()
                .map(|(index, (name, run))| {
                    let run = run.clone();
                    let kind = match index + 1 == toast.buttons.len() && toast.title.is_none() {
                        true => ButtonKind::Primary,
                        false => ButtonKind::Flat,
                    };
                    small(button(("toast-button", index), *name, kind, cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.toasts.retain(|toast| toast.id != id);
                            run(this, window, cx);
                            cx.notify();
                        }))
                        .seen()
                });
            div()
                .id(("toast", id))
                .aria_label(match toast.title {
                    Some(title) => format!("{title} {}", toast.text).into(),
                    None => toast.text.clone(),
                })
                .occlude()
                .relative()
                .max_w(z(360.))
                .p(r(1.))
                .pr(r(1.8))
                .rounded(z(4.))
                .bg(Hsla::from(theme.notif_bg))
                .text_color(Hsla::from(color))
                .shadow_lg()
                .children(toast.title.map(|title| {
                    div()
                        .flex()
                        .items_center()
                        .gap(r(0.5))
                        .mb(r(0.35))
                        .text_size(r(1.25))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(img(icons::LOGO).size(r(1.5)))
                        .child(title)
                }))
                .child(toast.text.clone())
                .when(!toast.buttons.is_empty(), |this| {
                    let row = div().flex().justify_end().gap(r(0.4)).mt(r(0.8));
                    this.child(row.children(buttons))
                })
                .child(
                    div().absolute().top(z(4.)).right(z(4.)).child(
                        icon_button(("toast-close", id), icons::CLOSE, "Close", 14., cx)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toasts.retain(|toast| toast.id != id);
                                cx.notify();
                            }))
                            .seen(),
                    ),
                )
                .seen()
        });
        div()
            .absolute()
            .right(r(0.4))
            .bottom(r(2.3))
            .flex()
            .flex_col()
            .items_end()
            .gap(r(0.4))
            .children(exports)
            .children(toasts)
            .into_any_element()
    }

    fn render_dialog(
        &self,
        dialog: &Dialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme(cx);
        let light = Hsla::from(theme.palette.gray.solid(10));
        let cancel = |cx: &mut Context<Self>| {
            button("dialog-cancel", "Cancel", ButtonKind::Flat, cx)
                .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx)))
                .seen()
        };
        let accept = |label: SharedString, kind: ButtonKind, cx: &mut Context<Self>| {
            button("dialog-accept", label, kind, cx)
                .on_click(cx.listener(|this, _, window, cx| this.accept_dialog(window, cx)))
                .seen()
        };
        let problem = |error: &Option<String>, cx: &App| {
            let error = error.clone();
            error.map(|error| alert(Tone::Danger, Some(icons::ERROR_OUTLINE), error, cx))
        };
        let text = |text: SharedString| div().text_color(light).child(text);

        let (title, wide, body, footer): (SharedString, bool, Vec<AnyElement>, Vec<AnyElement>) =
            match dialog {
                Dialog::Confirm(confirm) => {
                    let kind = match confirm.danger {
                        true => ButtonKind::Danger,
                        false => ButtonKind::Primary,
                    };
                    (
                        confirm.title.clone(),
                        false,
                        vec![text(confirm.message.clone()).into_any_element()],
                        vec![cancel(cx), accept(confirm.yes.clone(), kind, cx)],
                    )
                }
                Dialog::Prompt(prompt) => {
                    let mut body = Vec::new();
                    if let Some(warning) = prompt.warning {
                        let warning = alert(Tone::Warning, Some(icons::WARNING), warning, cx);
                        body.push(warning.into_any_element());
                    }
                    body.extend(problem(&prompt.error, cx).map(IntoElement::into_any_element));
                    let field = text_field("dialog-input", &prompt.input, None, window, cx);
                    body.push(labeled(prompt.label, field).into_any_element());
                    let mut footer = vec![cancel(cx)];
                    if let Some((label, submit)) = &prompt.other {
                        let submit = submit.clone();
                        footer.push(
                            button("dialog-other", *label, ButtonKind::Flat, cx)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.submit_prompt(submit.clone(), window, cx);
                                }))
                                .seen(),
                        );
                    }
                    footer.push(accept(prompt.yes.into(), ButtonKind::Primary, cx));
                    (prompt.title.clone(), true, body, footer)
                }
                Dialog::TypePicker { filter, selected } => (
                    "Select Connection Type".into(),
                    true,
                    vec![self.render_type_picker(filter, *selected, window, cx)],
                    vec![cancel(cx), accept("Next".into(), ButtonKind::Primary, cx)],
                ),
                Dialog::AddDatabase(form) => {
                    let mut body = Vec::new();
                    body.extend(problem(&form.error, cx).map(IntoElement::into_any_element));
                    body.push(text_field("dialog-input", &form.name, None, window, cx));
                    if !form.charsets.is_empty() {
                        body.push(self.charset_select(form, cx));
                    }
                    if !form.collations.is_empty() {
                        body.push(self.collation_select(form, cx));
                    }
                    let add = accept("Add".into(), ButtonKind::Primary, cx);
                    ("Add database".into(), true, body, vec![cancel(cx), add])
                }
                Dialog::Save(form) => {
                    let mut body = Vec::new();
                    body.extend(problem(&form.error, cx).map(IntoElement::into_any_element));
                    body.push(text_field("dialog-input", &form.name, None, window, cx));
                    body.push(self.save_options(
                        form.folder,
                        form.remember_password,
                        &form.color,
                        cx,
                    ));
                    let save = accept("Save".into(), ButtonKind::Primary, cx);
                    ("Save Connection".into(), true, body, vec![cancel(cx), save])
                }
                Dialog::Move(target, folder) => {
                    let options = self.folder_options(target.kind(), target.folder());
                    let rows = options.into_iter().map(|(id, name, depth)| {
                        let selected = *folder == id;
                        div()
                            .id(("move-to", id.map_or(0, |id| id as u64)))
                            .aria_label(name.clone())
                            .flex()
                            .items_center()
                            .gap(r(0.4))
                            .h(r(1.8))
                            .pl(r(0.6 + depth as f32))
                            .rounded(z(4.))
                            .cursor_pointer()
                            .when(selected, |this| {
                                this.bg(Hsla::from(theme.palette.gray.solid(5)))
                            })
                            .child(icon(icons::FOLDER))
                            .child(name)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(Dialog::Move(_, folder)) = &mut this.dialog {
                                    *folder = id;
                                }
                                cx.notify();
                            }))
                            .seen()
                    });
                    let list = div()
                        .id("move-list")
                        .max_h(r(20.))
                        .overflow_y_scroll()
                        .children(rows);
                    (
                        format!("Move \"{}\"", target.name()).into(),
                        true,
                        vec![list.into_any_element()],
                        vec![cancel(cx), accept("Move".into(), ButtonKind::Primary, cx)],
                    )
                }
                Dialog::Hidden => (
                    "Hidden Entities".into(),
                    true,
                    vec![self.render_hidden(cx)],
                    vec![],
                ),
                Dialog::Columns(form) => {
                    let apply = accept("Apply".into(), ButtonKind::Primary, cx);
                    let apply = match form.is_valid() {
                        true => apply,
                        false => div().opacity(0.4).child(apply).into_any_element(),
                    };
                    (
                        "Choose Columns To Display".into(),
                        true,
                        vec![self.render_columns_form(form, window, cx)],
                        vec![cancel(cx), apply],
                    )
                }
                Dialog::Value(form) => {
                    let title = match form.editable {
                        true => "Editing as",
                        false => "Viewing as",
                    };
                    let mut footer = vec![cancel(cx)];
                    footer.extend(self.value_buttons(form, cx));
                    let body = self.render_value_editor(form, cx);
                    (title.into(), true, body, footer)
                }
                Dialog::Params(form) => (
                    "Provide parameter values".into(),
                    true,
                    self.render_params(form, window, cx),
                    vec![cancel(cx), accept("Run".into(), ButtonKind::Primary, cx)],
                ),
                Dialog::SaveQuery(form) => (
                    "Saved Query Name".into(),
                    true,
                    self.render_save_query(form, window, cx),
                    vec![cancel(cx), accept("Save".into(), ButtonKind::Primary, cx)],
                ),
                Dialog::Formatter(form) => {
                    let mut footer = vec![cancel(cx)];
                    footer.extend(self.formatter_buttons(form, cx));
                    footer.push(accept("Apply".into(), ButtonKind::Primary, cx));
                    let body = vec![self.render_formatter(form, cx)];
                    ("Super Formatter".into(), true, body, footer)
                }
                Dialog::Versions(form) => (
                    "Query Edit History".into(),
                    true,
                    vec![self.render_versions(form, cx)],
                    self.version_buttons(form, cx),
                ),
                Dialog::Export(form) => {
                    let (title, body) = self.render_export_form(form, window, cx);
                    let many = icon_text_button(
                        "export-many",
                        icons::TAB,
                        "Export multiple tables",
                        ButtonKind::Flat,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.many_tables(window, cx)))
                    .seen();
                    let run = accept("Run".into(), ButtonKind::Primary, cx);
                    (title, true, body, vec![many, run])
                }
                Dialog::Appearance => (
                    "Appearance".into(),
                    true,
                    self.render_appearance(cx),
                    vec![],
                ),
                Dialog::Shortcuts(search) => {
                    let body = self.render_shortcuts(search, window, cx);
                    ("Keyboard Shortcuts".into(), true, body, vec![])
                }
                Dialog::Pin(form) => {
                    let body = self.render_pin(form, window, cx);
                    let mut footer = vec![accept("Submit".into(), ButtonKind::Primary, cx)];
                    if !form.stays() {
                        footer.insert(0, cancel(cx));
                    }
                    (form.title().into(), true, body, footer)
                }
                Dialog::Connections(form) => {
                    let (body, footer) = self.render_connection_import(form, cx);
                    let title = "Import Connections from JSON files";
                    (title.into(), true, body, footer)
                }
                Dialog::Picture(form) => {
                    let (body, buttons) = self.render_picture(form, cx);
                    ("Export Diagram".into(), true, body, buttons)
                }
                Dialog::Lost(error) => {
                    let message = format!("{error} Would you like to reconnect?");
                    let leave = button("dialog-cancel", "Disconnect", ButtonKind::Flat, cx)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_dialog(window, cx);
                            this.disconnect(window, cx);
                        }))
                        .seen();
                    (
                        "Lost Connection".into(),
                        false,
                        vec![text(message.into()).into_any_element()],
                        vec![leave, accept("Reconnect".into(), ButtonKind::Primary, cx)],
                    )
                }
                Dialog::About => (
                    "Selisik".into(),
                    false,
                    vec![
                        div()
                            .flex()
                            .flex_col()
                            .gap(r(0.6))
                            .child(img(icons::LOGO).size(z(64.)))
                            .child(format!("Version {}", env!("CARGO_PKG_VERSION")))
                            .child(text(
                                "Based on Beekeeper Studio Community Edition. GPL-3.0-or-later."
                                    .into(),
                            ))
                            .into_any_element(),
                    ],
                    vec![accept("Close".into(), ButtonKind::Primary, cx)],
                ),
            };

        let (stays, glyph) = match dialog {
            Dialog::Pin(form) => (form.stays(), Some(form.icon())),
            _ => (false, None),
        };
        let close = (wide && !stays).then(|| {
            icon_button("dialog-close", icons::CLEAR, "Close", 20., cx)
                .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx)))
                .seen()
        });
        let width = match dialog {
            Dialog::Formatter(_) | Dialog::Versions(_) => 960.,
            Dialog::Appearance => 706.,
            Dialog::Export(_) => 600.,
            _ if wide => 504.,
            _ => 375.,
        };
        // The export dialog has more space around its content, and its title
        // has parts of its own.
        let (space, heading) = match dialog {
            Dialog::Export(form) => (z(34.), self.export_title(form, cx)),
            _ => (r(1.2), title.clone().into_any_element()),
        };
        let card = div()
            .id("dialog")
            .role(Role::Dialog)
            .aria_label(title.clone())
            .occlude()
            .w(z(width))
            .max_w(relative(0.95))
            .rounded(z(8.))
            .bg(Hsla::from(theme.panel_bg))
            .text_color(Hsla::from(theme.panel_fg))
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(space)
                    .when(space != r(1.2), |this| this.pt(r(1.8)).pb(r(1.)).pr(r(1.)))
                    .when(space == r(1.2), |this| this.py(r(0.8)))
                    .children(glyph.map(|glyph| icon(glyph).text_size(z(20.)).mr(r(0.5))))
                    .child(
                        div()
                            .flex_1()
                            .text_size(r(1.1))
                            .font_weight(FontWeight::MEDIUM)
                            .child(heading),
                    )
                    .children(close),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(r(0.4))
                    .px(space)
                    .pb(r(0.8))
                    .children(body),
            )
            .when(!footer.is_empty(), |this| {
                let row = div().flex().justify_end().gap(r(0.5)).px(space).pb(r(0.8));
                let row = row.when(space != r(1.2), |this| this.pt(r(1.2)).pb(r(1.8)));
                this.child(row.children(footer))
            })
            .seen();
        div()
            .id("dialog-layer")
            .key_context("SelisikDialog")
            .track_focus(&self.dialog_focus)
            .on_action(cx.listener(|this, _: &crate::Accept, window, cx| {
                this.accept_dialog(window, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::SelectUp, _, cx| this.dialog_move(false, cx)))
            .on_action(cx.listener(|this, _: &crate::SelectDown, _, cx| this.dialog_move(true, cx)))
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .bg(Hsla::from(theme.overlay_bg))
            .child(card)
            .into_any_element()
    }

    fn render_type_picker(
        &self,
        filter: &Entity<InputState>,
        selected: ConnectionKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme(cx);
        let term = filter.read(cx).value();
        let kinds = matching_kinds(&term);
        let none = kinds.is_empty().then(|| {
            div()
                .p(r(0.6))
                .child(format!("No connection types match \"{}\"", term.trim()))
        });
        let rows = kinds.into_iter().map(|kind| {
            let hover = Hsla::from(theme.palette.gray.solid(4));
            div()
                .id(SharedString::from(format!("kind-{}", kind.id())))
                .aria_label(kind_name(kind))
                .aria_selected(kind == selected)
                .flex()
                .items_center()
                .gap(r(0.6))
                .h(r(1.8))
                .px(r(0.6))
                .rounded(z(4.))
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .when(kind == selected, |this| {
                    this.bg(Hsla::from(theme.palette.gray.solid(5)))
                })
                .child(database_icon(kind.id(), 17.5, cx))
                .child(kind_name(kind))
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if let Some(Dialog::TypePicker { selected, .. }) = &mut this.dialog {
                        *selected = kind;
                    }
                    if event.click_count() > 1 {
                        this.accept_dialog(window, cx);
                    }
                    cx.notify();
                }))
                .seen()
        });
        div()
            .flex()
            .flex_col()
            .h(r(22.))
            .gap(r(0.6))
            .child(text_field("dialog-input", filter, None, window, cx))
            .child(
                div()
                    .id("kinds")
                    .flex_1()
                    .overflow_y_scroll()
                    .children(rows)
                    .children(none),
            )
            .into_any_element()
    }

    /// A field that opens a list to choose from.
    pub(crate) fn select(
        &self,
        id: impl Into<SharedString>,
        value: impl Into<SharedString>,
        items: impl Fn(&Self, &mut Window, &mut Context<Self>) -> Vec<Item> + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let (id, value) = (id.into(), value.into());
        let field = field_frame(false, cx)
            .id(id.clone())
            .role(Role::ComboBox)
            .aria_label(value.clone())
            .px(r(0.75))
            .cursor_pointer()
            .child(div().flex_1().min_w(px(0.)).truncate().child(value))
            .child(icon(icons::ARROW_DROP_DOWN).text_size(z(16.)));
        self.with_menu(id, field, items, cx).w_full()
    }

    pub(crate) fn privacy(cx: &App) -> bool {
        State::get(cx).settings().privacy_mode
    }
}
