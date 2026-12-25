//! The tab with a query editor: running queries, transactions, and saving.

use crate::editor::{EditorEvent, SqlEditor};
use crate::grid::{Grid, GridEvent, Widths};
use crate::overlay::{Dialog, Item, Run};
use crate::shell::Shell;
use crate::table::{keys, plural};
use crate::vim::Mappings;
use crate::{State, Workspace};
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::ConnectionKind;
use selisik_core::query::SavedQuery;
use selisik_core::settings::Keymap;
use selisik_core::tab::{Tab, TabKind};
use selisik_db::edit::ResultColumn;
use selisik_db::statement::{self, ParamTypes, Params, Statement};
use selisik_db::{CancellationToken, Driver, Error, QueryOptions, QueryResult, TabId};
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};
use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

const SAVE_AFTER: Duration = Duration::from_millis(1000);
const PENDING: &str = "Discard or apply your changes to run queries";

/// Work that can be canceled. It is when this is dropped.
pub(crate) struct Running {
    pub token: CancellationToken,
    pub started: Instant,
    pub what: String,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

/// An open transaction of a tab.
pub(crate) struct Transaction {
    used: Instant,
    warned: bool,
}

pub(crate) struct QueryTab {
    /// Names the tab for the driver. The id of a tab can change.
    pub key: TabId,
    pub editor: Entity<SqlEditor>,
    /// Only in a shell.
    pub shell: Option<Shell>,
    /// What is in the editor.
    pub text: String,
    /// Whether the text is not written to the disk yet.
    dirty: bool,
    pub saved: Option<SavedQuery>,
    statements: Vec<Range<usize>>,

    pub grid: Entity<Grid>,
    pub results: Vec<QueryResult>,
    pub selected: usize,
    /// Which rows of the result the grid shows, by the ids of its rows.
    pub order: Vec<usize>,
    pub search: Option<Entity<InputState>>,
    pub editing: bool,
    pub sources: Vec<ResultColumn>,
    pub applying: bool,

    pub running: Option<Running>,
    pub took: Option<Duration>,
    pub error: Option<String>,
    pub info: Option<String>,
    pub manual: bool,
    pub transaction: Option<Transaction>,
    ticking: bool,
    params: HashMap<String, String>,
    /// How much of the height the editor has.
    pub split: f32,
    pub area: Rc<Cell<Bounds<Pixels>>>,
    wrap: bool,
    _events: Vec<Subscription>,
}

/// Something to run, and where it starts in the editor.
#[derive(Clone)]
struct Script {
    text: String,
    start: usize,
    what: &'static str,
    /// Whether the result goes to a file.
    to_file: bool,
}

/// Asks for the values of placeholders.
pub(crate) struct ParamsForm {
    key: TabId,
    script: Script,
    pub inputs: Vec<(String, Entity<InputState>)>,
    pub error: Option<String>,
}

pub(crate) struct SaveQuery {
    key: TabId,
    pub title: Entity<InputState>,
    pub folder: Option<i64>,
    /// Whether to close the tab after saving.
    close: bool,
    pub error: Option<String>,
}

/// How many transactions a script opens more than it ends.
fn opened(statements: &[Statement]) -> isize {
    let change = |statement: &Statement| match statement.command.as_str() {
        "BEGIN_TRANSACTION" => 1,
        "COMMIT" | "END" => -1,
        // Not back to a savepoint.
        "ROLLBACK" => {
            let mut words = statement.text.split_whitespace();
            let part = words.any(|word| word.eq_ignore_ascii_case("to"));
            if part { 0 } else { -1 }
        }
        _ => 0,
    };
    statements.iter().map(change).sum()
}

/// The query that would run for a cursor or a selection.
fn current(statements: &[Range<usize>], selected: &Range<usize>) -> Option<usize> {
    let found = match selected.is_empty() {
        true => statements
            .iter()
            .position(|range| selected.start <= range.end + 1),
        false => statements
            .iter()
            .position(|range| range.start < selected.end && selected.start < range.end),
    };
    // After the last one.
    found.or(statements.len().checked_sub(1))
}

/// The byte at a character counted from 1.
fn byte_at(text: &str, position: u32) -> usize {
    let index = (position as usize).saturating_sub(1);
    text.char_indices()
        .nth(index)
        .map_or(text.len(), |(at, _)| at)
}

/// The word at a place, for marking an error.
fn word_at(text: &str, at: usize) -> Range<usize> {
    let length = text[at..]
        .find(|char: char| !(char.is_alphanumeric() || char == '_'))
        .unwrap_or(text.len() - at);
    let first = text[at..].chars().next().map_or(0, char::len_utf8);
    at..at + length.max(first)
}

impl QueryTab {
    /// The id of the driver's own connection for the tab, if it has one.
    pub fn own_connection(&self) -> Option<TabId> {
        self.transaction.is_some().then_some(self.key)
    }

    pub fn pending(&self, cx: &App) -> usize {
        self.grid.read(cx).sheet.pending()
    }

    fn unsaved(&self) -> bool {
        match (&self.shell, &self.saved) {
            (Some(_), _) => false,
            (_, None) => !self.text.trim().is_empty(),
            (_, Some(saved)) => saved.text.trim() != self.text.trim(),
        }
    }
}

impl Workspace {
    pub(crate) fn active_query(&self) -> Option<&QueryTab> {
        let session = self.session.as_ref()?;
        session.query_tabs.get(&session.tabs.current()?.id)
    }

    pub(crate) fn active_query_mut(&mut self) -> Option<&mut QueryTab> {
        let session = self.session.as_mut()?;
        session.query_tabs.get_mut(&session.tabs.current()?.id)
    }

    pub(crate) fn active_key(&self) -> Option<TabId> {
        self.active_query().map(|query| query.key)
    }

    pub(crate) fn query_mut(&mut self, key: TabId) -> Option<&mut QueryTab> {
        let tabs = &mut self.session.as_mut()?.query_tabs;
        tabs.values_mut().find(|query| query.key == key)
    }

    pub(crate) fn query(&self, key: TabId) -> Option<&QueryTab> {
        let tabs = &self.session.as_ref()?.query_tabs;
        tabs.values().find(|query| query.key == key)
    }

    /// The tab as it is listed.
    fn tab_of(&mut self, key: TabId) -> Option<&mut Tab> {
        let session = self.session.as_mut()?;
        let found = session.query_tabs.iter().find(|(_, tab)| tab.key == key);
        let id = *found?.0;
        session.tabs.list.iter_mut().find(|tab| tab.id == id)
    }

    /// Makes the editor of the active tab when it is shown for the first time.
    pub(crate) fn prepare_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let active = session.tabs.active;
        let Some(tab) = session.tabs.list.get_mut(active) else {
            return;
        };
        if !matches!(tab.kind, TabKind::Query | TabKind::Shell)
            || session.query_tabs.contains_key(&tab.id)
        {
            return;
        }
        let id = tab.id;
        let is_shell = tab.kind == TabKind::Shell;
        let saved = tab
            .saved_query_id
            .map(|query| State::get(cx).database.saved_query(query));
        let text = tab.unsaved_text.clone();
        let changed = tab.unsaved_changes;
        let (dialect, completer) = (session.driver.dialect(), session.completer.clone());
        let saved = saved
            .and_then(|saved| self.check(saved, window, cx))
            .flatten();
        // The text that was not saved, if there is any.
        let text = match &saved {
            Some(saved) if !changed => saved.text.clone(),
            Some(saved) => text.unwrap_or_else(|| saved.text.clone()),
            None => text.unwrap_or_default(),
        };
        let text = if is_shell { String::new() } else { text };

        let vimrc = State::get(cx).data_dir.join("vimrc");
        let vimrc = std::fs::read_to_string(vimrc).unwrap_or_default();
        let (mappings, problems) = Mappings::parse(&vimrc);
        let vim = State::get(cx).settings().keymap == Keymap::Vim;
        if vim && !self.told_vimrc {
            self.told_vimrc = true;
            for (line, reason) in problems {
                let text = format!("The vimrc file, line {line}: {reason}");
                self.toast(Tone::Warning, text, window, cx);
            }
        }
        let editor = cx.new(|cx| {
            let mut editor = SqlEditor::new(&text, dialect, completer, is_shell, window, cx);
            editor.set_mappings(mappings);
            editor
        });
        let config = &State::get(cx).config;
        let number = |name: &str| config.number(&format!("ui.tableTable.{name}")) as f32;
        let widths = Widths {
            min: number("minColumnWidth"),
            max: number("maxColumnWidth"),
            max_initial: number("maxInitialWidth"),
        };
        let grid = cx.new(|cx| Grid::new(widths, cx));
        self.next_query += 1;
        let key = self.next_query;
        let events = vec![
            cx.subscribe_in(&editor, window, move |this, _, event, window, cx| {
                this.editor_event(key, event, window, cx);
            }),
            cx.subscribe_in(
                &grid,
                window,
                move |this, _, event: &GridEvent, window, cx| {
                    this.result_event(key, event, window, cx);
                },
            ),
        ];
        let query = QueryTab {
            key,
            editor,
            shell: is_shell.then(Shell::default),
            text,
            dirty: false,
            saved,
            statements: vec![],
            grid,
            results: vec![],
            selected: 0,
            order: vec![],
            search: None,
            editing: false,
            sources: vec![],
            applying: false,
            running: None,
            took: None,
            error: None,
            info: None,
            manual: false,
            transaction: None,
            ticking: false,
            params: HashMap::new(),
            split: 0.5,
            area: Rc::default(),
            wrap: false,
            _events: events,
        };
        if let Some(session) = &mut self.session {
            session.query_tabs.insert(id, query);
        }
        self.text_changed(key, cx);
        if self.dialog.is_none() && self.quick_search.is_none() {
            self.focus_tab(window, cx);
        }
    }

    /// Puts the cursor into what the active tab is mainly for.
    pub(crate) fn focus_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(query) = self.active_query() {
            let editor = query.editor.clone();
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        } else if let Some(table) = self.active_table() {
            table.grid.focus_handle(cx).focus(window, cx);
        } else if let Some(focus) = self
            .active_structure()
            .and_then(|structure| structure.focus(cx))
            .or_else(|| Some(self.active_builder()?.focus(cx)))
        {
            focus.focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
    }

    fn text_changed(&mut self, key: TabId, cx: &mut Context<Self>) {
        let dialect = self.session.as_ref().and_then(|s| s.driver.dialect());
        let Some(query) = self.query_mut(key) else {
            return;
        };
        query.text = query.editor.read(cx).text(cx);
        query.statements = match dialect {
            Some(dialect) => statement::split(dialect, &query.text)
                .into_iter()
                .map(|statement| statement.range)
                .collect(),
            None => lines(&query.text),
        };
        self.cursor_moved(key, cx);
        let Some(query) = self.query_mut(key) else {
            return;
        };
        let (unsaved, text, own) = (query.unsaved(), query.text.clone(), query.saved.is_some());
        if query.shell.is_some() {
            return;
        }
        let Some(tab) = self.tab_of(key) else {
            return;
        };
        // An opened query is read again. Everything else is only in the tab.
        let text = (unsaved || !own).then_some(text);
        if (tab.unsaved_changes, &tab.unsaved_text) != (unsaved, &text) {
            tab.unsaved_changes = unsaved;
            tab.unsaved_text = text;
            if let Some(query) = self.query_mut(key) {
                query.dirty = true;
            }
        }
        cx.notify();
    }

    /// Marks the query that would run on its own, if there are several.
    fn cursor_moved(&mut self, key: TabId, cx: &mut Context<Self>) {
        let Some(query) = self.query(key).filter(|query| query.shell.is_none()) else {
            return;
        };
        let selected = query.editor.read(cx).state.read(cx).selected_range();
        let range = (query.statements.len() > 1)
            .then(|| current(&query.statements, &selected))
            .flatten()
            .map(|index| query.statements[index].clone());
        let editor = query.editor.clone();
        editor.update(cx, |editor, cx| editor.show_current(range, cx));
    }

    /// Writes texts that changed, so that they are there after a restart.
    pub(crate) fn write_texts(&mut self, cx: &App) {
        let Some(session) = &mut self.session else {
            return;
        };
        for (id, query) in &mut session.query_tabs {
            if !std::mem::take(&mut query.dirty) {
                continue;
            }
            let tab = session.tabs.list.iter().find(|tab| tab.id == *id);
            if let (Some(connection), Some(tab)) = (session.connection.id, tab)
                && let Err(error) = State::get(cx).database.save_tab(connection, tab)
            {
                tracing::error!("The text of a tab could not be saved: {error}");
            }
        }
    }

    fn editor_event(
        &mut self,
        key: TabId,
        event: &EditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            EditorEvent::Changed => {
                self.text_changed(key, cx);
                if let Some(query) = self.query(key) {
                    let editor = query.editor.clone();
                    editor.update(cx, |editor, cx| editor.show_error(None, cx));
                }
                self.save_later = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SAVE_AFTER).await;
                    this.update(cx, |this, cx| this.write_texts(cx)).ok();
                }));
            }
            EditorEvent::Moved => self.cursor_moved(key, cx),
            EditorEvent::Submit => self.run_command(window, cx),
            EditorEvent::Earlier(back) => self.show_command(*back, window, cx),
            EditorEvent::QuickSearch => self.open_quick_search(window, cx),
            EditorEvent::Command(command) => self.vim_command(key, command, window, cx),
            EditorEvent::Menu(at) => {
                let items = self.editor_menu(cx);
                self.open_context_menu(*at, items, cx);
            }
        }
    }

    fn vim_command(
        &mut self,
        key: TabId,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (name, rest) = command.split_once(' ').unwrap_or((command, ""));
        match name {
            "w" => self.save_query(key, false, window, cx),
            "x" | "wq" => self.save_query(key, true, window, cx),
            "q" => self.close_active_tab(false, window, cx),
            "q!" => self.close_active_tab(true, window, cx),
            "qa" => {
                let tabs = self.tabs().map(|tabs| tabs.list.iter().map(|tab| tab.id));
                let ids = tabs.map(Iterator::collect).unwrap_or_default();
                self.close_tabs(ids, false, window, cx);
            }
            "tabnew" if rest.trim().is_empty() => self.new_tab(window, cx),
            "tabnew" => {
                let tab = Tab::new(TabKind::Query, rest.trim());
                self.open_tab(tab, false, window, cx);
            }
            _ => {
                let text = format!("Not an editor command: {name}");
                self.toast(Tone::Warning, text, window, cx);
            }
        }
    }

    /// The actions of the main button and of the other one, as configured.
    pub(crate) fn run_action(&mut self, main: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .active_query()
            .is_some_and(|query| query.shell.is_some())
        {
            return self.run_command(window, cx);
        }
        self.run_text(main, false, window, cx);
    }

    /// Runs the current query or everything, for the results or for a file.
    fn run_text(&mut self, main: bool, to_file: bool, window: &mut Window, cx: &mut Context<Self>) {
        match runs_current(main, cx) {
            true => self.run_current(to_file, window, cx),
            false => self.run_all(to_file, window, cx),
        }
    }

    /// Runs what is selected, or everything.
    fn run_all(&mut self, to_file: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = self.active_query() else {
            return;
        };
        let range = query.editor.read(cx).state.read(cx).selected_range();
        let script = match query.text.get(range.clone()) {
            Some(text) if !text.trim().is_empty() => Script {
                text: text.into(),
                start: range.start,
                what: "selection",
                to_file,
            },
            _ => Script {
                text: query.text.clone(),
                start: 0,
                what: "everything",
                to_file,
            },
        };
        self.run_script(script, window, cx);
    }

    fn run_current(&mut self, to_file: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = self.active_query() else {
            return;
        };
        let selected = query.editor.read(cx).state.read(cx).selected_range();
        let range = current(&query.statements, &selected);
        let range = range.map_or(0..0, |index| query.statements[index].clone());
        let script = Script {
            text: query.text[range.clone()].into(),
            start: range.start,
            what: "current",
            to_file,
        };
        self.run_script(script, window, cx);
    }

    fn run_script(&mut self, script: Script, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(query), Some(session)) = (self.active_query(), &self.session) else {
            return;
        };
        let key = query.key;
        if query.running.is_some() || query.applying {
            return;
        }
        if query.pending(cx) > 0 {
            return self.toast(Tone::Warning, PENDING, window, cx);
        }
        if script.text.trim().is_empty() {
            if let Some(query) = self.query_mut(key) {
                query.error = Some("No query to run".into());
                query.results.clear();
            }
            return cx.notify();
        }
        let Some(dialect) = session.driver.dialect() else {
            return self.start_run(key, script, None, window, cx);
        };
        let types = param_types(session.connection.kind, cx);
        let names = statement::find_params(dialect, &script.text, &types);
        if names.is_empty() {
            return self.start_run(key, script, None, window, cx);
        }
        let positional = names.iter().filter(|name| *name == "?").count();
        if positional > 0 && positional < names.len() {
            let text = "You can't use positional and non-positional parameters at the same time";
            if let Some(query) = self.query_mut(key) {
                query.error = Some(text.into());
                query.results.clear();
            }
            return cx.notify();
        }
        let names = names.into_iter().enumerate().map(|(index, name)| {
            // `?1` would be the first question mark of the script.
            match name.as_str() {
                "?" => format!("? {}", index + 1),
                _ => name,
            }
        });
        let known = query.params.clone();
        let inputs = names.map(|name| {
            let value = known.get(&name).cloned().unwrap_or_default();
            let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
            (name, input)
        });
        let form = ParamsForm {
            key,
            script,
            inputs: inputs.collect(),
            error: None,
        };
        self.open_dialog(Dialog::Params(form), window, cx);
    }

    /// Runs the script with the values from the dialog.
    pub(crate) fn submit_params(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Params(form)) = &mut self.dialog else {
            return;
        };
        let values = form.inputs.iter().map(|(name, input)| {
            let value = input.read(cx).value().trim().to_string();
            (name.clone(), value)
        });
        let values: Vec<_> = values.collect();
        if values.iter().any(|(_, value)| value.is_empty()) {
            form.error = Some("Blank values are invalid".into());
            return cx.notify();
        }
        let (key, script) = (form.key, form.script.clone());
        self.close_dialog(window, cx);
        let dialect = self.session.as_ref().and_then(|s| s.driver.dialect());
        let (Some(dialect), Some(query)) = (dialect, self.query_mut(key)) else {
            return;
        };
        query.params.extend(values.iter().cloned());
        let pairs = values.iter().map(|(name, value)| (&**name, &**value));
        let positional = values.iter().all(|(name, _)| name.starts_with("? "));
        let list: Vec<_> = values.iter().map(|(_, value)| &**value).collect();
        let params = match positional {
            true => Params::Positional(&list),
            false => Params::Named(pairs.collect()),
        };
        let filled = statement::replace_params(dialect, &script.text, &params);
        self.start_run(key, script, Some(filled), window, cx);
    }

    /// Runs a script. With values filled in, `filled` is what the database gets.
    fn start_run(
        &mut self,
        key: TabId,
        script: Script,
        filled: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let max_rows = State::get(cx).config.number("ui.queryEditor.maxResults") as usize;
        let Some(session) = &self.session else {
            return;
        };
        let driver = session.driver.clone();
        let sql = filled.clone().unwrap_or_else(|| script.text.clone());
        let (count, opened) = match driver.dialect() {
            Some(dialect) => {
                let statements = statement::split(dialect, &sql);
                (statements.len(), opened(&statements))
            }
            None => (lines(&sql).len(), 0),
        };
        if script.to_file {
            if count != 1 {
                let text = "Only one query at a time can be run to a file";
                return self.toast(Tone::Warning, text, window, cx);
            }
            return self.export_query(sql, window, cx);
        }
        let transactions = driver.features().transactions;
        let Some(query) = self.query_mut(key).filter(|query| query.running.is_none()) else {
            return;
        };
        let what = match count {
            1 => format!("Running {} (1 query)", script.what),
            _ => format!("Running {} ({count} queries)", script.what),
        };
        // A script that leaves a transaction open needs its own connection.
        let own = transactions && query.transaction.is_none() && (query.manual || opened > 0);
        let begin = own && opened <= 0;
        let token = CancellationToken::new();
        query.running = Some(Running {
            token: token.clone(),
            started: Instant::now(),
            what,
        });
        (query.error, query.info, query.took) = (None, None, None);
        query.results.clear();
        if let Some(transaction) = &mut query.transaction {
            *transaction = Transaction::new();
        }
        let editor = query.editor.clone();
        let options = QueryOptions {
            tab: (own || query.transaction.is_some()).then_some(key),
            cancel: token,
            read_only: false,
            max_rows: (max_rows > 0).then_some(max_rows),
        };
        editor.update(cx, |editor, cx| editor.show_error(None, cx));
        self.start_clock(key, window, cx);
        cx.notify();

        let late = driver.clone();
        let work = async move {
            if own {
                if let Err(error) = driver.reserve(key).await {
                    return (false, Err(error));
                }
                if begin && let Err(error) = driver.begin(key).await {
                    driver.release(key).await.ok();
                    return (false, Err(error));
                }
            }
            (own, driver.query(&sql, &options).await)
        };
        let id = session_id(self);
        let done = move |this: &mut Self,
                         (reserved, result): (bool, selisik_db::Result<Vec<QueryResult>>),
                         window: &mut Window,
                         cx: &mut Context<Self>| {
            if this.query(key).is_none() || session_id(this) != id {
                // Closed in the meantime.
                if reserved {
                    this.end_connection(late, key, window, cx);
                }
                return;
            }
            this.finish_run(
                key,
                &script,
                filled.is_some(),
                reserved,
                opened,
                result,
                window,
                cx,
            );
        };
        self.run(work, done, window, cx);
    }

    /// Ends the transaction of a tab that is gone.
    fn end_connection(
        &self,
        driver: Arc<dyn Driver>,
        key: TabId,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let work = async move {
            driver.rollback(key).await.ok();
            driver.release(key).await.ok();
        };
        self.run(work, |_, (), _, _| {}, window, cx);
    }

    #[expect(clippy::too_many_arguments)]
    fn finish_run(
        &mut self,
        key: TabId,
        script: &Script,
        filled: bool,
        reserved: bool,
        opened: isize,
        result: selisik_db::Result<Vec<QueryResult>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(query) = self.query_mut(key) else {
            return;
        };
        let running = query.running.take();
        query.took = running.map(|running| running.started.elapsed());
        if reserved {
            query.manual = true;
            query.transaction = Some(Transaction::new());
        }
        if let Some(transaction) = &mut query.transaction {
            *transaction = Transaction::new();
        }
        self.start_clock(key, window, cx);
        let results = match result {
            Ok(results) => results,
            Err(error) => return self.run_failed(key, script, filled, error, window, cx),
        };
        // The script ended the transaction.
        if opened < 0
            && let Some(query) = self.query_mut(key)
            && query.transaction.take().is_some()
        {
            query.manual = false;
            if let Some(session) = &self.session {
                self.end_connection(session.driver.clone(), key, window, cx);
            }
        }
        self.record(&script.text, &results, window, cx);
        self.after_commands(&results, window, cx);
        self.show_results(key, results, window, cx);
    }

    fn run_failed(
        &mut self,
        key: TabId,
        script: &Script,
        filled: bool,
        error: Error,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialect = self.session.as_ref().and_then(|s| s.driver.dialect());
        let Some(query) = self.query_mut(key) else {
            return;
        };
        if matches!(error, Error::Canceled) {
            query.info = Some("Query Execution Cancelled".into());
            return cx.notify();
        }
        query.error = Some(error.to_string());
        // Which statement failed is only known if there is one, and filled in
        // values move the place.
        if let Error::Database {
            message,
            position: Some(position),
            ..
        } = &error
            && let Some(dialect) = dialect
            && !filled
            && let [only] = statement::split(dialect, &script.text).as_slice()
            // It was not changed since.
            && let Some(text) = query.text.get(script.start + only.range.start..)
            && text.starts_with(&only.text)
        {
            let at = script.start + only.range.start + byte_at(&only.text, *position);
            let word = word_at(&query.text, at.min(query.text.len()));
            let mark = Some((word, message.clone().into()));
            let editor = query.editor.clone();
            editor.update(cx, |editor, cx| editor.show_error(mark, cx));
        }
        if matches!(error, Error::Connect(_)) {
            query.transaction = None;
            self.check_driver::<()>(Err(error), window, cx);
        }
        cx.notify();
    }

    /// Adds a script to the history.
    pub(crate) fn record(
        &mut self,
        text: &str,
        results: &[QueryResult],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = &self.session else {
            return;
        };
        let Some(connection) = session.connection.id else {
            return;
        };
        let rows = results.iter().map(|result| result.row_count).sum();
        let database = session.database.as_deref();
        let saved = State::get(cx)
            .database
            .record_query(connection, database, text, Some(rows));
        self.check(saved, window, cx);
        self.load_queries(window, cx);
    }

    /// Reads again what the commands changed.
    pub(crate) fn after_commands(
        &mut self,
        results: &[QueryResult],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = &mut self.session else {
            return;
        };
        let redis = session.connection.kind == ConnectionKind::Redis;
        let mut reload = false;
        for result in results {
            let command = result.command.to_uppercase();
            if redis {
                let mut words = result.text.split_whitespace();
                let select = words
                    .next()
                    .is_some_and(|w| w.eq_ignore_ascii_case("select"));
                let failed = result.data.fields.iter().any(|field| field.name == "error");
                if select
                    && !failed
                    && let Some(number) = words.next()
                {
                    session.database = Some(number.into());
                    session.tables.clear();
                    session.viewer.stale = true;
                    reload = true;
                }
            }
            let starts = ["CREATE", "DROP", "ALTER", "RENAME"];
            reload |= !redis && starts.iter().any(|word| command.starts_with(word));
        }
        if reload {
            self.update_title(window, cx);
            self.load_entities(window, cx);
        }
    }

    pub(crate) fn cancel_query(&mut self, cx: &mut Context<Self>) -> bool {
        let running = self.active_query().and_then(|query| query.running.as_ref());
        // A shell waits for its command.
        let Some(running) = running else {
            return false;
        };
        running.token.cancel();
        cx.notify();
        true
    }

    /// Escape: closes what is open in the tab, or stops the query.
    pub(crate) fn cancel_in_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_some() || self.dialog.is_some() || self.quick_search.is_some() {
            return self.cancel(window, cx);
        }
        let Some(query) = self.active_query() else {
            return;
        };
        let editor = query.editor.clone();
        if editor.update(cx, |editor, cx| editor.close_popups(window, cx)) {
            return;
        }
        let searching = query.search.as_ref();
        if searching.is_some_and(|input| input.focus_handle(cx).is_focused(window)) {
            return self.close_result_search(window, cx);
        }
        if !self.cancel_query(cx) {
            self.cancel(window, cx);
        }
    }

    /// Draws the tab each second while time matters, and ends transactions
    /// that are left open.
    pub(crate) fn start_clock(&mut self, key: TabId, window: &Window, cx: &mut Context<Self>) {
        let Some(query) = self.query_mut(key).filter(|query| !query.ticking) else {
            return;
        };
        query.ticking = true;
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let timer = cx.background_executor().timer(Duration::from_secs(1));
                timer.await;
                let more = this.update_in(cx, |this, window, cx| this.tick(key, window, cx));
                if !more.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn tick(&mut self, key: TabId, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(kind) = self.session.as_ref().map(|s| s.connection.kind) else {
            return false;
        };
        let config = &State::get(cx).config;
        let time = |name| {
            let number = config.number(&selisik_core::config::Config::db_path(kind, name));
            Duration::from_millis(number.max(0.) as u64)
        };
        let limit = time("manualTransactionTimeout");
        let warning = time("autoRollbackWarningWindow");
        let title = self.tab_of(key).map(|tab| tab.title.clone());
        let Some(query) = self.query_mut(key) else {
            return false;
        };
        cx.notify();
        let busy = query.running.is_some();
        let Some(transaction) = &mut query.transaction else {
            query.ticking = busy;
            return busy;
        };
        let idle = transaction.used.elapsed();
        if busy || limit.is_zero() {
            return true;
        }
        if idle >= limit {
            let text = "Transaction timed out and was automatically rolled back.";
            query.manual = false;
            self.end_transaction(key, false, Some((Tone::Warning, text)), window, cx);
        } else if idle + warning >= limit && !transaction.warned {
            transaction.warned = true;
            let show: Run = Rc::new(move |this, window, cx| this.show_tab(key, window, cx));
            let keep: Run = Rc::new(move |this, _, cx| this.keep_alive(key, cx));
            let text = format!(
                "The Transaction in {} will be automatically rolled back soon!",
                title.unwrap_or_default()
            );
            let buttons = vec![("Show Tab", show), ("Keep Alive", keep)];
            self.toast_with(Tone::Warning, text, buttons, window, cx);
        }
        true
    }

    fn show_tab(&mut self, key: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.tab_of(key).map(|tab| tab.id) else {
            return;
        };
        let place = |tabs: &crate::tabs::Tabs| tabs.list.iter().position(|tab| tab.id == id);
        if let Some(index) = self.tabs().and_then(place) {
            self.go_to_tab(index, window, cx);
        }
    }

    fn keep_alive(&mut self, key: TabId, cx: &mut Context<Self>) {
        let query = self.query_mut(key);
        if let Some(transaction) = query.and_then(|query| query.transaction.as_mut()) {
            *transaction = Transaction::new();
        }
        cx.notify();
    }

    fn begin_transaction(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(query), Some(session)) = (self.active_query(), &self.session) else {
            return;
        };
        if query.running.is_some() || query.transaction.is_some() {
            return;
        }
        let (key, driver) = (query.key, session.driver.clone());
        let late = driver.clone();
        let work = async move {
            driver.reserve(key).await?;
            let begun = driver.begin(key).await;
            if begun.is_err() {
                driver.release(key).await.ok();
            }
            begun
        };
        let id = session_id(self);
        let done = move |this: &mut Self, result, window: &mut Window, cx: &mut Context<Self>| {
            if session_id(this) != id || this.query(key).is_none() {
                return this.end_connection(late, key, window, cx);
            }
            if this.check_driver(result, window, cx).is_some()
                && let Some(query) = this.query_mut(key)
            {
                query.manual = true;
                query.transaction = Some(Transaction::new());
                this.start_clock(key, window, cx);
            }
        };
        self.run(work, done, window, cx);
    }

    /// Commits or rolls back, and gives the connection back.
    fn end_transaction(
        &mut self,
        key: TabId,
        commit: bool,
        then: Option<(Tone, &'static str)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(driver) = self.session.as_ref().map(|s| s.driver.clone()) else {
            return;
        };
        let Some(query) = self.query_mut(key).filter(|query| query.running.is_none()) else {
            return;
        };
        if query.transaction.take().is_none() {
            return;
        }
        // Nothing else can run until this is done.
        query.running = Some(Running {
            token: CancellationToken::new(),
            started: Instant::now(),
            what: if commit { "Committing" } else { "Rolling back" }.into(),
        });
        cx.notify();
        let work = async move {
            let result = match commit {
                true => driver.commit(key).await,
                false => driver.rollback(key).await,
            };
            let released = driver.release(key).await;
            result.and(released)
        };
        let done = move |this: &mut Self, result, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(query) = this.query_mut(key) {
                query.running = None;
            }
            if this.check_driver(result, window, cx).is_some()
                && let Some((tone, text)) = then
            {
                this.toast(tone, text, window, cx);
            }
        };
        self.run_in_session(work, done, window, cx);
    }

    pub(crate) fn commit_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.active_key() {
            let text = (Tone::Success, "Successfully committed transaction");
            self.end_transaction(key, true, Some(text), window, cx);
        }
    }

    pub(crate) fn rollback_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.active_key() {
            let text = (Tone::Success, "Successfully rolled back transaction");
            self.end_transaction(key, false, Some(text), window, cx);
        }
    }

    fn set_manual(&mut self, manual: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = self.active_query_mut() else {
            return;
        };
        if query.running.is_some() {
            return;
        }
        query.manual = manual;
        if !manual && query.transaction.is_some() {
            self.rollback_active(window, cx);
        }
        cx.notify();
    }

    /// How many tabs have a transaction that is not committed.
    pub(crate) fn open_transactions(&self) -> usize {
        let tabs = self.session.iter().flat_map(|s| s.query_tabs.values());
        tabs.filter(|query| query.transaction.is_some()).count()
    }

    /// Ends what tabs that are being closed still do.
    pub(crate) fn drop_queries(&mut self, ids: &[i64], window: &Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let driver = session.driver.clone();
        let mut open = Vec::new();
        for id in ids {
            // Dropping it cancels what is running.
            if let Some(query) = session.query_tabs.remove(id)
                && query.transaction.is_some()
            {
                open.push(query.key);
            }
        }
        for key in open {
            self.end_connection(driver.clone(), key, window, cx);
        }
    }

    /// The connection was replaced: nothing runs any more.
    pub(crate) fn reset_queries(&mut self, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        for query in session.query_tabs.values_mut() {
            let lost = query.transaction.take().is_some();
            if query.running.take().is_some() {
                query.error = Some("The connection was closed while the query ran".into());
                if let Some(shell) = &mut query.shell {
                    shell.stopped();
                }
            } else if lost {
                query.error = Some("The transaction was lost with its connection".into());
            }
            if query.applying {
                query.applying = false;
                query.error = Some("The connection was lost while saving".into());
                let editing = query.editing;
                query.grid.update(cx, |grid, _| grid.editable = editing);
            }
        }
    }

    /// Saves the text of a tab, after asking for a title if it has none.
    pub(crate) fn save_query(
        &mut self,
        key: TabId,
        close: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(query) = self.query(key).filter(|query| query.shell.is_none()) else {
            return;
        };
        if let Some(saved) = &query.saved {
            let (id, title, folder) = (saved.id, saved.title.clone(), saved.folder_id);
            return self.write_query(key, Some(id), &title, folder, close, window, cx);
        }
        let form = SaveQuery {
            key,
            title: cx.new(|cx| InputState::new(window, cx)),
            folder: None,
            close,
            error: None,
        };
        self.open_dialog(Dialog::SaveQuery(form), window, cx);
    }

    pub(crate) fn submit_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::SaveQuery(form)) = &self.dialog else {
            return;
        };
        let title = form.title.read(cx).value().trim().to_string();
        let (key, folder, close) = (form.key, form.folder, form.close);
        let text = self.query(key).map(|query| query.text.trim().is_empty());
        if title.is_empty() || text != Some(false) {
            if let Some(Dialog::SaveQuery(form)) = &mut self.dialog {
                form.error = Some("You need both a title, and some query text.".into());
            }
            return cx.notify();
        }
        self.close_dialog(window, cx);
        self.write_query(key, None, &title, folder, close, window, cx);
    }

    #[expect(clippy::too_many_arguments)]
    fn write_query(
        &mut self,
        key: TabId,
        id: Option<i64>,
        title: &str,
        folder: Option<i64>,
        close: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(text) = self.query(key).map(|query| query.text.clone()) else {
            return;
        };
        let database = &State::get(cx).database;
        let result = database
            .save_query(id, title, &text, folder)
            .and_then(|id| database.saved_query(id));
        let Some(Some(saved)) = self.check(result, window, cx) else {
            return;
        };
        if let Some(tab) = self.tab_of(key) {
            tab.title.clone_from(&saved.title);
            tab.saved_query_id = Some(saved.id);
            tab.history_id = None;
        }
        if let Some(query) = self.query_mut(key) {
            query.saved = Some(saved);
            query.dirty = true;
        }
        self.text_changed(key, cx);
        self.write_texts(cx);
        self.toast(Tone::Success, "Query Saved", window, cx);
        State::library_changed(cx);
        if close && let Some(id) = self.tab_of(key).map(|tab| tab.id) {
            self.close_tabs(vec![id], false, window, cx);
        }
    }

    /// Shows a query that was renamed, moved, restored or deleted elsewhere.
    pub(crate) fn refresh_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        let with = session.query_tabs.values();
        let with = with.filter_map(|query| Some((query.key, query.saved.as_ref()?.id)));
        for (key, id) in with.collect::<Vec<_>>() {
            let saved = State::get(cx).database.saved_query(id);
            let Some(saved) = self.check(saved, window, cx) else {
                return;
            };
            let Some(query) = self.query_mut(key).filter(|query| query.saved != saved) else {
                continue;
            };
            let unchanged = !query.unsaved();
            let text = saved.as_ref().map(|saved| saved.text.clone());
            let title = saved.as_ref().map(|saved| saved.title.clone());
            let editor = query.editor.clone();
            let differs = text.as_ref().is_some_and(|text| *text != query.text);
            query.saved = saved;
            query.dirty = true;
            if let Some(tab) = self.tab_of(key) {
                match title {
                    Some(title) => tab.title = title,
                    None => tab.saved_query_id = None,
                }
            }
            if let Some(text) = text.filter(|_| unchanged && differs) {
                editor.update(cx, |editor, cx| editor.set_text(text, window, cx));
            }
            self.text_changed(key, cx);
        }
        self.write_texts(cx);
    }

    fn set_wrap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = self.active_query_mut() else {
            return;
        };
        query.wrap = !query.wrap;
        let (wrap, state) = (query.wrap, query.editor.read(cx).state.clone());
        state.update(cx, |state, cx| state.set_soft_wrap(wrap, window, cx));
    }

    fn render_query_toolbar(&self, query: &QueryTab, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme(cx);
        let selected = query.editor.read(cx).state.read(cx).selected_range();
        let (key, busy) = (query.key, query.running.is_some() || query.applying);
        let pending = query.pending(cx) > 0;
        let blocked = busy || pending;
        let label = |main: bool, cx: &App| match (runs_current(main, cx), selected.is_empty()) {
            (true, _) => "Run Current",
            (false, true) => "Run All",
            (false, false) => "Run Selection",
        };
        let (main, other) = (label(true, cx), label(false, cx));
        let hint = match (busy, pending) {
            (true, _) => Some("Query is already running."),
            (_, true) => Some(PENDING),
            _ => None,
        };
        let run = icon_text_button(
            "query-run",
            icons::PLAY_ARROW,
            main,
            ButtonKind::Primary,
            cx,
        );
        let run = tool(run)
            .rounded_r_none()
            .when(blocked, |this| this.opacity(0.5))
            .when_some(hint, |this, hint| this.tooltip(tooltip(hint)))
            .on_click(cx.listener(|this, _, window, cx| this.run_action(true, window, cx)))
            .seen();
        let more = tool(button("query-run-menu", "", ButtonKind::Primary, cx))
            .rounded_l_none()
            .px(z(2.))
            .border_l_1()
            .border_color(Hsla::from(theme.background).opacity(0.4))
            .child(icon(icons::ARROW_DROP_DOWN).text_size(z(16.)));
        let runs = move |_: &Self, _: &mut Window, cx: &mut Context<Self>| {
            let run = |label: &'static str, main: bool, action: &str, cx: &App| {
                Item::new(
                    label,
                    move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        this.run_action(main, window, cx);
                    },
                )
                .shortcut(keys(action, cx))
                .disabled(blocked)
            };
            let to_file = |label: &str, main: bool, action: &str, cx: &App| {
                Item::new(
                    format!("{label} to File"),
                    move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        this.run_text(main, true, window, cx);
                    },
                )
                .shortcut(keys(action, cx))
                .disabled(blocked)
            };
            vec![
                run(main, true, "queryEditor.primaryQueryAction", cx),
                run(other, false, "queryEditor.secondaryQueryAction", cx),
                Item::separator(),
                to_file(main, true, "queryEditor.primaryQueryToFileAction", cx),
                to_file(other, false, "queryEditor.secondaryQueryToFileAction", cx),
            ]
        };
        let save = tool(button("query-save", "Save", ButtonKind::Flat, cx))
            .rounded(z(4.))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.save_query(key, false, window, cx);
            }))
            .seen();
        let history = query.saved.as_ref().map(|saved| {
            hint_button(
                "query-history",
                icons::HISTORY,
                "View Edit History",
                format!("Updated at {}", saved.updated_at),
                17.,
                cx,
            )
            .on_click(cx.listener(|this, _, window, cx| this.open_versions(window, cx)))
            .seen()
        });
        let settings = menu_button("editor-settings", icons::SETTINGS, "Editor settings", cx);
        let choices = |this: &Self, _: &mut Window, cx: &mut Context<Self>| {
            let keymap = State::get(cx).settings().keymap;
            let wrap = this.active_query().is_some_and(|query| query.wrap);
            let choose = |label: &'static str, to: Keymap| {
                Item::new(
                    label,
                    move |_: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                        State::update_settings(cx, |settings| settings.keymap = to);
                    },
                )
                .checked(keymap == to)
            };
            vec![
                Item::heading("Editor keymap"),
                choose("default", Keymap::Default),
                choose("vim", Keymap::Vim),
                Item::separator(),
                Item::new("Wrap Text", |this, window, cx| this.set_wrap(window, cx)).checked(wrap),
            ]
        };
        let transactions = self
            .session
            .as_ref()
            .is_some_and(|session| session.driver.features().transactions);
        div()
            .id("query-toolbar")
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(r(0.5))
            .min_h(z(37.2))
            .px(r(1.))
            .py(r(0.2))
            .text_size(r(0.78))
            .border_b_1()
            .border_color(Hsla::from(theme.palette.gray.alpha(4)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(r(0.25))
                    .child(div().flex().child(run).child(self.with_menu(
                        "query-run-menu",
                        more,
                        runs,
                        cx,
                    )))
                    .child(save)
                    .children(history)
                    .child(self.with_menu("editor-settings", settings, choices, cx)),
            )
            .children(transactions.then(|| self.render_transaction(query, cx)))
            .into_any_element()
    }

    fn render_transaction(&self, query: &QueryTab, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme(cx);
        let gray = &theme.palette.gray;
        let active = query.transaction.is_some();
        let warned = query.transaction.as_ref().is_some_and(|t| t.warned);
        let (key, busy) = (query.key, query.running.is_some());
        let mode = if active {
            let yellow = &theme.palette.yellow;
            div()
                .id("transaction-active")
                .aria_label("Transaction active")
                .flex()
                .items_center()
                .gap(r(0.3))
                .h(z(24.))
                .px(r(0.7))
                .rounded_full()
                .bg(Hsla::from(yellow.alpha(4)))
                .text_color(Hsla::from(yellow.solid(11)))
                .child(icon(icons::COMMIT).text_size(z(16.)))
                .child("Transaction active")
                .tooltip(tooltip(
                    "Once committed or rolled back, it will be deactivated.",
                ))
                .seen()
        } else {
            let on = Hsla::from(gray.solid(6));
            let part = |id: &'static str, label: &'static str, hint: &'static str, manual: bool| {
                let chosen = query.manual == manual;
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label(label)
                    .aria_selected(chosen)
                    .flex()
                    .items_center()
                    .h_full()
                    .px(r(0.6))
                    .rounded(z(4.))
                    .cursor_pointer()
                    .when(chosen, |this| this.bg(on))
                    .when(!chosen, |this| this.opacity(0.7))
                    .child(label)
                    .tooltip(tooltip(hint))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_manual(manual, window, cx);
                    }))
                    .seen()
            };
            let auto_label = if query.manual { "Auto" } else { "Auto Commit" };
            let manual_label = if query.manual {
                "Manual Commit"
            } else {
                "Manual"
            };
            div()
                .flex()
                .items_center()
                .h(z(24.))
                .p(z(2.))
                .rounded(z(6.))
                .bg(Hsla::from(gray.alpha(4)))
                .child(part(
                    "commit-auto",
                    auto_label,
                    "Auto commit mode – This is the way it works by default. No need to worry \
                     about it.",
                    false,
                ))
                .child(part(
                    "commit-manual",
                    manual_label,
                    "Manual commit mode – Write actions will require you to manually commit \
                     your changes",
                    true,
                ))
                .into_any_element()
        };
        let begin = (query.manual && !active).then(|| {
            small(button("transaction-begin", "Begin", ButtonKind::Flat, cx))
                .on_click(cx.listener(|this, _, window, cx| this.begin_transaction(window, cx)))
                .seen()
        });
        let keep = warned.then(|| {
            small(button(
                "transaction-keep",
                "Keep Alive",
                ButtonKind::Flat,
                cx,
            ))
            .on_click(cx.listener(move |this, _, _, cx| this.keep_alive(key, cx)))
            .seen()
        });
        let ends = (query.manual || active).then(|| {
            let off = !active || busy;
            let hint = |name: &str, action: &str| match keys(action, cx) {
                Some(keys) => format!("{name} ({keys})"),
                None => name.into(),
            };
            let commit = small(button(
                "transaction-commit",
                "Commit",
                ButtonKind::Primary,
                cx,
            ))
            .when(off, |this| this.opacity(0.4).cursor_default())
            .tooltip(tooltip(hint("Commit", "queryEditor.manualCommit")))
            .on_click(cx.listener(|this, _, window, cx| this.commit_active(window, cx)))
            .seen();
            let back = small(button(
                "transaction-rollback",
                "Rollback",
                ButtonKind::Flat,
                cx,
            ))
            .when(off, |this| this.opacity(0.4).cursor_default())
            .tooltip(tooltip(hint("Rollback", "queryEditor.manualRollback")))
            .on_click(cx.listener(|this, _, window, cx| this.rollback_active(window, cx)))
            .seen();
            [back, commit]
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(r(0.4))
            .child(mode)
            .children(begin)
            .children(keep)
            .children(ends.into_iter().flatten())
            .into_any_element()
    }

    pub(crate) fn render_query(
        &self,
        query: &QueryTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme(cx);
        let (toolbar, top) = match &query.shell {
            Some(shell) => (None, self.render_shell(query, shell, cx)),
            None => (
                Some(self.render_query_toolbar(query, cx)),
                query.editor.clone().into_any_element(),
            ),
        };
        let area = query.area.clone();
        let measure = canvas(move |bounds, _, _| area.set(bounds), |_, (), _, _| {})
            .absolute()
            .size_full();
        div()
            .key_context("QueryTab")
            .flex()
            .flex_col()
            .size_full()
            .on_action(cx.listener(|this, _: &crate::RunPrimary, window, cx| {
                this.run_action(true, window, cx);
            }))
            .when(query.shell.is_none(), |this| {
                this.on_action(
                    cx.listener(|this, _: &crate::RunPrimaryToFile, window, cx| {
                        this.run_text(true, true, window, cx);
                    }),
                )
                .on_action(cx.listener(
                    |this, _: &crate::RunSecondaryToFile, window, cx| {
                        this.run_text(false, true, window, cx);
                    },
                ))
            })
            .on_action(cx.listener(|this, _: &crate::RunSecondary, window, cx| {
                this.run_action(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::Save, window, cx| {
                let Some(query) = this.active_query() else {
                    return;
                };
                let in_grid = query.grid.focus_handle(cx).contains_focused(window, cx);
                match in_grid && query.pending(cx) > 0 {
                    true => this.apply_result(window, cx),
                    false => this.save_query(query.key, false, window, cx),
                }
            }))
            .on_action(cx.listener(|this, _: &crate::Cancel, window, cx| {
                this.cancel_in_query(window, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::SelectEditor, window, cx| {
                this.focus_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::SwitchPane, window, cx| {
                this.switch_pane(window, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::NextResult, window, cx| {
                this.step_result(1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::PreviousResult, window, cx| {
                this.step_result(-1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::SearchResults, window, cx| {
                this.open_result_search(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &crate::CommitTransaction, window, cx| {
                    this.commit_active(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::RollbackTransaction, window, cx| {
                    this.rollback_active(window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &crate::FormatQuery, window, cx| {
                this.format_query(None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::OpenValueEditor, window, cx| {
                this.open_value_editor(window, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::OpenInSqlEditor, window, cx| {
                this.result_to_sql(window, cx);
            }))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .child(measure)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .h(relative(query.split))
                            .overflow_hidden()
                            .children(toolbar)
                            .child(div().flex_1().min_h(px(0.)).child(top)),
                    )
                    .child(
                        div()
                            .id("resize-results")
                            .flex_none()
                            .h(z(6.))
                            .border_t_1()
                            .border_color(Hsla::from(theme.palette.gray.alpha(5)))
                            .cursor_row_resize()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.resize_results();
                                    cx.stop_propagation();
                                }),
                            )
                            .seen(),
                    )
                    .child(self.render_results(query, window, cx)),
            )
            .into_any_element()
    }

    pub(crate) fn render_params(
        &self,
        form: &ParamsForm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let muted = Hsla::from(theme(cx).palette.gray.solid(10));
        let help = "You need to use single quotes around string values. Blank values are invalid";
        let mut body = vec![div().text_color(muted).child(help).into_any_element()];
        let error = form.error.clone();
        body.extend(error.map(|error| {
            alert(Tone::Danger, Some(icons::ERROR_OUTLINE), error, cx).into_any_element()
        }));
        for (index, (name, input)) in form.inputs.iter().enumerate() {
            let row = div()
                .flex()
                .items_center()
                .gap(r(0.6))
                .child(div().w(r(6.)).flex_none().truncate().child(name.clone()))
                .child(text_field(("param", index), input, None, window, cx));
            body.push(row.into_any_element());
        }
        body
    }

    pub(crate) fn render_save_query(
        &self,
        form: &SaveQuery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut body = Vec::new();
        let error = form.error.clone();
        body.extend(error.map(|error| {
            alert(Tone::Danger, Some(icons::ERROR_OUTLINE), error, cx).into_any_element()
        }));
        let field = text_field("dialog-input", &form.title, None, window, cx);
        body.push(labeled("Title", field).into_any_element());
        let folders = self.session.as_ref().map(|s| s.query_folders.as_slice());
        if let Some(folders) = folders.filter(|folders| !folders.is_empty()) {
            let chosen = folders.iter().find(|folder| Some(folder.id) == form.folder);
            let name = chosen.map_or("No folder".into(), |folder| folder.name.clone());
            let choices = |this: &Self, _: &mut Window, _: &mut Context<Self>| {
                let folders = this.query_folder_options(None).into_iter();
                let item = |(id, name, depth): (Option<i64>, SharedString, usize)| {
                    let label = format!("{}{name}", "   ".repeat(depth.saturating_sub(1)));
                    Item::new(
                        label,
                        move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                            if let Some(Dialog::SaveQuery(form)) = &mut this.dialog {
                                form.folder = id;
                            }
                            cx.notify();
                        },
                    )
                };
                folders.map(item).collect()
            };
            let select = self.select("save-query-folder", name, choices, cx);
            body.push(labeled("Folder", select).into_any_element());
        }
        body
    }
}

impl Transaction {
    fn new() -> Self {
        Self {
            used: Instant::now(),
            warned: false,
        }
    }
}

pub(crate) fn session_id(this: &Workspace) -> Option<u64> {
    this.session.as_ref().map(|session| session.id)
}

/// Whether an action runs only the query at the cursor.
fn runs_current(main: bool, cx: &App) -> bool {
    let name = if main {
        "ui.queryEditor.primaryQueryAction"
    } else {
        "ui.queryEditor.secondaryQueryAction"
    };
    State::get(cx).config.text(name) == "submitCurrentQuery"
}

fn param_types(kind: ConnectionKind, cx: &App) -> ParamTypes {
    let config = &State::get(cx).config;
    let path =
        |key: &str| selisik_core::config::Config::db_path(kind, &format!("paramTypes.{key}"));
    let marks = |key: &str| {
        let list = config.list(&path(key)).iter();
        list.filter_map(|mark| mark.chars().next()).collect()
    };
    ParamTypes {
        positional: config.bool(&path("positional")),
        numbered: marks("numbered"),
        named: marks("named"),
    }
}

/// The lines that are not empty. Each is a command of Redis.
fn lines(text: &str) -> Vec<Range<usize>> {
    let mut at = 0;
    let ranges = text.split('\n').filter_map(|line| {
        let start = at;
        at += line.len() + 1;
        (!line.trim().is_empty()).then_some(start..start + line.len())
    });
    ranges.collect()
}

/// `1 row`, `2 rows`.
pub(crate) fn rows_text(count: u64) -> String {
    plural(count as usize, "row")
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use selisik_db::sql::Dialect;

    #[test]
    fn finds_the_current_query() {
        let text = "select 1;\n\nselect 2;\n  ";
        let ranges = statement::split(Dialect::Sqlite, text);
        let ranges: Vec<_> = ranges.into_iter().map(|one| one.range).collect();
        let at = |start: usize, end: usize| current(&ranges, &(start..end));
        assert_eq!(at(0, 0), Some(0));
        assert_eq!(at(9, 9), Some(0));
        assert_eq!(at(11, 11), Some(1));
        assert_eq!(at(text.len(), text.len()), Some(1));
        assert_eq!(at(12, 14), Some(1));
        assert_eq!(at(3, 14), Some(0));
        assert_eq!(current(&[], &(0..0)), None);
        assert_eq!(lines("get a\n\n set b 1"), [0..5, 7..15]);
    }

    #[test]
    fn counts_transactions() {
        let count = |sql: &str| opened(&statement::split(Dialect::Postgres, sql));
        assert_eq!(count("begin; select 1"), 1);
        assert_eq!(count("begin; select 1; commit"), 0);
        assert_eq!(count("rollback"), -1);
        assert_eq!(count("savepoint a; rollback to savepoint a"), 0);
        assert_eq!(count("start transaction"), 1);
        assert_eq!(count("begin; end"), 0);
    }

    #[test]
    fn finds_errors() {
        assert_eq!(byte_at("é select", 3), 3);
        assert_eq!(byte_at("ab", 9), 2);
        assert_eq!(word_at("select nme, x", 7), 7..10);
        assert_eq!(word_at("a )", 2), 2..3);
        assert_eq!(word_at("a", 1), 1..1);
    }
}
