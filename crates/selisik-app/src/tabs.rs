//! The tab bar, and what the tabs show.

use crate::overlay::Item;
use crate::structure::unsaved_kind;
use crate::{State, Workspace};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::ConnectionKind;
use selisik_core::keybindings::Os;
use selisik_core::tab::{Tab, TabKind};
use selisik_db::{Table, TableKind, TableRef};
use selisik_ui::controls::*;
use selisik_ui::{Color, Theme, icons, theme};

pub(crate) struct Tabs {
    pub list: Vec<Tab>,
    pub active: usize,
    /// The last id of a tab that is not saved. They are negative.
    unsaved_id: i64,
    /// Closed tabs of a connection that is not saved, the last one at the end.
    closed: Vec<Tab>,
}

impl Tabs {
    pub fn new(mut list: Vec<Tab>) -> Self {
        // Edits in tables are not kept when the app closes.
        for tab in list.iter_mut().filter(|tab| unsaved_kind(tab.kind)) {
            tab.unsaved_changes = false;
        }
        Self {
            active: list.iter().position(|tab| tab.active).unwrap_or(0),
            list,
            unsaved_id: 0,
            closed: vec![],
        }
    }

    pub fn current(&self) -> Option<&Tab> {
        self.list.get(self.active)
    }
}

/// A tab that is being moved.
#[derive(Clone)]
struct DraggedTab {
    id: i64,
    title: SharedString,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        div()
            .px(r(0.8))
            .py(r(0.4))
            .rounded(z(6.))
            .text_size(r(0.85))
            .bg(Hsla::from(theme.tab_active_bg))
            .text_color(Hsla::from(theme.tab_active_fg))
            .child(self.title.clone())
    }
}

pub(crate) fn table_icon(kind: &str, theme: &Theme) -> (char, Color) {
    let color = match kind {
        "view" => theme.icon_view_fg,
        "materialized-view" => theme.icon_materialized_view_fg,
        _ => theme.icon_table_fg,
    };
    (icons::GRID_ON, color)
}

fn tab_icon(tab: &Tab, theme: &Theme) -> (char, Color) {
    match tab.kind {
        TabKind::Table => table_icon(tab.entity_kind.as_deref().unwrap_or("table"), theme),
        TabKind::Query => (icons::CODE, theme.icon_query_fg),
        TabKind::Shell => (icons::TERMINAL, theme.icon_query_fg),
        TabKind::TableProperties => {
            let (_, color) = table_icon(tab.entity_kind.as_deref().unwrap_or("table"), theme);
            (icons::CONSTRUCTION, color)
        }
        TabKind::TableBuilder => (icons::ADD, theme.icon_table_fg),
        TabKind::Settings => (icons::SETTINGS, theme.tab_fg),
        TabKind::ErDiagram => (icons::ACCOUNT_TREE, theme.tab_fg),
        _ => (icons::SETTINGS_BACKUP_RESTORE, theme.tab_fg),
    }
}

/// How a kind of table is stored.
pub(crate) fn table_kind_id(kind: TableKind) -> &'static str {
    match kind {
        TableKind::Table => "table",
        TableKind::View => "view",
        TableKind::MaterializedView => "materialized-view",
    }
}

impl Workspace {
    pub(crate) fn tabs(&self) -> Option<&Tabs> {
        self.session.as_ref().map(|session| &session.tabs)
    }

    fn tabs_mut(&mut self) -> Option<&mut Tabs> {
        self.session.as_mut().map(|session| &mut session.tabs)
    }

    /// Writes the order, the active tab and what changed.
    pub(crate) fn save_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let tabs = &mut session.tabs;
        tabs.active = tabs.active.min(tabs.list.len().saturating_sub(1));
        let mut result = Ok(());
        for (index, tab) in tabs.list.iter_mut().enumerate() {
            let position = (index + 1) as f64;
            let active = index == tabs.active;
            let same = tab.id != 0 && tab.position == position && tab.active == active;
            tab.position = position;
            tab.active = active;
            if same {
                continue;
            }
            match session.connection.id {
                Some(connection) => match State::get(cx).database.save_tab(connection, tab) {
                    Ok(id) => tab.id = id,
                    Err(error) => result = Err(error),
                },
                None if tab.id == 0 => {
                    tabs.unsaved_id -= 1;
                    tab.id = tabs.unsaved_id;
                }
                None => {}
            }
        }
        self.check(result, window, cx);
        cx.notify();
    }

    /// Opens a tab, or goes to the one that already shows the same.
    pub(crate) fn open_tab(
        &mut self,
        tab: Tab,
        in_background: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tabs) = self.tabs_mut() else {
            return;
        };
        let open = tabs.list.iter().position(|other| other.same_content(&tab));
        let index = open.unwrap_or_else(|| {
            tabs.list.push(tab);
            tabs.list.len() - 1
        });
        if !in_background || tabs.list.len() == 1 {
            tabs.active = index;
            self.save_tabs(window, cx);
            // Not on something that is no longer shown.
            self.focus_tab(window, cx);
            return;
        }
        self.save_tabs(window, cx);
    }

    pub(crate) fn open_table(
        &mut self,
        table: &Table,
        structure: bool,
        in_background: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = match structure {
            true => TabKind::TableProperties,
            false => TabKind::Table,
        };
        let tab = Tab {
            schema: table.schema.clone(),
            entity: Some(table.name.clone()),
            entity_kind: Some(table_kind_id(table.kind).into()),
            ..Tab::new(kind, table.name.clone())
        };
        self.open_tab(tab, in_background, window, cx);
    }

    /// A shell for Redis, and a query for the others.
    pub(crate) fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let redis = self
            .session
            .as_ref()
            .is_some_and(|session| session.connection.kind == ConnectionKind::Redis);
        let kind = if redis {
            TabKind::Shell
        } else {
            TabKind::Query
        };
        self.new_tab_of(kind, window, cx);
    }

    pub(crate) fn new_tab_of(
        &mut self,
        kind: TabKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tabs) = self.tabs() else {
            return;
        };
        let name = match kind {
            TabKind::Query => "Query",
            TabKind::Shell => "Shell",
            _ => {
                self.open_tab(Tab::new(kind, "New Table"), false, window, cx);
                return;
            }
        };
        let numbers = tabs.list.iter().filter_map(|tab| {
            let number = tab.title.strip_prefix(name)?.strip_prefix(" #")?;
            number.parse::<u32>().ok()
        });
        let title = format!("{name} #{}", numbers.max().unwrap_or(0) + 1);
        self.open_tab(Tab::new(kind, title), false, window, cx);
    }

    pub(crate) fn go_to_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tabs) = self.tabs_mut()
            && index < tabs.list.len()
        {
            tabs.active = index;
            self.save_tabs(window, cx);
            self.focus_tab(window, cx);
        }
    }

    pub(crate) fn next_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tabs) = self.tabs().filter(|tabs| !tabs.list.is_empty()) {
            let count = tabs.list.len() as isize;
            let index = (tabs.active as isize + step).rem_euclid(count);
            self.go_to_tab(index as usize, window, cx);
        }
    }

    /// Closes tabs, after asking if something would be lost.
    pub(crate) fn close_tabs(
        &mut self,
        ids: Vec<i64>,
        force: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tabs) = self.tabs() else {
            return;
        };
        let closing = tabs.list.iter().filter(|tab| ids.contains(&tab.id));
        let unsaved: Vec<_> = closing.filter(|tab| tab.unsaved_changes).collect();
        if !force && !unsaved.is_empty() {
            let (title, message, yes) = match (ids.len(), unsaved.as_slice()) {
                (1, [tab]) => (
                    format!("Really close {}?", tab.title),
                    "You will lose unsaved changes".to_string(),
                    "Close Tab",
                ),
                _ => (
                    "Close all tabs?".into(),
                    format!("You have {} unsaved tabs. Are you sure?", unsaved.len()),
                    "Close Tabs",
                ),
            };
            let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.close_tabs(ids.clone(), true, window, cx);
            };
            self.confirm(title, message, yes, run, window, cx);
            return;
        }
        if !force && self.is_working(&ids) {
            let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.close_tabs(ids.clone(), true, window, cx);
            };
            let message = "What it is doing will be stopped";
            self.confirm(
                "Really close the tab?",
                message,
                "Close Tab",
                run,
                window,
                cx,
            );
            return;
        }
        self.write_texts(cx);
        self.drop_queries(&ids, window, cx);
        let Some(session) = &mut self.session else {
            return;
        };
        let tabs = &mut session.tabs;
        let active = tabs.current().map(|tab| tab.id);
        let before = tabs.list[..tabs.active.min(tabs.list.len())]
            .iter()
            .filter(|tab| !ids.contains(&tab.id))
            .count();
        let mut closed = Vec::new();
        tabs.list.retain(|tab| {
            let close = ids.contains(&tab.id);
            if close {
                closed.push(tab.clone());
            }
            !close
        });
        for id in &ids {
            session.tables.remove(id);
            session.structures.remove(id);
            session.builders.remove(id);
            session.tools.remove(id);
            session.diagrams.remove(id);
        }
        let still_open = tabs.list.iter().position(|tab| Some(tab.id) == active);
        tabs.active = still_open.unwrap_or(before);
        let result = match session.connection.id {
            Some(_) => {
                let ids: Vec<_> = closed.iter().map(|tab| tab.id).collect();
                State::get(cx).database.close_tabs(&ids)
            }
            None => {
                tabs.closed.extend(closed);
                Ok(())
            }
        };
        self.check(result, window, cx);
        self.save_tabs(window, cx);
        self.focus_tab(window, cx);
    }

    pub(crate) fn close_active_tab(
        &mut self,
        force: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.tabs().and_then(Tabs::current) {
            self.close_tabs(vec![tab.id], force, window, cx);
        }
    }

    /// Closes the tabs of a table that is about to be dropped.
    pub(crate) fn close_table_tabs(
        &mut self,
        table: &TableRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tabs) = self.tabs() else {
            return;
        };
        let of_table = tabs
            .list
            .iter()
            .filter(|tab| tab.schema == table.schema && tab.entity.as_ref() == Some(&table.name));
        let ids: Vec<_> = of_table.map(|tab| tab.id).collect();
        if !ids.is_empty() {
            self.close_tabs(ids, true, window, cx);
        }
    }

    pub(crate) fn reopen_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let last = match session.connection.id {
            Some(id) => State::get(cx)
                .database
                .closed_tabs(id, 1)
                .map(|mut tabs| tabs.pop()),
            None => Ok(session.tabs.closed.pop()),
        };
        if let Some(mut tab) = self.check(last, window, cx).flatten() {
            // So that it is written, even at the same place.
            tab.position = 0.;
            self.open_tab(tab, false, window, cx);
        }
    }

    fn move_tab(&mut self, id: i64, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tabs) = self.tabs_mut() else {
            return;
        };
        let active = tabs.current().map(|tab| tab.id);
        if let Some(from) = tabs.list.iter().position(|tab| tab.id == id) {
            let tab = tabs.list.remove(from);
            tabs.list.insert(to.min(tabs.list.len()), tab);
            let index = tabs.list.iter().position(|tab| Some(tab.id) == active);
            tabs.active = index.unwrap_or(0);
        }
        self.save_tabs(window, cx);
    }

    fn tab_menu(&self, index: usize) -> Vec<Item> {
        let Some(tabs) = self.tabs() else {
            return vec![];
        };
        let tab = tabs.list[index].clone();
        let close = |label, ids: Vec<i64>| {
            let none = ids.is_empty();
            Item::new(
                label,
                move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    this.close_tabs(ids.clone(), false, window, cx);
                },
            )
            .disabled(none)
        };
        let ids: Vec<_> = tabs.list.iter().map(|tab| tab.id).collect();
        let others = ids.iter().copied().filter(|id| *id != tab.id).collect();
        let mut items = vec![
            close("Close", vec![tab.id]),
            close("Close Others", others),
            close("Close All", ids.clone()),
            close("Close Tabs to Right", ids[index + 1..].to_vec()),
            Item::separator(),
        ];
        if matches!(tab.kind, TabKind::Query | TabKind::Shell) {
            let copy = Tab {
                id: 0,
                saved_query_id: None,
                history_id: None,
                unsaved_text: match self
                    .session
                    .as_ref()
                    .and_then(|s| s.query_tabs.get(&tab.id))
                {
                    Some(query) => Some(query.text.clone()),
                    None => tab.unsaved_text.clone(),
                },
                unsaved_changes: true,
                ..tab.clone()
            };
            items.push(Item::new("Duplicate", move |this, window, cx| {
                this.open_tab(copy.clone(), false, window, cx);
            }));
        }
        if let Some(name) = tab.entity {
            items.push(Item::new("Copy Entity Name", move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(name.clone()));
            }));
        }
        items
    }

    pub(crate) fn render_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(session) = &self.session else {
            return div().into_any_element();
        };
        let theme = theme(cx);
        let redis = session.connection.kind == ConnectionKind::Redis;
        let headers: Vec<_> = (0..session.tabs.list.len())
            .map(|index| self.render_tab(index, cx))
            .collect();
        let add = icon_button("add-tab", icons::ADD, "New Tab", 16., cx)
            .on_click(cx.listener(|this, _, window, cx| this.new_tab(window, cx)))
            .seen();
        let choose = icon_button("add-tab-menu", icons::ARROW_DROP_DOWN, "More", 16., cx);
        let choices = move |_: &Self, _: &mut Window, _: &mut Context<Self>| {
            let item = |label, kind| {
                Item::new(
                    label,
                    move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        this.new_tab_of(kind, window, cx);
                    },
                )
                .icon(icons::CODE)
            };
            let keys = if cfg!(target_os = "macos") {
                "⌘T"
            } else {
                "Ctrl+T"
            };
            match redis {
                true => vec![
                    item("Add Shell", TabKind::Shell).shortcut(Some(keys.into())),
                    item("Add Query", TabKind::Query),
                ],
                false => vec![item("Add Query", TabKind::Query).shortcut(Some(keys.into()))],
            }
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(z(38.))
            .border_b_1()
            .border_color(Hsla::from(theme.palette.gray.alpha(5)))
            .bg(Hsla::from(theme.tabs_header_bg))
            .child(
                div()
                    .id("tabs")
                    .flex()
                    .h_full()
                    .min_w(px(0.))
                    .overflow_x_scroll()
                    .track_scroll(&self.tab_scroll)
                    .children(headers),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(z(6.))
                    .px(z(11.))
                    .child(add)
                    // Only Redis has more than one kind.
                    .children(redis.then(|| self.with_menu("add-tab-menu", choose, choices, cx))),
            )
            .into_any_element()
    }

    fn render_tab(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme(cx);
        let tabs = &self.session.as_ref().expect("connected").tabs;
        let (tab, active) = (&tabs.list[index], tabs.active == index);
        let id = tab.id;
        let (glyph, color) = tab_icon(tab, theme);
        let fg = match active {
            true => theme.tab_active_fg,
            false => theme.tab_fg,
        };
        // Tells the two tabs a table can have apart. `all` says nothing.
        let scope = match tab.kind {
            TabKind::TableProperties => Some("structure".to_string()),
            _ => match tab.title_scope.as_deref() {
                Some("custom") => Some("filtered".into()),
                scope => scope.filter(|scope| *scope != "all").map(Into::into),
            },
        };
        let muted = Hsla::from(theme.palette.gray.solid(10));
        let group = SharedString::from(format!("tab-{index}"));
        let dragged = DraggedTab {
            id,
            title: tab.title.clone().into(),
        };
        let line = Hsla::from(theme.palette.primary.solid(9));
        let hover = Hsla::from(theme.palette.gray.alpha(4));
        div()
            .id(("tab", index))
            .role(Role::Tab)
            .aria_label(tab.title.clone())
            .aria_selected(active)
            .group(group.clone())
            .flex()
            .flex_none()
            .items_center()
            .relative()
            .h_full()
            .max_w(z(260.))
            .pl(z(4.))
            .pr(z(8.))
            .border_r_1()
            .border_color(transparent_black())
            .text_size(r(0.93))
            .text_color(Hsla::from(fg))
            .cursor_pointer()
            .when(!active, |this| this.hover(move |style| style.bg(hover)))
            .when(active, |this| {
                let mark = div().absolute().left_0().right_0().bottom_0().h(z(3.));
                this.child(mark.bg(line))
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_center()
                    .w(z(29.))
                    .child(icon(glyph).text_size(z(15.)).text_color(Hsla::from(color))),
            )
            .child(div().min_w(px(0.)).truncate().child(tab.title.clone()))
            .children(scope.map(|scope| {
                div()
                    .flex_none()
                    .ml(z(6.))
                    .text_size(z(12.))
                    .text_color(muted)
                    .child(scope)
            }))
            .child(
                div()
                    .id(("close-tab", index))
                    .aria_label("Close Tab")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(z(20.))
                    .ml(z(4.))
                    .rounded(z(4.))
                    .hover(move |style| style.bg(hover))
                    .child(match tab.unsaved_changes {
                        true => icon(icons::FIBER_MANUAL_RECORD).text_size(z(10.)),
                        false => icon(icons::CLOSE).text_size(z(12.)).when(!active, |this| {
                            this.invisible().group_hover(group, |style| style.visible())
                        }),
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_tabs(vec![id], false, window, cx);
                    }))
                    .seen(),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.go_to_tab(index, window, cx)))
            .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.is_middle_click() {
                    this.close_tabs(vec![id], false, window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let items = this.tab_menu(index);
                    this.open_context_menu(event.position, items, cx);
                }),
            )
            .on_drag(dragged, |tab, _, _, cx| cx.new(|_| tab.clone()))
            .drag_over::<DraggedTab>(move |style, _, _, _| style.border_color(line))
            .on_drop(cx.listener(move |this, tab: &DraggedTab, window, cx| {
                this.move_tab(tab.id, index, window, cx);
            }))
            .seen()
    }

    /// What the active tab shows.
    pub(crate) fn render_tab_content(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(table) = self.active_table() {
            return self.render_table(table, window, cx);
        }
        if let Some(query) = self.active_query() {
            return self.render_query(query, window, cx);
        }
        if let Some(structure) = self.active_structure() {
            return self.render_structure(structure, window, cx);
        }
        if let Some(builder) = self.active_builder() {
            return self.render_builder(builder, window, cx);
        }
        if let Some((id, diagram)) = self.active_diagram() {
            return self.render_diagram(id, diagram, window, cx);
        }
        if let Some((id, tool)) = self.active_tool() {
            return self.render_tool(id, tool, window, cx);
        }
        let Some(tab) = self.tabs().and_then(Tabs::current) else {
            return self.render_hints(cx);
        };
        // Only Redis has none of the others.
        self.render_unsupported(tab.kind, cx)
    }

    /// Shortcuts, shown when no tab is open.
    fn render_hints(&self, cx: &mut Context<Self>) -> AnyElement {
        let hints = vec![
            ("New Tab", fixed_keys(&["⌘", "T"], &["Ctrl", "T"])),
            (
                "Reopen Last Closed Tab",
                all_keys("tab.reopenLastClosedTab", cx),
            ),
            (
                "Toggle Primary Sidebar",
                fixed_keys(&["⌘", "B"], &["Alt", "S"]),
            ),
            (
                "New Window",
                fixed_keys(&["⌘", "⇧", "N"], &["Ctrl", "Shift", "N"]),
            ),
        ];
        self.render_key_hints(hints, cx)
    }

    /// Names and their shortcuts, in the middle of an empty place.
    pub(crate) fn render_key_hints(
        &self,
        hints: Vec<(&'static str, Vec<Vec<String>>)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = Hsla::from(theme(cx).palette.gray.solid(10));
        let search = ("Quick Search", all_keys("general.openQuickSearch", cx));
        let hints: Vec<_> = std::iter::once(search).chain(hints).collect();
        // Two columns, so that all shortcuts start at the same place.
        let names = hints.iter().map(|(name, keys)| {
            let lines = keys.len().max(1) as f32;
            div()
                .flex()
                .items_center()
                .h(z(35.8 + (lines - 1.) * 26.))
                .child(*name)
        });
        let names: Vec<_> = names.collect();
        let keys = hints.iter().map(|(_, keys)| {
            let lines = keys.len().max(1) as f32;
            let lines_of_keys = keys.iter().map(|keys| {
                div()
                    .flex()
                    .gap(z(4.))
                    .children(keys.iter().map(|key| kbd(key.clone(), cx)))
            });
            div()
                .flex()
                .flex_col()
                .justify_center()
                .gap(z(7.))
                .h(z(35.8 + (lines - 1.) * 26.))
                .children(lines_of_keys.collect::<Vec<_>>())
        });
        let keys: Vec<_> = keys.collect();
        let all = small(button(
            "all-shortcuts",
            "View all shortcuts ...",
            ButtonKind::Plain,
            cx,
        ))
        .mt(r(0.5))
        .text_color(muted)
        .on_click(|_, window, cx| {
            window.dispatch_action(Box::new(crate::KeyboardShortcuts), cx);
        })
        .seen();
        div()
            .flex()
            .flex_col()
            .size_full()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .text_size(z(13.3))
            .text_color(muted)
            .child(
                div()
                    .child(
                        div()
                            .flex()
                            .gap(z(7.5))
                            .child(div().children(names))
                            .child(div().children(keys)),
                    )
                    .child(div().flex().child(all)),
            )
            .into_any_element()
    }
}

/// Every shortcut of an action, each as the names of its keys.
pub(crate) fn all_keys(action: &str, cx: &App) -> Vec<Vec<String>> {
    let shortcuts = State::get(cx).config.shortcuts(action, Os::CURRENT);
    let labels = shortcuts
        .iter()
        .map(|shortcut| shortcut.labels(Os::CURRENT));
    labels.collect()
}

pub(crate) fn fixed_keys(mac: &[&str], other: &[&str]) -> Vec<Vec<String>> {
    let keys = if cfg!(target_os = "macos") {
        mac
    } else {
        other
    };
    vec![keys.iter().map(|key| key.to_string()).collect()]
}
