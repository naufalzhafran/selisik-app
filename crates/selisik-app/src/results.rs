//! The results of a query: choosing one, searching, sorting, copying, editing.

use crate::cell;
use crate::copy::{self, Cells, Format};
use crate::grid::{GridEvent, Mark, Target};
use crate::overlay::Item;
use crate::query::{QueryTab, rows_text};
use crate::sheet::Sheet;
use crate::table::{grid_columns, grouped, keys, plural};
use crate::tabs::{all_keys, fixed_keys};
use crate::{State, Workspace, toggle_sidebar};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::ConnectionKind;
use selisik_db::edit::{self, ResultColumn};
use selisik_db::{Changes, Column, Direction, Insert, QueryResult, Rows, TabId, TableRef};
use selisik_db::{Update, Value};
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};
use std::cmp::Ordering;

const READ_ONLY: &str = "Read Only Mode is enabled for this connection. Editing is disabled.";
const NOT_ENOUGH: &str =
    "There is not enough information in the result set to generate an update query.";

/// Numbers by size, everything else as text. NULL comes first.
fn compare(a: &Value, b: &Value) -> Ordering {
    let number = |value: &Value| match value {
        Value::Bool(value) => Some(f64::from(u8::from(*value))),
        Value::Int(value) => Some(*value as f64),
        Value::UInt(value) => Some(*value as f64),
        Value::Float(value) => Some(*value),
        Value::Decimal(text) => text.parse().ok(),
        _ => None,
    };
    match (a, b) {
        (Value::Null, Value::Null) => Ordering::Equal,
        (Value::Null, _) => Ordering::Less,
        (_, Value::Null) => Ordering::Greater,
        // Too large to be compared as fractions.
        (Value::Int(a), Value::Int(b)) => a.cmp(b),
        (Value::UInt(a), Value::UInt(b)) => a.cmp(b),
        (Value::Text(a), Value::Text(b)) => a.cmp(b),
        _ => match (number(a), number(b)) {
            (Some(a), Some(b)) => a.total_cmp(&b),
            _ => cell::text(a).cmp(&cell::text(b)),
        },
    }
}

/// The rows of a result that contain the text, in the order to show them.
fn arrange(rows: &[Vec<Value>], search: &str, sort: Option<(usize, Direction)>) -> Vec<usize> {
    let term = search.trim().to_lowercase();
    let has = |index: &usize| {
        let mut values = rows[*index].iter();
        term.is_empty() || values.any(|value| cell::text(value).to_lowercase().contains(&term))
    };
    let mut order: Vec<_> = (0..rows.len()).filter(has).collect();
    if let Some((column, direction)) = sort {
        order.sort_by(|a, b| {
            let found = compare(&rows[*a][column], &rows[*b][column]);
            match direction {
                Direction::Asc => found,
                Direction::Desc => found.reverse(),
            }
        });
    }
    order
}

/// Whether a column can be written: its row must be found by a key that is in
/// the result exactly once. With a table joined to itself, it is there twice.
fn writable(sources: &[ResultColumn], index: usize) -> bool {
    let Some(column) = sources.get(index).filter(|column| column.is_editable()) else {
        return false;
    };
    let Some(table) = column.source.as_ref().map(|source| &source.table) else {
        return false;
    };
    let keys = key_columns(sources, table);
    let mut names: Vec<_> = keys.iter().map(|(_, name)| *name).collect();
    let count = names.len();
    names.sort_unstable();
    names.dedup();
    count > 0 && names.len() == count
}

fn key_columns<'a>(sources: &'a [ResultColumn], table: &TableRef) -> Vec<(usize, &'a str)> {
    let sources = sources.iter().enumerate();
    let keys = sources.filter_map(|(index, column)| {
        let source = column.source.as_ref()?;
        (source.primary_key && source.table == *table).then_some((index, &*source.column.name))
    });
    keys.collect()
}

/// The changes to the tables behind the edited cells.
fn changes(sheet: &Sheet, sources: &[ResultColumn]) -> Changes {
    let updates = sheet.updates().into_iter().filter_map(|(row, column)| {
        let source = sources.get(column)?.source.as_ref()?;
        let row = &sheet.rows[row];
        let saved = row.saved.as_ref()?;
        let keys = key_columns(sources, &source.table).into_iter();
        Some(Update {
            table: source.table.clone(),
            keys: keys
                .map(|(index, name)| (name.to_string(), saved[index].clone()))
                .collect(),
            column: source.column.name.clone(),
            value: row.values[column].clone(),
        })
    });
    Changes {
        updates: updates.collect(),
        ..Changes::default()
    }
}

/// The columns of a result by their place, because names can come twice.
fn result_columns(result: &QueryResult, sources: &[ResultColumn]) -> Vec<Column> {
    let fields = result.data.fields.iter().enumerate();
    let column = |(index, field): (usize, &selisik_db::Field)| {
        let source = sources.get(index).and_then(|column| column.source.as_ref());
        let known = source.map(|source| source.column.clone());
        Column {
            name: field.name.clone(),
            data_type: match (&field.data_type, &known) {
                (Some(name), _) => name.clone(),
                (_, Some(column)) => column.data_type.clone(),
                _ => String::new(),
            },
            binary: field.binary,
            // Which the grid does not let anyone edit.
            generated: !writable(sources, index),
            ..known.unwrap_or_default()
        }
    };
    fields.map(column).collect()
}

impl QueryTab {
    fn term(&self, cx: &App) -> String {
        let input = self.search.as_ref();
        input.map_or(String::new(), |input| input.read(cx).value().to_string())
    }
}

impl Workspace {
    pub(crate) fn show_results(
        &mut self,
        key: TabId,
        results: Vec<QueryResult>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(query) = self.query_mut(key) else {
            return;
        };
        let with_rows = |result: &QueryResult| !result.data.rows.is_empty();
        let last = results.iter().rposition(with_rows);
        let selected = last.unwrap_or(results.len().saturating_sub(1));
        query.results = results;
        self.select_result(key, selected, window, cx);
    }

    fn select_result(
        &mut self,
        key: TabId,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(query) = self.query_mut(key) else {
            return;
        };
        query.selected = index;
        query.editing = false;
        query.sources.clear();
        query.search = None;
        query.grid.update(cx, |grid, _| {
            grid.sort = None;
            grid.columns.clear();
        });
        self.fill_grid(key, window, cx);
    }

    /// Puts the rows of the selected result into the grid.
    fn fill_grid(&mut self, key: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let kind = session.connection.kind;
        let config = &State::get(cx).config;
        let wide = (
            config.number("ui.tableTable.defaultColumnWidth") as f32,
            config.number("ui.tableTable.largeFieldWidth") as f32,
        );
        let found = session.query_tabs.values_mut();
        let Some(query) = found.into_iter().find(|query| query.key == key) else {
            return;
        };
        let term = query.term(cx);
        let Some(result) = query.results.get(query.selected) else {
            return;
        };
        let grid = query.grid.clone();
        let columns = result_columns(result, &query.sources);
        let rows = &result.data.rows;
        query.order = arrange(rows, &term, grid.read(cx).sort);
        let values = query
            .order
            .iter()
            .map(|index| rows[*index].clone())
            .collect();
        let editing = query.editing;
        let mut shown = grid_columns(&columns, &[], &[], kind, &[]);
        for column in &mut shown {
            column.right = false;
            let name = &columns[column.index];
            column.mark = Mark::None;
            column.tooltip = format!("{} {}", name.name, name.data_type).trim().into();
            column.sortable = true;
            if let Some(source) = query.sources.get(column.index)
                && editing
            {
                if source
                    .source
                    .as_ref()
                    .is_some_and(|source| source.primary_key)
                {
                    column.mark = Mark::Primary;
                } else if let Some(problem) = source.problem {
                    column.tooltip += "\n";
                    column.tooltip += problem.message();
                }
            }
            if columns.len() > 30 {
                let large = cell::is_large(&name.data_type);
                column.width = if large { wide.1 } else { wide.0 };
            }
        }
        session.viewer.stale = true;
        grid.update(cx, |grid, cx| {
            grid.editable = editing;
            grid.insertable = false;
            // SQLite does not know the types of results.
            grid.types = kind != ConnectionKind::Sqlite;
            // The columns stay as they were left while only the rows change.
            if grid.columns.len() == shown.len() {
                for column in &mut shown {
                    let before = grid.columns.iter().find(|c| c.index == column.index);
                    column.width = before.map_or(0., |before| before.width);
                }
                let place = |index| grid.columns.iter().position(|c| c.index == index);
                shown.sort_by_key(|column| place(column.index));
            }
            grid.columns = shown;
            grid.set_sheet(Sheet::new(columns, vec![], values), cx);
            grid.fit_new(window);
        });
        cx.notify();
    }

    pub(crate) fn result_event(
        &mut self,
        key: TabId,
        event: &GridEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            GridEvent::Menu(target, position) => {
                let items = self.result_menu(*target, cx);
                if !items.is_empty() {
                    self.open_context_menu(*position, items, cx);
                }
            }
            GridEvent::Sort(column) => {
                let Some(query) = self.query(key) else {
                    return;
                };
                if query.pending(cx) > 0 || query.applying {
                    let text = "Discard or apply your changes to sort the results";
                    return self.toast(Tone::Warning, text, window, cx);
                }
                query.grid.update(cx, |grid, _| {
                    let to = match grid.sort {
                        Some((same, Direction::Asc)) if same == *column => Direction::Desc,
                        _ => Direction::Asc,
                    };
                    grid.sort = Some((*column, to));
                });
                self.fill_grid(key, window, cx);
            }
            GridEvent::Edited => {
                if let Some(query) = self.query_mut(key) {
                    query.error = None;
                }
                self.viewer_changed(cx);
            }
            GridEvent::Selected => self.viewer_changed(cx),
            GridEvent::Problem(text) => self.toast(Tone::Danger, text.clone(), window, cx),
            GridEvent::Layout | GridEvent::OpenKey(..) => {}
        }
        cx.notify();
    }

    fn result_menu(&self, target: Target, cx: &App) -> Vec<Item> {
        let Some(query) = self.active_query() else {
            return vec![];
        };
        let grid = query.grid.read(cx);
        let Some((row, column)) = grid.active() else {
            return vec![];
        };
        let editable = grid.can_edit(row, column);
        let (rows, columns) = grid.selection();
        let can_null = columns
            .iter()
            .any(|column| rows.iter().any(|row| grid.can_edit(*row, *column)));
        let view = Item::new("View as JSON", |_, _, cx| {
            if !State::get(cx).settings().secondary_sidebar_open {
                toggle_sidebar(false, cx);
            }
        })
        .icon(icons::DATA_OBJECT);
        let set_null = Item::new("Set as NULL", |this, window, cx| {
            this.with_grid(window, cx, |grid, _, cx| grid.set_null(cx));
        })
        .shortcut(keys("tableTable.nullSelection", cx))
        .disabled(!can_null);
        let search = Item::new("Search results", |this, window, cx| {
            this.open_result_search(window, cx);
        })
        .shortcut(keys("queryEditor.openTableFilter", cx));
        let copies = self.copy_items(cx);
        let widths = self.width_items(column, cx);
        match target {
            Target::Cell => {
                let verb = if editable { "Edit" } else { "View" };
                let mut items = vec![
                    view,
                    Item::separator(),
                    Item::new(format!("{verb} in modal"), |this, window, cx| {
                        this.open_value_editor(window, cx);
                    })
                    .shortcut(keys("tableTable.openEditorModal", cx)),
                    set_null,
                    Item::separator(),
                ];
                items.extend(copies);
                items.extend([
                    Item::separator(),
                    Item::new("Paste", |this, window, cx| {
                        this.with_grid(window, cx, |grid, _, cx| grid.paste(cx));
                    })
                    .shortcut(keys("general.pasteSelection", cx))
                    .disabled(!editable),
                    Item::separator(),
                    search,
                ]);
                items
            }
            Target::Row => {
                let mut items = vec![view, Item::separator()];
                items.extend(copies);
                items.extend([Item::separator(), search]);
                items
            }
            Target::Column | Target::Corner => {
                let mut items = copies;
                items.push(Item::separator());
                items.extend(widths);
                items.extend([Item::separator(), search]);
                items
            }
            Target::Empty => vec![],
        }
    }

    pub(crate) fn step_result(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = self.active_query() else {
            return;
        };
        let to = query.selected.checked_add_signed(by);
        if let Some(to) = to.filter(|to| *to < query.results.len()) {
            self.choose_result(to, window, cx);
        }
    }

    fn choose_result(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = self.active_query() else {
            return;
        };
        if query.pending(cx) > 0 || query.applying {
            let text = "Discard or apply your changes to switch result sets";
            return self.toast(Tone::Warning, text, window, cx);
        }
        self.select_result(query.key, index, window, cx);
    }

    pub(crate) fn switch_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = self.active_query() else {
            return;
        };
        let editor = query.editor.read(cx).is_focused(window, cx);
        match editor && !query.results.is_empty() {
            true => query.grid.focus_handle(cx).focus(window, cx),
            false => self.focus_tab(window, cx),
        }
    }

    pub(crate) fn open_result_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = self
            .active_query()
            .filter(|query| !query.results.is_empty())
        else {
            return;
        };
        let key = query.key;
        if query.pending(cx) > 0 || query.applying {
            let text = "Discard or apply your changes to search the results";
            return self.toast(Tone::Warning, text, window, cx);
        }
        let input = query.search.clone().unwrap_or_else(|| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search Results"));
            cx.subscribe_in(&input, window, move |this, _, event, window, cx| {
                if let InputEvent::Change = event {
                    this.fill_grid(key, window, cx);
                }
            })
            .detach();
            input
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        if let Some(query) = self.active_query_mut() {
            query.search = Some(input);
        }
        cx.notify();
    }

    pub(crate) fn close_result_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = self.active_query_mut() else {
            return;
        };
        query.search = None;
        let (key, grid) = (query.key, query.grid.clone());
        if query.pending(cx) == 0 {
            self.fill_grid(key, window, cx);
        }
        grid.focus_handle(cx).focus(window, cx);
    }

    /// Why the selected result cannot be edited, if it is known without asking.
    fn edit_problem(&self, query: &QueryTab) -> Option<&'static str> {
        let session = self.session.as_ref()?;
        if session.driver.read_only() {
            return Some(READ_ONLY);
        }
        let result = query.results.get(query.selected)?;
        let listing = !result.data.fields.is_empty() && session.driver.dialect().is_some();
        (!listing).then_some(NOT_ENOUGH)
    }

    fn toggle_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(query), Some(session)) = (self.active_query(), &self.session) else {
            return;
        };
        let key = query.key;
        if query.applying || query.running.is_some() {
            return;
        }
        if query.editing {
            if query.pending(cx) > 0 {
                let run = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    this.discard_result(window, cx);
                    this.toggle_editing(window, cx);
                };
                let text = "This will discard your changes. Are you sure?";
                return self.confirm("Confirmation", text, "I'm Sure", run, window, cx);
            }
            if let Some(query) = self.query_mut(key) {
                query.editing = false;
                query.sources.clear();
            }
            return self.fill_grid(key, window, cx);
        }
        if let Some(problem) = self.edit_problem(query) {
            return self.toast(Tone::Danger, problem, window, cx);
        }
        let Some(result) = query.results.get(query.selected) else {
            return;
        };
        let selected = query.selected;
        let (sql, fields) = (result.text.clone(), result.data.fields.clone());
        let driver = session.driver.clone();
        let work = async move {
            let found = edit::result_columns(&*driver, &sql, &fields).await;
            (sql, found)
        };
        let done = move |this: &mut Self,
                         (sql, found): (String, selisik_db::Result<Vec<ResultColumn>>),
                         window: &mut Window,
                         cx: &mut Context<Self>| {
            let Some(sources) = this.check_driver(found, window, cx) else {
                return;
            };
            let Some(query) = this.query_mut(key) else {
                return;
            };
            // Another query may have been run since.
            let same = query.selected == selected
                && query.results.get(selected).is_some_and(|r| r.text == sql);
            if !same || query.running.is_some() {
                return;
            }
            if !(0..sources.len()).any(|index| writable(&sources, index)) {
                let no_key = sources
                    .iter()
                    .any(|column| column.problem == Some(edit::Problem::NoPrimaryKey));
                let text = match no_key {
                    true => {
                        "Editing results cannot be enabled because no primary keys are \
                         included in the query"
                    }
                    false => NOT_ENOUGH,
                };
                return this.toast(Tone::Danger, text, window, cx);
            }
            query.editing = true;
            query.sources = sources;
            this.fill_grid(key, window, cx);
        };
        self.run_in_session(work, done, window, cx);
    }

    fn discard_result(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(query) = self.active_query_mut().filter(|query| !query.applying) {
            query.error = None;
            self.with_grid(window, cx, |grid, _, cx| grid.discard(cx));
        }
    }

    pub(crate) fn apply_result(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_grid(window, cx, |grid, window, cx| grid.finish(window, cx));
        let Some(driver) = self.session.as_ref().map(|s| s.driver.clone()) else {
            return;
        };
        let Some(query) = self.active_query_mut() else {
            return;
        };
        if query.applying || query.running.is_some() || query.pending(cx) == 0 {
            return;
        }
        let changes = changes(&query.grid.read(cx).sheet, &query.sources);
        let (key, tab) = (query.key, query.own_connection());
        query.applying = true;
        query.error = None;
        query.grid.update(cx, |grid, cx| {
            grid.editable = false;
            cx.notify();
        });
        cx.notify();
        let work = async move { driver.apply_changes(&changes, tab).await };
        let done = move |this: &mut Self,
                         result: selisik_db::Result<Vec<Rows>>,
                         window: &mut Window,
                         cx: &mut Context<Self>| {
            let Some(query) = this.query_mut(key) else {
                return;
            };
            query.applying = false;
            let grid = query.grid.clone();
            grid.update(cx, |grid, _| grid.editable = true);
            match result {
                Ok(_) => {
                    grid.update(cx, |grid, cx| {
                        let cells = grid.sheet.saved(&[]);
                        grid.show_saved(cells, cx);
                    });
                    // So that sorting and switching show the new values.
                    let rows = &grid.read(cx).sheet.rows;
                    if let Some(result) = query.results.get_mut(query.selected) {
                        for row in rows {
                            let place = query.order.get(row.id as usize);
                            let old = place.and_then(|at| result.data.rows.get_mut(*at));
                            if let Some(old) = old {
                                old.clone_from(&row.values);
                            }
                        }
                    }
                }
                Err(error) => {
                    query.error = Some(error.to_string());
                    grid.update(cx, |grid, cx| {
                        grid.sheet.failed = true;
                        cx.notify();
                    });
                    if matches!(error, selisik_db::Error::Connect(_)) {
                        this.check_driver::<()>(Err(error), window, cx);
                    }
                }
            }
        };
        self.run_in_session(work, done, window, cx);
    }

    /// Opens a query that would save the pending changes.
    pub(crate) fn result_to_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_grid(window, cx, |grid, window, cx| grid.finish(window, cx));
        let (Some(session), Some(query)) = (&self.session, self.active_query()) else {
            return;
        };
        let changes = changes(&query.grid.read(cx).sheet, &query.sources);
        if changes.updates.is_empty() {
            return;
        }
        let driver = session.driver.clone();
        let work = async move { driver.changes_sql(&changes).await };
        let done = |this: &mut Self, result, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(Some(sql)) = this.check_driver(result, window, cx) {
                this.open_query("SQL: Results".into(), sql, window, cx);
            }
        };
        self.run_in_session(work, done, window, cx);
    }

    /// Copies all rows of the selected result.
    fn copy_result(&mut self, format: Format, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.active_query();
        let Some(result) = query.and_then(|query| query.results.get(query.selected)) else {
            return;
        };
        let fields = &result.data.fields;
        let cells = Cells {
            names: fields.iter().map(|field| field.name.clone()).collect(),
            numeric: false,
            rows: result.data.rows.clone(),
        };
        let text = copy::copy(&cells, format);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.toast(Tone::Success, "Copied to the clipboard", window, cx);
    }

    /// The selected cells as an `INSERT`. The table is not known.
    pub(crate) fn cells_as_sql(&self, table: TableRef, cx: &mut Context<Self>) {
        let (Some(session), Some(grid)) = (&self.session, self.active_grid()) else {
            return;
        };
        let cells = grid.read(cx).cells();
        let rows = cells.rows.into_iter();
        let rows = rows.map(|row| cells.names.iter().cloned().zip(row).collect());
        let insert = Insert {
            table,
            rows: rows.collect(),
        };
        let dialect = session.driver.dialect();
        let sql = dialect.and_then(|dialect| selisik_db::sql::insert(dialect, &insert));
        if let Some(sql) = sql {
            cx.write_to_clipboard(ClipboardItem::new_string(sql));
        }
    }

    pub(crate) fn render_results(
        &self,
        query: &QueryTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme(cx);
        let result = query.results.get(query.selected);
        let running = query.running.as_ref();
        let muted = Hsla::from(theme.palette.gray.solid(10));
        let bar = (running.is_none() && !query.results.is_empty())
            .then(|| self.render_results_bar(query, cx));
        let search = query.search.as_ref().map(|input| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(r(0.4))
                .px(r(0.5))
                .pb(r(0.4))
                .child(text_field("result-search", input, None, window, cx))
                .child(
                    icon_button("result-search-close", icons::CLOSE, "Close Search", 16., cx)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_result_search(window, cx);
                        }))
                        .seen(),
                )
        });
        let in_grid = query.error.is_none() || query.pending(cx) > 0 || query.editing;
        let content = if let Some(running) = running {
            let vim = query.editor.read(cx).vim.is_some();
            let keys = if vim { "Ctrl-Esc" } else { "Esc" };
            let hint = format!("Cancel Query Execution ({keys})");
            let cancel = button("query-cancel", "Cancel", ButtonKind::Flat, cx)
                .tooltip(tooltip(hint))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.cancel_query(cx);
                }))
                .seen();
            div()
                .flex()
                .flex_col()
                .size_full()
                .items_center()
                .justify_center()
                .gap(r(0.8))
                .text_color(muted)
                .child(running.what.clone())
                .when(query.shell.is_none(), |this| this.child(cancel))
                .into_any_element()
        } else if let Some(result) =
            result.filter(|result| in_grid && !result.data.fields.is_empty())
        {
            let _ = result;
            query.grid.clone().into_any_element()
        } else if let Some(error) = &query.error {
            message("query-error", Tone::Danger, icons::ERROR_OUTLINE, error, cx)
        } else if let Some(result) = result {
            let what = if query.shell.is_some() {
                "Command"
            } else {
                "Query"
            };
            let count = query.results.len();
            let affected = rows_text(result.affected_rows.unwrap_or(0));
            let mut text = format!(
                "{what} {}/{count}: No Results. {affected} affected.",
                query.selected + 1
            );
            if count > 1 {
                text += " Other results are in the tabs above.";
            }
            message("query-info", Tone::Info, icons::INFO, &text, cx)
        } else if let Some(info) = &query.info {
            message("query-info", Tone::Info, icons::INFO, info, cx)
        } else {
            self.render_query_hints(query, cx)
        };
        div()
            .id("results")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .bg(Hsla::from(theme.background))
            .children(bar)
            .children(search)
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .child(content),
            )
            .into_any_element()
    }

    fn render_results_bar(&self, query: &QueryTab, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme(cx);
        let (count, selected) = (query.results.len(), query.selected);
        let pending = query.pending(cx);
        let label = |index: usize, result: &QueryResult| {
            format!("Result {}: {}", index + 1, rows_text(result.row_count))
        };
        let line = Hsla::from(theme.palette.primary.solid(9));
        let tabs = query.results.iter().enumerate().map(|(index, result)| {
            let active = index == selected;
            let name = match count {
                1 => "Result".to_string(),
                _ => format!("Result {}", index + 1),
            };
            let hover = Hsla::from(theme.palette.gray.alpha(4));
            div()
                .id(("result-tab", index))
                .role(Role::Tab)
                .aria_label(label(index, result))
                .aria_selected(active)
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .gap(z(6.))
                .h_full()
                .px(z(12.))
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .child(name)
                .child(
                    div()
                        .text_size(r(0.85))
                        .text_color(Hsla::from(theme.palette.gray.solid(10)))
                        .child(grouped(result.row_count)),
                )
                .when(active, |this| {
                    let mark = div().absolute().left_0().right_0().bottom_0().h(z(3.));
                    this.child(mark.bg(line))
                })
                .when(count > 1, |this| {
                    this.tooltip(tooltip(rows_text(result.row_count)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.choose_result(index, window, cx);
                        }))
                })
                .seen()
        });
        let tabs: Vec<_> = tabs.collect();
        let title = div()
            .id("result-tabs")
            .flex()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .overflow_x_scroll()
            .when(pending > 0, |this| this.opacity(0.5))
            .children(tabs);
        let edits = (pending > 0).then(|| {
            let reset = tool(button("result-reset", "Discard", ButtonKind::Flat, cx))
                .on_click(cx.listener(|this, _, window, cx| this.discard_result(window, cx)))
                .seen();
            let label = if query.applying { "Applying" } else { "Apply" };
            let apply = tool(button("result-apply", label, ButtonKind::Primary, cx))
                .rounded_r_none()
                .gap(r(0.3))
                .child(primary_badge(pending.to_string(), cx))
                .on_click(cx.listener(|this, _, window, cx| this.apply_result(window, cx)))
                .seen();
            let more = tool(button("result-apply-menu", "", ButtonKind::Primary, cx))
                .rounded_l_none()
                .px(z(2.))
                .border_l_1()
                .child(icon(icons::ARROW_DROP_DOWN).text_size(z(16.)));
            let items = |_: &Self, _: &mut Window, cx: &mut Context<Self>| {
                vec![
                    Item::new("Apply", |this, window, cx| this.apply_result(window, cx))
                        .shortcut(keys("general.save", cx)),
                    Item::new("Copy to SQL", |this, window, cx| {
                        this.result_to_sql(window, cx);
                    })
                    .shortcut(keys("general.openInSqlEditor", cx)),
                ]
            };
            div().flex().items_center().gap(r(0.25)).child(reset).child(
                div().flex().child(apply).child(self.with_menu(
                    "result-apply-menu",
                    more,
                    items,
                    cx,
                )),
            )
        });
        let sql = self
            .session
            .as_ref()
            .is_some_and(|session| session.connection.kind != ConnectionKind::Redis);
        let edit = sql.then(|| {
            let problem = self.edit_problem(query);
            let hint = problem.unwrap_or("Edit table data directly from query results");
            let (label, kind) = match query.editing {
                true => ("Stop Editing", ButtonKind::Primary),
                false => ("Edit Data", ButtonKind::Plain),
            };
            let edit = match query.editing {
                true => tool(button("result-edit", label, kind, cx)),
                false => toolbar_text_button("result-edit", outlined_icon(icons::EDIT), label, cx),
            };
            edit.when(problem.is_some(), |this| this.opacity(0.4))
                .tooltip(tooltip(hint))
                .on_click(cx.listener(|this, _, window, cx| this.toggle_editing(window, cx)))
                .seen()
        });
        let has_rows = query
            .results
            .get(selected)
            .is_some_and(|result| !result.data.fields.is_empty());
        let download =
            toolbar_text_button("result-download", icon(icons::SAVE_ALT), "Download", cx)
                .child(icon(icons::ARROW_DROP_DOWN).text_size(z(16.)));
        let items = move |_: &Self, _: &mut Window, _: &mut Context<Self>| {
            let file = |label: &'static str, format: Format| {
                Item::new(
                    label,
                    move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        this.download_result(format, window, cx);
                    },
                )
                .disabled(!has_rows)
            };
            let all = Item::new("Download Full Resultset", |this: &mut Self, window, cx| {
                let query = this.active_query();
                let result = query.and_then(|query| query.results.get(query.selected));
                if let Some(sql) = result.map(|result| result.text.clone()) {
                    this.export_query(sql, window, cx);
                }
            });
            let copy = |label: &'static str, format: Format| {
                Item::new(
                    label,
                    move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        this.copy_result(format, window, cx);
                    },
                )
                .disabled(!has_rows)
            };
            vec![
                file("Download as CSV", Format::Csv),
                file("Download as Excel", Format::Excel),
                file("Download as JSON", Format::Json),
                file("Download as Markdown", Format::Markdown),
                all.disabled(!has_rows || !sql),
                Item::separator(),
                copy("Copy to Clipboard (TSV / Excel)", Format::Tsv),
                copy("Copy to Clipboard (JSON)", Format::Json),
                copy("Copy to Clipboard (Markdown)", Format::Markdown),
            ]
        };
        div()
            .id("results-toolbar")
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(r(0.5))
            .h(z(38.))
            .pr(z(8.))
            .text_size(r(0.9))
            .border_b_1()
            .border_color(Hsla::from(theme.palette.gray.alpha(5)))
            .bg(Hsla::from(theme.sidebar_bg))
            .child(title)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(r(0.25))
                    .children(edits)
                    .children(edit)
                    .child(self.with_menu("result-download", download, items, cx)),
            )
            .into_any_element()
    }

    fn render_query_hints(&self, query: &QueryTab, cx: &mut Context<Self>) -> AnyElement {
        let mut hints = vec![(
            "Autocomplete",
            fixed_keys(&["Ctrl", "Space"], &["Ctrl", "Space"]),
        )];
        if query.shell.is_none() {
            let sql = self
                .session
                .as_ref()
                .is_some_and(|session| session.driver.dialect().is_some());
            if sql {
                let keys = fixed_keys(&["⌘", "⇧", "F"], &["Ctrl", "Shift", "F"]);
                hints.push(("Format Query", keys));
            }
            for action in ["primaryQueryAction", "secondaryQueryAction"] {
                let config = &State::get(cx).config;
                let name = match config.text(&format!("ui.queryEditor.{action}")) {
                    "submitCurrentQuery" => "Run Current",
                    _ => "Run All",
                };
                hints.push((name, all_keys(&format!("queryEditor.{action}"), cx)));
            }
        }
        self.render_key_hints(hints, cx)
    }

    pub(crate) fn render_query_status(
        &self,
        query: &QueryTab,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let _ = &cx;
        let item = |id: &'static str, glyph: char, text: String, hint: String| {
            div()
                .id(id)
                .aria_label(text.clone())
                .flex()
                .flex_none()
                .items_center()
                .gap(r(0.5))
                .h_full()
                .px(z(7.7))
                .child(icon(glyph).text_size(z(16.)))
                .child(text)
                .tooltip(tooltip(hint))
                .seen()
        };
        if let Some(running) = &query.running {
            let time = running.started.elapsed();
            let long = time.as_secs() >= 1;
            let text = duration(time);
            let shown = long.then(|| {
                item(
                    "status-elapsed",
                    icons::ACCESS_TIME,
                    text,
                    "Elapsed time".into(),
                )
            });
            return shown.into_iter().collect();
        }
        let mut items = Vec::new();
        if let Some(result) = query.results.get(query.selected) {
            let (shown, all) = (result.data.rows.len() as u64, result.row_count);
            if !result.data.fields.is_empty() {
                let found = query.order.len() as u64;
                let text = if shown < all {
                    format!("{} / {} rows", grouped(shown), grouped(all))
                } else if found < shown {
                    format!("{} / {} rows", grouped(found), grouped(shown))
                } else {
                    format!("{} {}", grouped(all), if all == 1 { "row" } else { "rows" })
                };
                let hint = match shown < all {
                    true => format!("Only the first {} rows are shown", grouped(shown)),
                    false => format!("{} Records", grouped(all)),
                };
                items.push(item("status-rows", icons::LIST_ALT, text, hint));
            }
            let count = result.affected_rows.unwrap_or(0);
            let text = format!("{} affected", grouped(count));
            let hint = format!("{} Rows Affected", grouped(count));
            if count > 0 || result.data.fields.is_empty() {
                items.push(item("status-affected", icons::CLEAR_ALL, text, hint));
            }
        }
        if let Some(took) = query.took {
            let text = short_duration(took);
            let hint = format!("Execution time: {}", duration(took));
            items.push(item("status-took", icons::UPDATE, text, hint));
        }
        let failed = query.error.as_ref().filter(|_| !query.results.is_empty());
        items.extend(failed.map(|error| {
            let line = error.replace('\n', " ");
            item("status-error", icons::ERROR_OUTLINE, line, error.clone())
        }));
        items
    }
}

/// Such as `12ms`, `6.25s` or `2m 5s`.
fn short_duration(time: std::time::Duration) -> String {
    match (time.as_millis(), time.as_secs()) {
        (millis @ 0..5000, _) => format!("{millis}ms"),
        (_, 0..60) => format!("{:.2}s", time.as_secs_f64()),
        (_, seconds) => format!("{}m {}s", seconds / 60, seconds % 60),
    }
}

/// Such as `12 ms`, `3.25 seconds` or `2 minutes 5 seconds`.
fn duration(time: std::time::Duration) -> String {
    match (time.as_millis(), time.as_secs()) {
        (millis @ 0..1000, _) => format!("{millis} ms"),
        (_, 1..60) => format!("{:.2} seconds", time.as_secs_f64()),
        (_, seconds) => format!(
            "{} {}",
            plural(seconds as usize / 60, "minute"),
            plural(seconds as usize % 60, "second")
        ),
    }
}

fn message(id: &'static str, tone: Tone, glyph: char, text: &str, cx: &App) -> AnyElement {
    let text = SharedString::from(text.to_string());
    let copied = text.to_string();
    div()
        .id(id)
        .aria_label(text.clone())
        .size_full()
        .overflow_y_scroll()
        .p(r(0.8))
        .child(
            div()
                .flex()
                .items_start()
                .gap(r(0.4))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .child(alert(tone, Some(glyph), text, cx)),
                )
                .child(
                    icon_button("message-copy", icons::CONTENT_COPY, "Copy", 16., cx)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                        })
                        .seen(),
                ),
        )
        .seen()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use selisik_db::Field;
    use selisik_db::edit::Source;

    fn column(table: &str, name: &str, primary_key: bool) -> ResultColumn {
        ResultColumn {
            source: Some(Source {
                table: TableRef::new(None, table),
                column: Column {
                    name: name.into(),
                    ..Column::default()
                },
                primary_key,
            }),
            problem: None,
        }
    }

    #[test]
    fn arranges_rows() {
        let rows = vec![
            vec![Value::Int(10), "b".into()],
            vec![Value::Int(9), "Anna".into()],
            vec![Value::Null, "c".into()],
        ];
        let sort = |column, direction| arrange(&rows, "", Some((column, direction)));
        assert_eq!(arrange(&rows, "", None), [0, 1, 2]);
        assert_eq!(sort(0, Direction::Asc), [2, 1, 0]);
        assert_eq!(sort(0, Direction::Desc), [0, 1, 2]);
        assert_eq!(arrange(&rows, " AN", None), [1]);
        let mixed = compare(&Value::Decimal("10.5".into()), &Value::Int(9));
        assert_eq!(mixed, Ordering::Greater);
        let large = compare(&Value::Int(i64::MAX), &Value::Int(i64::MAX - 1));
        assert_eq!(large, Ordering::Greater);
    }

    #[test]
    fn makes_changes() {
        // `SELECT o.id, o.total, c.id, c.name, 1 FROM orders o JOIN people c …`
        let sources = vec![
            column("orders", "id", true),
            column("orders", "total", false),
            column("people", "id", true),
            column("people", "name", false),
            ResultColumn {
                source: None,
                problem: Some(edit::Problem::NoColumn),
            },
        ];
        let field = |name: &str| Field {
            name: name.into(),
            data_type: None,
            binary: false,
        };
        let result = QueryResult {
            data: Rows {
                fields: ["id", "total", "id", "name", "1"].map(field).to_vec(),
                rows: vec![vec![7.into(), 5.into(), 3.into(), "Ada".into(), 1.into()]],
            },
            row_count: 1,
            affected_rows: None,
            command: "SELECT".into(),
            text: String::new(),
        };
        let columns = result_columns(&result, &sources);
        let locked: Vec<_> = columns.iter().map(|column| column.generated).collect();
        assert_eq!(locked, [true, false, true, false, true]);
        let mut sheet = Sheet::new(columns, vec![], result.data.rows);
        sheet.set(vec![(0, 3, "Eva".into())]);
        let made = changes(&sheet, &sources);
        assert_eq!(
            made.updates,
            [Update {
                table: TableRef::new(None, "people"),
                keys: vec![("id".into(), 3.into())],
                column: "name".into(),
                value: "Eva".into(),
            }]
        );
        assert!(made.deletes.is_empty() && made.inserts.is_empty());
    }

    #[test]
    fn refuses_ambiguous_rows() {
        // A table joined to itself: which `id` belongs to `name`?
        let sources = [
            column("people", "id", true),
            column("people", "id", true),
            column("people", "name", false),
        ];
        assert!(!writable(&sources, 2));
        assert!(writable(&sources[1..], 1));
        assert!(!writable(&sources[2..], 0));
    }

    #[test]
    fn describes_durations() {
        let text = |millis| duration(std::time::Duration::from_millis(millis));
        assert_eq!(text(12), "12 ms");
        assert_eq!(text(3250), "3.25 seconds");
        assert_eq!(text(125_000), "2 minutes 5 seconds");
    }
}
