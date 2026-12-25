//! A window: its title bar, sidebars, content and status bar.

use crate::connections::{Library, Renaming};
use crate::diagram::Scope;
use crate::exporting::Running;
use crate::form::Form;
use crate::lock::{LastInput, PinTask};
use crate::overlay::{Dialog, Item, OpenMenu, Toast};
use crate::quick_search::Search;
use crate::session::Session;
use crate::state::LibraryVersion;
use crate::*;
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use selisik_core::connection::{ConnectionKind, SavedConnection};
use selisik_core::tab::TabKind;
use selisik_ui::controls::*;
use selisik_ui::{icons, metrics, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Primary,
    Secondary,
    Connections,
    /// Between a query and its results.
    Results,
}

pub struct Workspace {
    pub(crate) focus: FocusHandle,
    pub(crate) dialog_focus: FocusHandle,
    pub(crate) library: Library,
    pub(crate) connection_filter: Entity<InputState>,
    /// Connections chosen to be deleted together.
    pub(crate) selected: Vec<i64>,
    pub(crate) renaming: Option<Renaming>,
    pub(crate) new_in_folder: Option<i64>,
    pub(crate) form: Option<Form>,
    pub(crate) connecting: bool,
    pub(crate) session: Option<Session>,
    pub(crate) next_session: u64,
    pub(crate) next_query: u64,
    /// Whether problems in the vimrc file were shown.
    pub(crate) told_vimrc: bool,
    /// Writes the texts of the editors after a while.
    pub(crate) save_later: Option<Task<()>>,
    pub(crate) menu: Option<OpenMenu>,
    pub(crate) dialog: Option<Dialog>,
    pub(crate) quick_search: Option<Search>,
    pub(crate) toasts: Vec<Toast>,
    /// The exports that go on in the background.
    pub(crate) exports: Vec<Running>,
    pub(crate) next_toast: u64,
    pub(crate) tab_scroll: ScrollHandle,
    /// The sidebar whose edge is being dragged.
    resizing: Option<Side>,
    close_confirmed: bool,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        // Set before it is observed, because that would count as a change.
        cx.default_global::<LibraryVersion>();
        let subscriptions = vec![
            cx.observe(&filter, |_, _, cx| cx.notify()),
            cx.observe_global_in::<LibraryVersion>(window, |this, window, cx| {
                this.load_library(window, cx);
                if this.session.is_some() {
                    this.load_queries(window, cx);
                    this.refresh_saved(window, cx);
                }
            }),
            cx.on_app_quit(|this, cx| {
                this.write_texts(cx);
                async {}
            }),
            cx.observe_window_appearance(window, |_, window, cx| {
                apply_theme(window.appearance(), cx);
                cx.refresh_windows();
            }),
            cx.observe_window_activation(window, |_, _, cx| {
                State::save_settings(cx);
                cx.notify();
            }),
            cx.observe_window_bounds(window, |_, window, cx| remember_bounds(window, cx)),
        ];
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let close = this.update(cx, |this, cx| this.may_close(window, cx));
            close.unwrap_or(true)
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut workspace = Self {
            focus,
            dialog_focus: cx.focus_handle(),
            library: Library::default(),
            connection_filter: filter,
            selected: vec![],
            renaming: None,
            new_in_folder: None,
            form: None,
            connecting: false,
            session: None,
            next_session: 0,
            next_query: 0,
            told_vimrc: false,
            save_later: None,
            menu: None,
            dialog: None,
            quick_search: None,
            toasts: vec![],
            exports: vec![],
            next_toast: 0,
            tab_scroll: ScrollHandle::new(),
            resizing: None,
            close_confirmed: false,
            _subscriptions: subscriptions,
        };
        workspace.load_library(window, cx);
        workspace.start_lock(window, cx);
        workspace.start(window, cx);
        workspace
    }

    /// Has no connection, and nothing that opening one would disturb.
    pub(crate) fn is_free(&self) -> bool {
        self.session.is_none() && !self.connecting && self.dialog.is_none()
    }

    /// Asks before unsaved tabs are lost. Those of saved connections are kept.
    fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        State::save_settings(cx);
        self.write_texts(cx);
        let lost = self.session.as_ref().is_some_and(|session| {
            session.connection.id.is_none()
                && session.tabs.list.iter().any(|tab| tab.unsaved_changes)
        });
        // Edits in tables are never kept.
        let tabs = self.session.iter().flat_map(|session| &session.tabs.list);
        let tabs: Vec<_> = tabs.map(|tab| tab.id).collect();
        let working = self.is_working(&tabs) || !self.exports.is_empty();
        let lost = lost || working || self.pending_edits(cx) > 0 || self.open_transactions() > 0;
        let ask =
            lost && !self.close_confirmed && !State::get(cx).settings().dont_confirm_window_close;
        if ask {
            let run = |this: &mut Self, window: &mut Window, _: &mut Context<Self>| {
                this.close_confirmed = true;
                window.remove_window();
            };
            let message = match self.open_transactions() {
                0 if working => "An export, import or backup will be stopped",
                0 => "You will lose unsaved changes",
                _ => "An active transaction will be rolled back",
            };
            self.confirm(
                "Close this window?",
                message,
                "Close Window",
                run,
                window,
                cx,
            );
        }
        !ask
    }

    fn add_own_database(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = State::get(cx);
        let path = state.data_dir.join("selisik.db");
        let connection = SavedConnection {
            name: "Selisik's Database".into(),
            database: Some(path.to_string_lossy().into_owned()),
            ..SavedConnection::new(ConnectionKind::Sqlite)
        };
        let result = state.database.save_connection(&connection);
        if self.check(result, window, cx).is_some() {
            State::library_changed(cx);
            self.toast(Tone::Success, "Connection Saved", window, cx);
        }
    }

    fn resize(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(side) = self.resizing else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            // Released outside of the window.
            self.resizing = None;
            State::save_settings(cx);
            return;
        }
        if side == Side::Results {
            if let Some(query) = self.active_query_mut() {
                let area = query.area.get();
                let place = event.position.y - area.top();
                query.split = (place / area.size.height.max(px(1.))).clamp(0.15, 0.85);
            }
            return cx.notify();
        }
        let zoom = f32::from(window.rem_size()) / 14.;
        let width = f32::from(window.viewport_size().width) / zoom;
        let x = f32::from(event.position.x) / zoom;
        let config = &State::get(cx).config;
        let limit = |name: &str| config.number(&format!("ui.layout.{name}")) as f32;
        let main = limit("mainContentMinWidth");
        let (min_primary, min_secondary) = (
            limit("primarySidebarMinWidth"),
            limit("secondarySidebarMinWidth"),
        );
        State::change_settings(cx, |settings| match side {
            Side::Primary => {
                // Closes when it is dragged to the edge.
                settings.primary_sidebar_open = x > min_primary / 2.;
                let width = x.min(width - main).max(min_primary);
                settings.primary_sidebar_width = width.into();
            }
            Side::Secondary => {
                let size = width - x;
                settings.secondary_sidebar_open = size > min_secondary / 2.;
                let size = size.min(width - main).max(min_secondary);
                settings.secondary_sidebar_width = size.into();
            }
            Side::Connections => {
                settings.connections_sidebar_size = f64::from(x / width).clamp(0.12, 0.6);
            }
            Side::Results => {}
        });
    }

    pub(crate) fn resize_results(&mut self) {
        self.resizing = Some(Side::Results);
    }

    fn resizer(&self, side: Side, cx: &mut Context<Self>) -> AnyElement {
        let line = Hsla::from(theme(cx).primary_sidebar_gutter_border);
        let id = match side {
            Side::Primary => "resize-primary",
            Side::Secondary => "resize-secondary",
            Side::Connections => "resize-connections",
            Side::Results => "resize-results",
        };
        // Wider than it looks, so that it is easy to grab.
        div()
            .relative()
            .flex_none()
            .w(px(1.))
            .h_full()
            .bg(line)
            .child(
                div()
                    .id(id)
                    .absolute()
                    .top(px(0.))
                    .bottom(px(0.))
                    .left(px(-3.))
                    .w(px(7.))
                    .cursor_col_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.resizing = Some(side);
                            cx.stop_propagation();
                        }),
                    )
                    .seen(),
            )
            .into_any_element()
    }

    fn connection_button_menu(&self) -> Vec<Item> {
        let session = self.session.as_ref();
        let saved = session.is_some_and(|session| session.connection.id.is_some());
        let open = session.and_then(|session| session.connection.id);
        let item = |connection: &SavedConnection| {
            let connection = connection.clone();
            Item::new(
                connection.display_name(),
                move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    this.switch_connection(connection.clone(), window, cx);
                },
            )
        };
        let library = &self.library;
        let recent = library.recent.iter().filter_map(|recent| {
            let id = recent.connection.id?;
            library.connection(id).filter(|_| Some(id) != open)
        });
        let others = library.connections.iter().filter(|other| other.id != open);
        let mut switch = vec![Item::heading("Recent Connections:")];
        switch.extend(recent.take(5).map(item));
        if switch.len() == 1 {
            switch.push(Item::new("No recent connections", |_, _, _| {}).disabled(true));
        }
        switch.push(Item::separator());
        switch.push(Item::heading("Saved Connections:"));
        let before = switch.len();
        switch.extend(others.take(20).map(item));
        if switch.len() == before {
            switch.push(Item::new("No saved connections", |_, _, _| {}).disabled(true));
        }
        let (label, glyph) = match saved {
            true => ("Edit Connection", icons::EDIT),
            false => ("Save Connection", icons::SAVE),
        };
        vec![
            Item::new("Disconnect", |this, window, cx| {
                this.ask_disconnect(window, cx)
            })
            .icon(icons::POWER_SETTINGS_NEW)
            .danger(),
            Item::new("Reconnect", |this, window, cx| this.reconnect(window, cx))
                .icon(icons::REPLAY),
            Item::new(label, |this, window, cx| {
                this.ask_save_connection(window, cx)
            })
            .icon(glyph),
            Item::submenu("Switch Connection", switch).icon(icons::SWAP_HORIZ),
        ]
    }

    fn render_titlebar(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme(cx);
        let gray = &theme.palette.gray;
        let mac = cfg!(target_os = "macos");
        let (bg, fg) = match window.is_window_active() {
            true => (theme.titlebar_bg, theme.titlebar_fg),
            false => (theme.titlebar_inactive_bg, theme.titlebar_inactive_fg),
        };
        let app_menu = (!mac).then(|| {
            let logo = div()
                .id("app-menu")
                .aria_label("Menu")
                .p(z(6.))
                .rounded(z(4.))
                .cursor_pointer()
                .child(img(icons::LOGO).size(z(20.)));
            let items = |_: &Self, window: &mut Window, cx: &mut Context<Self>| {
                actions::menu_items(window, cx)
            };
            self.with_menu("app-menu", logo, items, cx)
        });
        let settings = State::get(cx).settings();
        let sidebars = (
            settings.primary_sidebar_open,
            settings.secondary_sidebar_open,
        );
        let middle = match &self.session {
            None => div()
                .flex_1()
                .flex()
                .justify_center()
                .text_size(r(0.85))
                .when(mac, |this| this.pr(metrics::TITLEBAR_MAC_INSET))
                .child("Selisik")
                .into_any_element(),
            Some(session) => {
                let color = label_color(&session.connection.label_color, theme)
                    .unwrap_or(theme.palette.green.solid(9));
                let title = match Self::privacy(cx) {
                    true => "Connection details hidden by Privacy Mode".into(),
                    false => session.connection.connection_string(),
                };
                let version = session.driver.version().to_string();
                let name = session.connection.title(session.database.as_deref());
                let hover = Hsla::from(gray.alpha(5));
                let pill = div()
                    .id("connection-menu")
                    .role(Role::Button)
                    .aria_label(name.clone())
                    .flex()
                    .items_center()
                    .flex_shrink_1()
                    .min_w(px(0.))
                    .gap(z(3.))
                    .h(z(28.))
                    .max_w(z(380.))
                    .pl(z(5.))
                    .pr(r(0.6))
                    .rounded(z(8.))
                    .border_1()
                    .border_color(Hsla::from(gray.alpha(4)))
                    .bg(Hsla::from(gray.alpha(3)))
                    .hover(move |style| style.bg(hover))
                    .text_size(r(0.8))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .tooltip(tooltip(title))
                    .child(
                        div()
                            .flex_none()
                            .size(z(14.))
                            .p(z(3.))
                            .rounded_full()
                            .bg(Hsla::from(color.alpha(0.2)))
                            .child(div().size_full().rounded_full().bg(Hsla::from(color))),
                    )
                    .child(div().min_w(px(0.)).truncate().child(name))
                    .child(
                        div()
                            .id("connection-type-badge")
                            .flex_none()
                            .ml(z(3.5))
                            .px(r(0.35))
                            .rounded(z(4.))
                            .bg(Hsla::from(gray.alpha(4)))
                            .text_size(r(0.68))
                            .font_weight(FontWeight::MEDIUM)
                            .child(session.connection.kind.id())
                            .tooltip(tooltip(version)),
                    );
                let items = |this: &Self, _: &mut Window, _: &mut Context<Self>| {
                    this.connection_button_menu()
                };
                let pill = self.with_menu("connection-menu", pill, items, cx);
                let shortcuts = State::get(cx).config.shortcuts(
                    "general.openQuickSearch",
                    selisik_core::keybindings::Os::CURRENT,
                );
                let keys = shortcuts.first().map(|shortcut| {
                    kbd(
                        shortcut
                            .labels(selisik_core::keybindings::Os::CURRENT)
                            .concat(),
                        cx,
                    )
                    .text_size(r(0.7))
                });
                let search = div()
                    .id("search-button")
                    .role(Role::Button)
                    .aria_label("Search tables, views and queries")
                    .flex()
                    .items_center()
                    .gap(r(0.5))
                    .h(z(28.))
                    .w(z(420.))
                    .min_w(z(120.))
                    .flex_shrink_1()
                    .px(r(0.6))
                    .rounded(z(8.))
                    .border_1()
                    .border_color(Hsla::from(gray.alpha(4)))
                    .bg(Hsla::from(gray.alpha(3)))
                    .hover(move |style| style.bg(hover))
                    .text_size(r(0.8))
                    .text_color(Hsla::from(gray.solid(10)))
                    .cursor_pointer()
                    .child(icon(icons::SEARCH).text_size(z(16.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .child("Search tables, views and queries"),
                    )
                    .children(keys)
                    .tooltip(tooltip("Search tables, views and saved queries"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_quick_search(window, cx);
                    }))
                    .seen();
                let toggle =
                    |left: bool, open: bool, name: &'static str, cx: &mut Context<Self>| {
                        let path = icons::sidebar_button(left, open);
                        image_button(("sidebar-button", left as usize), path, name, 19., cx)
                            .on_click(cx.listener(move |_, _, _, cx| toggle_sidebar(left, cx)))
                            .seen()
                    };
                // The search is in the middle of the window, not of what the
                // window buttons leave.
                let more = match mac && !window.is_fullscreen() {
                    true => metrics::TITLEBAR_MAC_INSET - metrics::rem(0.4),
                    false => px(0.),
                };
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(0.))
                    .items_center()
                    .gap(r(0.8))
                    .child(
                        div()
                            .flex()
                            .flex_grow(1.)
                            .flex_basis(px(0.))
                            .min_w(px(0.))
                            .child(pill),
                    )
                    .child(search)
                    .child(
                        div()
                            .flex()
                            .flex_grow(1.)
                            .flex_shrink_0()
                            .flex_basis(more)
                            .justify_end()
                            .gap(z(3.))
                            .pr(r(0.6))
                            .child(toggle(true, sidebars.0, "Toggle Primary Sidebar", cx))
                            .child(toggle(false, sidebars.1, "Toggle Secondary Sidebar", cx)),
                    )
                    .into_any_element()
            }
        };
        // Some Linux desktops always put their own frame around the window.
        let framed =
            cfg!(target_os = "linux") && matches!(window.window_decorations(), Decorations::Server);
        let controls = (!mac && !framed).then(|| {
            let button = |id: &'static str, glyph, area, name: &'static str| {
                icon_button(id, glyph, name, 16., cx)
                    .w(z(40.))
                    .h_full()
                    .window_control_area(area)
            };
            div()
                .flex()
                .flex_none()
                .h_full()
                .child(
                    button(
                        "minimize",
                        icons::REMOVE,
                        WindowControlArea::Min,
                        "Minimize",
                    )
                    .on_click(|_, window, _| window.minimize_window()),
                )
                .child(
                    button(
                        "maximize",
                        icons::CROP_SQUARE,
                        WindowControlArea::Max,
                        "Maximize",
                    )
                    .on_click(|_, window, _| window.zoom_window()),
                )
                .child(
                    button("close", icons::CLEAR, WindowControlArea::Close, "Close").on_click(
                        cx.listener(|this, _, window, cx| {
                            if this.may_close(window, cx) {
                                window.remove_window();
                            }
                        }),
                    ),
                )
        });
        div()
            .id("titlebar")
            .window_control_area(WindowControlArea::Drag)
            .flex()
            .flex_none()
            .items_center()
            .h(z(40.))
            .px(r(0.4))
            .when(mac && !window.is_fullscreen(), |this| {
                this.pl(metrics::TITLEBAR_MAC_INSET)
            })
            .border_b_1()
            .border_color(Hsla::from(gray.alpha(4)))
            .bg(Hsla::from(bg))
            .text_color(Hsla::from(fg))
            .on_click(|event, window, _| {
                if event.click_count() == 2 {
                    window.titlebar_double_click();
                }
            })
            .children(app_menu)
            .child(middle)
            .children(controls)
            .into_any_element()
    }

    fn render_start(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme(cx);
        let size = State::get(cx).settings().connections_sidebar_size as f32;
        let main = match &self.form {
            Some(_) => self.render_form(window, cx),
            None => self.render_home(window, cx),
        };
        let version = format!("Selisik {}", env!("CARGO_PKG_VERSION"));
        div()
            .flex()
            .flex_1()
            .min_h(px(0.))
            .child(
                div()
                    .group("connections-sidebar")
                    .flex_none()
                    .w(relative(size))
                    .h_full()
                    .bg(Hsla::from(theme.sidebar_bg))
                    .text_color(Hsla::from(theme.sidebar_fg))
                    .child(self.render_connections(window, cx)),
            )
            .child(self.resizer(Side::Connections, cx))
            .child(
                div()
                    .id("connection-main")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .px(r(0.8))
                    .overflow_y_scroll()
                    .child(div().flex().flex_col().flex_1().flex_shrink_0().child(main))
                    .child(
                        div()
                            .id("version")
                            .flex_none()
                            .mx_auto()
                            .pb(r(0.5))
                            .text_size(r(0.8))
                            .text_color(Hsla::from(theme.palette.gray.solid(8)))
                            .cursor_pointer()
                            .child(version)
                            .tooltip(tooltip("Releases"))
                            .on_click(|_, _, cx| cx.open_url(actions::RELEASES)),
                    )
                    .seen(),
            )
            .into_any_element()
    }

    fn render_core(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme(cx);
        let settings = State::get(cx).settings().clone();
        let left = settings.primary_sidebar_open.then(|| {
            div()
                .group("primary-sidebar")
                .flex()
                .flex_col()
                .flex_none()
                .w(z(settings.primary_sidebar_width as f32))
                .h_full()
                .overflow_hidden()
                .bg(Hsla::from(theme.sidebar_bg))
                .text_color(Hsla::from(theme.sidebar_fg))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h(px(0.))
                        .children(self.render_tree(window, cx)),
                )
                .when(!settings.minimal_mode, |this| {
                    this.children(self.render_sections(cx))
                })
        });
        let left_edge = left.is_some().then(|| self.resizer(Side::Primary, cx));
        let right = settings.secondary_sidebar_open.then(|| {
            let close = icon_button("close-secondary", icons::CLOSE, "Close", 14., cx)
                .on_click(cx.listener(|_, _, _, cx| toggle_sidebar(false, cx)))
                .seen();
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(z(settings.secondary_sidebar_width as f32))
                .h_full()
                .bg(Hsla::from(theme.sidebar_bg))
                .text_color(Hsla::from(theme.sidebar_fg))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(r(2.4))
                        .px(r(0.8))
                        .text_size(r(0.85))
                        .child("JSON Viewer")
                        .child(close),
                )
                .child(self.render_viewer(window, cx))
        });
        let right_edge = right.is_some().then(|| self.resizer(Side::Secondary, cx));
        div()
            .flex()
            .flex_1()
            .min_h(px(0.))
            .children(left)
            .children(left_edge)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .child(self.render_tabs(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h(px(0.))
                            .child(self.render_tab_content(window, cx)),
                    ),
            )
            .children(right_edge)
            .children(right)
            .into_any_element()
    }

    /// In the color of the connection, or of what happened to its table.
    fn render_statusbar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session = self.session.as_ref()?;
        let theme = theme(cx);
        let color = label_color(&session.connection.label_color, theme);
        let items = match self.active_table() {
            Some(table) => self.render_table_status(table, cx),
            None => match self.active_query() {
                Some(query) => self.render_query_status(query, cx),
                None => match self.active_structure() {
                    Some(structure) => self.render_structure_status(structure, cx),
                    None => match (self.active_tool(), self.active_diagram()) {
                        (Some((id, tool)), _) => self.render_tool_status(id, tool, cx),
                        (_, Some((_, diagram))) => self.render_diagram_status(diagram),
                        _ => vec![],
                    },
                },
            },
        };
        let palette = &theme.palette;
        let (bg, fg) = match (self.table_state(cx), color) {
            ((true, _), _) => (palette.red.solid(9), white()),
            ((_, true), _) => (palette.orange.solid(9), white()),
            (_, Some(color)) => (color.alpha(0.85), white()),
            (_, None) => (theme.statusbar_bg, theme.statusbar_fg.into()),
        };
        Some(
            div()
                .id("statusbar")
                .flex()
                .flex_none()
                .items_center()
                .h(r(2.1))
                .px(z(5.6))
                .text_size(z(12.))
                .font_weight(FontWeight::MEDIUM)
                .border_t_1()
                .border_color(Hsla::from(theme.palette.gray.alpha(4)))
                .bg(Hsla::from(bg))
                .text_color(fg)
                .children(items)
                .seen(),
        )
    }
}

fn change_font_size(by: i32, cx: &mut App) {
    State::update_settings(cx, |settings| {
        let size = settings.editor_font_size.saturating_add_signed(by);
        settings.editor_font_size = size.clamp(6, 60);
    });
}

pub(crate) fn toggle_sidebar(left: bool, cx: &mut App) {
    State::update_settings(cx, |settings| {
        let open = match left {
            true => &mut settings.primary_sidebar_open,
            false => &mut settings.secondary_sidebar_open,
        };
        *open = !*open;
    });
}

/// Keeps the size and place for the next start. Saved with the next change of
/// focus, or when the window closes.
fn remember_bounds(window: &mut Window, cx: &mut App) {
    let bounds = window.window_bounds();
    let maximized = matches!(bounds, WindowBounds::Maximized(_));
    if matches!(bounds, WindowBounds::Fullscreen(_)) {
        return;
    }
    let bounds = bounds.get_bounds();
    let state = cx.global::<State>();
    let position = WindowPosition {
        width: f64::from(bounds.size.width),
        height: f64::from(bounds.size.height),
        x: Some(f64::from(bounds.origin.x)),
        y: Some(f64::from(bounds.origin.y)),
    };
    let settings = state.settings();
    if settings.window_position != position || settings.window_maximized != maximized {
        State::change_settings(cx, |settings| {
            settings.window_position = position;
            settings.window_maximized = maximized;
        });
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Workspace {
    fn render_privacy_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let text = "Privacy mode is enabled. Some information is redacted.";
        let turn_off = || {
            div()
                .id("privacy-off")
                .role(Role::Button)
                .aria_label("Disable Privacy Mode")
                .underline()
                .cursor_pointer()
                .child("Disable Privacy Mode")
                .on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(PrivacyMode), cx);
                })
                .seen()
        };
        Self::privacy(cx).then(|| {
            let palette = &theme(cx).palette;
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .gap(r(1.))
                .py(r(0.2))
                .bg(Hsla::from(palette.orange.solid(9)))
                .text_color(white())
                .text_size(r(0.875))
                .font_weight(FontWeight::BOLD)
                .child(text)
                .child(turn_off())
                .into_any_element()
        })
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.prepare_table(window, cx);
        self.prepare_query(window, cx);
        self.prepare_structure(window, cx);
        self.prepare_builder(window, cx);
        self.prepare_tool(window, cx);
        self.prepare_diagram(window, cx);
        self.prepare_viewer(window, cx);
        let theme = theme(cx);
        let connected = self.session.is_some();
        let content = match connected {
            true => self.render_core(window, cx),
            false => self.render_start(window, cx),
        };
        macro_rules! switch_tab {
            ($root:expr, $($action:ident => $index:expr),*) => {
                $root$(.on_action(cx.listener(|this, _: &$action, window, cx| {
                    this.go_to_tab($index, window, cx);
                })))*
            };
        }
        let root = div()
            .id("workspace")
            .key_context("Workspace")
            .track_focus(&self.focus)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(Hsla::from(theme.app_bg))
            .text_color(Hsla::from(theme.app_fg))
            .text_size(r(1.))
            .line_height(relative(1.4))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| this.cancel(window, cx)))
            .on_action(cx.listener(|this, _: &About, window, cx| {
                this.open_dialog(Dialog::About, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Appearance, window, cx| {
                this.open_dialog(Dialog::Appearance, window, cx);
            }))
            .on_action(cx.listener(|this, _: &KeyboardShortcuts, window, cx| {
                this.open_shortcuts(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ImportConnections, window, cx| {
                this.open_connection_import(window, cx);
            }))
            .on_action(cx.listener(|this, _: &AddOwnDatabase, window, cx| {
                this.add_own_database(window, cx);
            }))
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &ZoomWindow, window, _| window.zoom_window())
            .on_action(|_: &ToggleFullScreen, window, _| window.toggle_fullscreen())
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                // Closes the window if there is nothing else to close.
                if this.tabs().is_some_and(|tabs| !tabs.list.is_empty()) {
                    this.close_active_tab(false, window, cx);
                } else if this.may_close(window, cx) {
                    window.remove_window();
                }
            }));
        // Off in the menus while nothing is connected.
        let root = root.when(connected, |root| {
            let root = root
                .on_action(cx.listener(|this, _: &NewTab, window, cx| this.new_tab(window, cx)))
                .on_action(cx.listener(|this, _: &ForceCloseTab, window, cx| {
                    this.close_active_tab(true, window, cx);
                }))
                .on_action(cx.listener(|this, _: &NextTab, window, cx| {
                    this.next_tab(1, window, cx);
                }))
                .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                    this.next_tab(-1, window, cx);
                }))
                .on_action(cx.listener(|this, _: &ReopenTab, window, cx| {
                    this.reopen_tab(window, cx);
                }))
                .on_action(cx.listener(|this, _: &QuickSearch, window, cx| {
                    this.open_quick_search(window, cx);
                }))
                .on_action(cx.listener(|this, _: &Refresh, window, cx| {
                    if this.active_table().is_some() {
                        this.refresh_table(window, cx);
                        return;
                    }
                    if let Some((id, _)) = this.active_diagram() {
                        this.load_diagram(id, window, cx);
                        return;
                    }
                    if this.active_structure().is_some() {
                        this.refresh_structure(window, cx);
                        return;
                    }
                    this.load_databases(window, cx);
                    this.load_entities(window, cx);
                }))
                .when(
                    self.session
                        .as_ref()
                        .is_some_and(|session| session.connection.kind != ConnectionKind::Redis),
                    |this| {
                        this.on_action(cx.listener(|this, _: &ExportData, window, cx| {
                            this.open_tool(TabKind::ImportExport, window, cx);
                        }))
                        .on_action(cx.listener(|this, _: &OpenDiagram, window, cx| {
                            this.open_diagram(Scope::All, window, cx);
                        }))
                        .on_action(cx.listener(|this, _: &CreateBackup, window, cx| {
                            this.open_tool(TabKind::Backup, window, cx);
                        }))
                        .on_action(cx.listener(
                            |this, _: &RestoreBackup, window, cx| {
                                this.open_tool(TabKind::Restore, window, cx);
                            },
                        ))
                    },
                )
                .on_action(cx.listener(|this, _: &ImportQueries, window, cx| {
                    this.ask_import_queries(window, cx);
                }))
                .on_action(|_: &ResetEditorFontSize, _, cx| {
                    State::update_settings(cx, |settings| settings.editor_font_size = 14);
                })
                .on_action(|_: &IncreaseEditorFontSize, _, cx| change_font_size(1, cx))
                .on_action(|_: &DecreaseEditorFontSize, _, cx| change_font_size(-1, cx))
                .on_action(cx.listener(|this, _: &Disconnect, window, cx| {
                    this.ask_disconnect(window, cx);
                }))
                .on_action(cx.listener(|this, _: &Reconnect, window, cx| {
                    this.reconnect(window, cx);
                }))
                .on_action(cx.listener(|this, _: &NextPage, window, cx| {
                    this.turn_page(true, window, cx);
                }))
                .on_action(cx.listener(|this, _: &PreviousPage, window, cx| {
                    this.turn_page(false, window, cx);
                }))
                .on_action(|_: &TogglePrimarySidebar, _, cx| toggle_sidebar(true, cx))
                .on_action(|_: &ToggleSecondarySidebar, _, cx| toggle_sidebar(false, cx));
            let root = root.when(self.active_table().is_some(), |root| {
                root.on_action(cx.listener(|this, _: &AddRow, window, cx| {
                    this.add_row(window, cx);
                }))
                .on_action(cx.listener(|this, _: &Save, window, cx| {
                    this.apply_edits(window, cx);
                }))
                .on_action(cx.listener(|this, _: &OpenInSqlEditor, window, cx| {
                    this.edits_to_sql(window, cx);
                }))
                .on_action(cx.listener(|this, _: &FirstPage, window, cx| {
                    this.go_to_page(1, window, cx);
                }))
                .on_action(cx.listener(|this, _: &LastPage, window, cx| {
                    this.go_to_last_page(window, cx);
                }))
                .on_action(cx.listener(|this, _: &FocusFilter, window, cx| {
                    this.focus_filter(window, cx);
                }))
                .on_action(cx.listener(|this, _: &OpenValueEditor, window, cx| {
                    this.open_value_editor(window, cx);
                }))
                .on_action(cx.listener(
                    |this, _: &PasteAsNewRows, window, cx| {
                        this.paste_as_new_rows(window, cx);
                    },
                ))
            });
            let root = root.when(self.active_structure().is_some(), |root| {
                root.on_action(cx.listener(|this, _: &AddRow, window, cx| {
                    this.add_structure_row(window, cx);
                }))
                .on_action(cx.listener(|this, _: &Save, window, cx| {
                    this.apply_structure(window, cx);
                }))
                .on_action(cx.listener(
                    |this, _: &OpenInSqlEditor, window, cx| {
                        this.structure_to_sql(window, cx);
                    },
                ))
            });
            let root = root.when(self.active_builder().is_some(), |root| {
                root.on_action(cx.listener(|this, _: &AddRow, window, cx| {
                    this.add_builder_row(window, cx);
                }))
                .on_action(cx.listener(|this, _: &Save, window, cx| {
                    this.create_table(window, cx);
                }))
                .on_action(cx.listener(
                    |this, _: &OpenInSqlEditor, window, cx| {
                        this.new_table_to_sql(window, cx);
                    },
                ))
            });
            switch_tab!(root,
                SwitchTab1 => 0, SwitchTab2 => 1, SwitchTab3 => 2,
                SwitchTab4 => 3, SwitchTab5 => 4, SwitchTab6 => 5,
                SwitchTab7 => 6, SwitchTab8 => 7, SwitchTab9 => 8)
        });
        let root = root.when(crate::lock::is_locked(cx), |root| {
            root.on_action(cx.listener(|this, _: &UpdatePin, window, cx| {
                this.open_pin(PinTask::Update, window, cx);
            }))
        });
        let used = |cx: &mut App| {
            let now = cx.background_executor().now();
            cx.set_global(LastInput(now));
        };
        root.capture_any_mouse_down(move |_, _, cx| used(cx))
            .capture_key_down(move |_, _, cx| used(cx))
            .on_mouse_move(cx.listener(Self::resize))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.resizing.take().is_some() {
                        State::save_settings(cx);
                    }
                }),
            )
            .when(!connected, |root| {
                root.on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                    this.drop_file(paths, window, cx);
                }))
            })
            .child(self.render_titlebar(window, cx))
            .children(self.render_privacy_banner(cx))
            .child(content)
            .children(self.render_statusbar(cx))
            .children(self.render_overlays(window, cx))
    }
}
