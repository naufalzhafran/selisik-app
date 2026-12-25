//! The tab bar, and what the tabs show.

use crate::overlay::{Dialog, Item, Prompt};
use crate::{State, Workspace};
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::ConnectionKind;
use selisik_core::keybindings::Os;
use selisik_core::tab::{Tab, TabKind};
use selisik_db::{Table, TableKind, TableRef};
use selisik_ui::controls::*;
use selisik_ui::{Color, Theme, icons, theme};
use std::rc::Rc;

/// The two main pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    /// Tables, and what is done with them, such as exports and diagrams.
    Tables,
    Queries,
}

impl Page {
    pub fn of(kind: TabKind) -> Self {
        match kind {
            TabKind::Query | TabKind::Shell => Self::Queries,
            _ => Self::Tables,
        }
    }
}

/// Whether a tab shows a table, not a tool.
fn is_table(tab: &Tab) -> bool {
    matches!(tab.kind, TabKind::Table | TabKind::TableProperties)
}

/// Everything that is open. Each page shows one of them, and there is no bar
/// for the others: tables are found in the tree, and queries in their list.
pub(crate) struct Tabs {
    pub list: Vec<Tab>,
    pub page: Page,
    /// What the pages show, by the id of the tab.
    table: Option<i64>,
    query: Option<i64>,
    /// The table to go back to when a tool is closed.
    before: Option<i64>,
    /// The last id of a tab that is not saved. They are negative.
    unsaved_id: i64,
    /// Closed tabs of a connection that is not saved, the last one at the end.
    closed: Vec<Tab>,
}

impl Tabs {
    pub fn new(mut list: Vec<Tab>) -> Self {
        // Edits in tables are not kept when the app closes.
        for tab in &mut list {
            tab.unsaved_changes = false;
        }
        let of = |page: Page| list.iter().filter(move |tab| Page::of(tab.kind) == page);
        let active = |page: Page| of(page).find(|tab| tab.active).map(|tab| tab.id);
        let first = of(Page::Queries).next().map(|tab| tab.id);
        let (table, query) = (active(Page::Tables), active(Page::Queries));
        Self {
            page: match (table, query) {
                (None, Some(_)) => Page::Queries,
                _ => Page::Tables,
            },
            table,
            query: query.or(first),
            list,
            before: None,
            unsaved_id: 0,
            closed: vec![],
        }
    }

    fn shown(&self) -> Option<i64> {
        match self.page {
            Page::Tables => self.table,
            Page::Queries => self.query,
        }
    }

    pub fn current(&self) -> Option<&Tab> {
        let id = self.shown()?;
        self.list.iter().find(|tab| tab.id == id)
    }

    pub fn current_mut(&mut self) -> Option<&mut Tab> {
        let id = self.shown()?;
        self.list.iter_mut().find(|tab| tab.id == id)
    }

    /// The ids of the open queries, in order.
    pub fn queries(&self) -> Vec<i64> {
        let queries = self.list.iter();
        let queries = queries.filter(|tab| Page::of(tab.kind) == Page::Queries);
        queries.map(|tab| tab.id).collect()
    }

    /// `Query #3`, after the highest number there is.
    pub fn next_title(&self, name: &str) -> String {
        let numbers = self.list.iter().filter_map(|tab| {
            let number = tab.title.strip_prefix(name)?.strip_prefix(" #")?;
            number.parse::<u32>().ok()
        });
        format!("{name} #{}", numbers.max().unwrap_or(0) + 1)
    }

    /// Goes to a tab, and to its page.
    fn show(&mut self, id: i64) {
        let Some(tab) = self.list.iter().find(|tab| tab.id == id) else {
            return;
        };
        self.page = Page::of(tab.kind);
        match self.page {
            Page::Queries => self.query = Some(id),
            Page::Tables => {
                let shown = self.list.iter().find(|tab| Some(tab.id) == self.table);
                if let Some(shown) = shown.filter(|tab| is_table(tab)) {
                    self.before = Some(shown.id);
                }
                self.table = Some(id);
            }
        }
    }

    /// Takes tabs out, and shows something else if one of them was shown.
    fn remove(&mut self, ids: &[i64]) -> Vec<Tab> {
        let queries = self.queries();
        let gone = |id: &Option<i64>| id.is_some_and(|id| ids.contains(&id));
        if gone(&self.query) {
            let at = queries.iter().position(|id| Some(*id) == self.query);
            let at = at.unwrap_or(0);
            let next = queries[at..].iter().chain(queries[..at].iter().rev());
            self.query = next.copied().find(|id| !ids.contains(id));
        }
        if gone(&self.before) {
            self.before = None;
        }
        if gone(&self.table) {
            let shown = self.list.iter().find(|tab| Some(tab.id) == self.table);
            // From a table, there is nothing to go back to.
            self.table = match shown {
                Some(tab) if !is_table(tab) => self.before.take(),
                _ => None,
            };
        }
        let (closed, open) = std::mem::take(&mut self.list)
            .into_iter()
            .partition(|tab| ids.contains(&tab.id));
        self.list = open;
        closed
    }

    /// Another database was opened, which has other tables.
    pub fn leave_tables(&mut self) {
        (self.table, self.before) = (None, None);
        for tab in &mut self.list {
            tab.unsaved_changes = false;
        }
    }

    /// The tabs have new ids. `old` are those from before, in order.
    pub fn renumber(&mut self, old: &[i64]) {
        let ids = old.iter().zip(&self.list);
        let ids: Vec<_> = ids.map(|(old, tab)| (*old, tab.id)).collect();
        for id in [&mut self.table, &mut self.query, &mut self.before] {
            let new = ids.iter().find(|(old, _)| Some(*old) == *id);
            *id = new.map(|(_, new)| *new);
        }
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
        let shown = [tabs.table, tabs.query];
        let mut result = Ok(());
        for (index, tab) in tabs.list.iter_mut().enumerate() {
            let position = (index + 1) as f64;
            let active = shown.contains(&Some(tab.id));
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
    pub(crate) fn open_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tabs) = self.tabs_mut() else {
            return;
        };
        let open = tabs.list.iter().position(|other| other.same_content(&tab));
        let index = match open {
            Some(index) => {
                tabs.list[index].show_as(tab.kind);
                index
            }
            None => {
                tabs.list.push(tab);
                tabs.list.len() - 1
            }
        };
        // Gives it an id, if it is new.
        self.save_tabs(window, cx);
        if let Some(tab) = self.tabs().and_then(|tabs| tabs.list.get(index)) {
            self.go_to_tab(tab.id, window, cx);
        }
    }

    pub(crate) fn open_table(
        &mut self,
        table: &Table,
        structure: bool,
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
        self.open_tab(tab, window, cx);
        if structure
            && let Some(session) = &mut self.session
            && let Some(tab) = session.tabs.current()
            && let Some(structure) = session.structures.get_mut(&tab.id)
        {
            structure.diagram = false;
        }
    }

    /// Shows the rows or the columns of the table in the active tab.
    fn show_view(&mut self, columns: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let Some(tab) = session.tabs.current_mut() else {
            return;
        };
        tab.show_as(match columns {
            true => TabKind::TableProperties,
            false => TabKind::Table,
        });
        if columns && let Some(structure) = session.structures.get_mut(&tab.id) {
            structure.active = 0;
            structure.diagram = false;
        }
        self.save_tabs(window, cx);
        self.focus_tab(window, cx);
    }

    /// The two views of a table: its rows and its columns.
    pub(crate) fn view_pills(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(session) = &self.session else {
            return vec![];
        };
        let Some(tab) = session.tabs.current() else {
            return vec![];
        };
        let rows = tab.kind == TabKind::Table;
        let table = session.tables.get(&tab.id);
        let structure = session.structures.get(&tab.id);
        let edited = table.is_some_and(|table| table.pending(cx) > 0);
        // The other parts have their own mark when they are shown.
        let changed = structure.is_some_and(|structure| match rows {
            true => structure.pending(cx) > 0,
            false => structure.columns_changed(cx),
        });
        let columns =
            !rows && structure.is_none_or(|structure| structure.active == 0 && !structure.diagram);
        let views = [
            ("view-data", "Data", rows, edited),
            ("view-columns", "Columns", columns, changed),
        ];
        let views = views.map(|(id, name, active, dirty)| {
            let label = if dirty {
                format!("{name}*")
            } else {
                name.into()
            };
            pill(id, label, active, cx)
                .when(dirty, |this| this.tooltip(tooltip("Unsaved Changes")))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show_view(id == "view-columns", window, cx);
                }))
                .seen()
                .into_any_element()
        });
        views.into()
    }

    /// Whether a tab has edits in its rows or in its structure.
    pub(crate) fn mark_unsaved(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let rows = session.tables.get(&id);
        let rows = rows.is_some_and(|table| table.pending(cx) > 0);
        let structure = session.structures.get(&id);
        let structure = structure.is_some_and(|structure| structure.pending(cx) > 0);
        if let Some(tab) = session.tabs.list.iter_mut().find(|tab| tab.id == id) {
            tab.unsaved_changes = rows || structure;
        }
        cx.notify();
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
                self.open_tab(Tab::new(kind, "New Table"), window, cx);
                return;
            }
        };
        let title = tabs.next_title(name);
        self.open_tab(Tab::new(kind, title), window, cx);
    }

    pub(crate) fn go_to_tab(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tabs) = self.tabs_mut() {
            tabs.show(id);
            self.save_tabs(window, cx);
            // Not on something that is no longer shown.
            self.focus_tab(window, cx);
        }
    }

    pub(crate) fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tabs) = self.tabs_mut() else {
            return;
        };
        tabs.page = page;
        if page == Page::Queries && tabs.current().is_none() {
            return self.new_tab(window, cx);
        }
        self.focus_tab(window, cx);
        cx.notify();
    }

    /// Goes through the open queries.
    pub(crate) fn next_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tabs) = self.tabs().filter(|tabs| tabs.page == Page::Queries) else {
            return;
        };
        let queries = tabs.queries();
        if let Some(at) = queries.iter().position(|id| Some(*id) == tabs.query) {
            let index = (at as isize + step).rem_euclid(queries.len() as isize);
            self.go_to_tab(queries[index as usize], window, cx);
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
        // The text of a query can be opened again, but not edits in its result.
        let queries = self.session.as_ref().map(|session| &session.query_tabs);
        let edited = |tab: &Tab| {
            let query = queries.and_then(|queries| queries.get(&tab.id));
            let query = query.is_some_and(|q| q.pending(cx) > 0 || q.transaction.is_some());
            tab.unsaved_changes || query
        };
        let unsaved: Vec<_> = closing.filter(|tab| edited(tab)).collect();
        if !force && !unsaved.is_empty() {
            let (title, message, yes) = match (ids.len(), unsaved.as_slice()) {
                (1, [tab]) => (
                    format!("Really close {}?", tab.title),
                    "You will lose unsaved changes".to_string(),
                    "Close",
                ),
                _ => (
                    "Close all queries?".into(),
                    format!(
                        "{} of them have unsaved changes. Are you sure?",
                        unsaved.len()
                    ),
                    "Close All",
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
            self.confirm("Really close it?", message, "Close", run, window, cx);
            return;
        }
        self.write_texts(cx);
        self.drop_queries(&ids, window, cx);
        let Some(session) = &mut self.session else {
            return;
        };
        let tabs = &mut session.tabs;
        let closed = tabs.remove(&ids);
        for id in &ids {
            session.tables.remove(id);
            session.structures.remove(id);
            session.builders.remove(id);
            session.tools.remove(id);
            session.diagrams.remove(id);
        }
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
            self.open_tab(tab, window, cx);
        }
    }

    fn ask_rename_tab(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self
            .tabs()
            .and_then(|tabs| tabs.list.iter().find(|tab| tab.id == id));
        let Some(title) = tab.map(|tab| tab.title.clone()) else {
            return;
        };
        let prompt = Prompt {
            title: "Rename query".into(),
            warning: None,
            label: "Title",
            input: cx.new(|cx| InputState::new(window, cx).default_value(title)),
            yes: "Rename",
            submit: Rc::new(move |this, title, window, cx| {
                if title.is_empty() {
                    return Err("Title is required".into());
                }
                let tabs = this.tabs_mut().map(|tabs| &mut tabs.list);
                let tab = tabs.and_then(|tabs| tabs.iter_mut().find(|tab| tab.id == id));
                if let Some(tab) = tab {
                    tab.title = title;
                    // So that it is written, although it did not move.
                    tab.position = 0.;
                    this.save_tabs(window, cx);
                }
                Ok(())
            }),
            other: None,
            error: None,
        };
        self.open_dialog(Dialog::Prompt(prompt), window, cx);
    }

    /// The menu of an open query.
    pub(crate) fn tab_menu(&self, id: i64) -> Vec<Item> {
        let Some(session) = &self.session else {
            return vec![];
        };
        let Some(tab) = session.tabs.list.iter().find(|tab| tab.id == id) else {
            return vec![];
        };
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
        let all = session.tabs.queries();
        let others = all.iter().copied().filter(|other| *other != id).collect();
        let copy = Tab {
            id: 0,
            history_id: None,
            unsaved_text: match session.query_tabs.get(&id) {
                Some(query) => Some(query.text.clone()),
                None => tab.unsaved_text.clone(),
            },
            title: format!("{} copy", tab.title),
            ..tab.clone()
        };
        vec![
            Item::new("Rename", move |this, window, cx| {
                this.ask_rename_tab(id, window, cx);
            }),
            Item::new("Duplicate", move |this, window, cx| {
                this.open_tab(copy.clone(), window, cx);
            }),
            Item::separator(),
            close("Close", vec![id]),
            close("Close Others", others),
            close("Close All", all),
        ]
    }

    /// The switch between the two pages.
    pub(crate) fn render_pages_switch(&self, cx: &mut Context<Self>) -> AnyElement {
        let page = self.tabs().map(|tabs| tabs.page);
        let pages = [
            ("page-table", "Table", Page::Tables),
            ("page-query", "Query", Page::Queries),
        ];
        let pages = pages.map(|(id, name, to)| {
            pill(id, name, page == Some(to), cx)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.show_page(to, window, cx);
                }))
                .seen()
        });
        div()
            .flex()
            .flex_none()
            .h_full()
            .children(pages)
            .into_any_element()
    }

    /// The name of a tool, and a way back.
    fn render_tool_bar(&self, tab: &Tab, cx: &mut Context<Self>) -> AnyElement {
        let id = tab.id;
        let close = icon_button("close-tool", icons::CLOSE, "Close", 14., cx)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.close_tabs(vec![id], false, window, cx);
            }))
            .seen();
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(z(38.))
            .pl(z(14.))
            .pr(z(8.))
            .border_b_1()
            .border_color(Hsla::from(theme(cx).palette.gray.alpha(5)))
            .child(
                div()
                    .id("tool-title")
                    .aria_label(tab.title.clone())
                    .min_w(px(0.))
                    .truncate()
                    .text_size(r(0.93))
                    .font_weight(FontWeight::MEDIUM)
                    .child(tab.title.clone())
                    .seen(),
            )
            .child(close)
            .into_any_element()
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
        if let Some(structure) = self.shown_structure() {
            return self.render_structure(structure, window, cx);
        }
        let Some(tab) = self.tabs().and_then(Tabs::current) else {
            return self.render_hints(cx);
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.render_tool_bar(tab, cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .child(self.render_tool_content(tab.kind, window, cx)),
            )
            .into_any_element()
    }

    fn render_tool_content(
        &self,
        kind: TabKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(builder) = self.active_builder() {
            return self.render_builder(builder, window, cx);
        }
        if let Some((id, diagram)) = self.active_diagram() {
            return self.render_diagram(id, diagram, window, cx);
        }
        if let Some((id, tool)) = self.active_tool() {
            return self.render_tool(id, tool, window, cx);
        }
        // Only Redis has none of the others.
        self.render_unsupported(kind, cx)
    }

    /// Shortcuts, shown when nothing is open.
    fn render_hints(&self, cx: &mut Context<Self>) -> AnyElement {
        let hints = vec![
            ("New Query", fixed_keys(&["⌘", "T"], &["Ctrl", "T"])),
            (
                "Reopen Last Closed",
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
