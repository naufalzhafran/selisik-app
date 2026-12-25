//! The open connection: connecting, switching databases, and changing entities.

use crate::builder::BuilderTab;
use crate::complete::{Completer, Names};
use crate::diagram::{DiagramTab, Scope};
use crate::overlay::{AddDatabase, Dialog, Item, Prompt, SaveOpen};
use crate::query::QueryTab;
use crate::structure::StructureTab;
use crate::table::TableTab;
use crate::tabs::Tabs;
use crate::tools::Tool;
use crate::tree::{Entity as Entry, Tree};
use crate::viewer::Viewer;
use crate::{State, Workspace};
use gpui_kit::component::input::InputState;
use gpui_kit::*;
use selisik_core::connection::{ConnectionKind, SavedConnection};
use selisik_core::database::Database;
use selisik_core::tab::{QueryItem, Tab, TabKind};
use selisik_db::{
    Driver, Element as Kind, Error, Filter, Limits, NameFilter, Routine, Table, TableQuery,
    TableRef,
};
use selisik_ui::controls::Tone;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

pub(crate) struct Session {
    /// Tells apart sessions, so that late results of an old one are dropped.
    pub id: u64,
    pub connection: SavedConnection,
    pub driver: Arc<dyn Driver>,
    pub database: Option<String>,
    pub databases: Vec<String>,
    pub tree: Tree,
    pub tabs: Tabs,
    /// The tables that were shown, by the id of their tab.
    pub tables: HashMap<i64, TableTab>,
    /// The editors that were shown, by the id of their tab.
    pub query_tabs: HashMap<i64, QueryTab>,
    /// The same for the structure of tables, and for new tables.
    pub structures: HashMap<i64, StructureTab>,
    pub builders: HashMap<i64, BuilderTab>,
    pub diagrams: HashMap<i64, DiagramTab>,
    /// And for exports, imports and backups.
    pub tools: HashMap<i64, Tool>,
    /// What the editors suggest.
    pub completer: Completer,
    pub viewer: Viewer,
    pub history: Vec<QueryItem>,
    pub history_open: bool,
}

impl Session {
    /// The database as pins and hidden items are stored with.
    pub fn database_key(&self) -> &str {
        self.database.as_deref().unwrap_or_default()
    }

    pub fn single_database(&self) -> bool {
        self.connection.kind == ConnectionKind::Sqlite
    }
}

/// Queries that were saved before saving was removed keep their text.
fn keep_texts(mut tabs: Vec<Tab>, database: &Database) -> Vec<Tab> {
    for tab in &mut tabs {
        let Some(id) = tab.saved_query_id else {
            continue;
        };
        if !tab.unsaved_changes || tab.unsaved_text.is_none() {
            match database.saved_query_text(id) {
                Ok(text) => tab.unsaved_text = Some(text),
                Err(error) => {
                    tracing::error!("A saved query could not be read: {error}");
                    continue;
                }
            }
        }
        tab.saved_query_id = None;
        // So that it is written, although it did not move.
        tab.position = 0.;
    }
    tabs
}

fn limits(kind: ConnectionKind, cx: &App) -> Limits {
    let state = State::get(cx);
    let mut limits = Limits::default();
    if kind == ConnectionKind::Sqlite && state.config.bool("security.allowRuntimeExtensions") {
        let files = state.settings().sqlite_extension_files.iter();
        limits.sqlite_extensions = files.map(PathBuf::from).collect();
    }
    limits
}

fn active_database(connection: &SavedConnection) -> Option<String> {
    let name = connection.database.clone().filter(|name| !name.is_empty());
    match connection.kind {
        ConnectionKind::Redis => name.or(Some("0".into())),
        _ => name,
    }
}

async fn entities(driver: Arc<dyn Driver>) -> selisik_db::Result<(Vec<Table>, Vec<Routine>)> {
    let filter = NameFilter::default();
    let mut tables = driver.list_tables(&filter).await?;
    tables.extend(driver.list_views(&filter).await?);
    let routines = match driver.features().routines {
        true => driver.list_routines(&filter).await?,
        false => Vec::new(),
    };
    Ok((tables, routines))
}

impl Workspace {
    /// Runs work in the background, then `done` with its result.
    pub(crate) fn run<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let work = State::run(cx, work);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(result) = work.await {
                this.update_in(cx, |this, window, cx| {
                    done(this, result, window, cx);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// The same for work with the open connection. Its result is dropped if
    /// that connection is closed by then.
    pub(crate) fn run_in_session<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.session.as_ref().map(|session| session.id);
        let done = move |this: &mut Self, result, window: &mut Window, cx: &mut Context<Self>| {
            if id.is_some() && this.session.as_ref().map(|session| session.id) == id {
                done(this, result, window, cx);
            }
        };
        self.run(work, done, window, cx);
    }

    pub(crate) fn connect_now(
        &mut self,
        connection: SavedConnection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.connecting {
            let text = "A connection attempt is already in progress";
            self.toast(Tone::Warning, text, window, cx);
            return;
        }
        self.connecting = true;
        if let Some(form) = &mut self.form {
            form.error = None;
        }
        let limits = limits(connection.kind, cx);
        cx.notify();
        let work = async move {
            let result = selisik_db::connect(&connection, &limits).await;
            (connection, result)
        };
        let done =
            |this: &mut Self,
             (connection, result): (SavedConnection, selisik_db::Result<Arc<dyn Driver>>),
             window: &mut Window,
             cx: &mut Context<Self>| {
                this.connecting = false;
                match result {
                    Ok(driver) => this.connected(connection, driver, window, cx),
                    Err(error) => {
                        // Shown in the form, where it can be fixed.
                        if this.form.is_none() {
                            this.edit(connection, window, cx);
                        }
                        if let Some(form) = &mut this.form {
                            form.error = Some(error.to_string());
                        }
                        let text = "Error establishing a connection";
                        this.toast(Tone::Danger, text, window, cx);
                    }
                }
            };
        self.run(work, done, window, cx);
    }

    fn connected(
        &mut self,
        mut connection: SavedConnection,
        driver: Arc<dyn Driver>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The file exists now.
        if let Some(options) = connection.options.as_object_mut()
            && options.remove("createDatabaseFile").is_some()
            && connection.id.is_some()
        {
            let saved = State::get(cx).database.save_connection(&connection);
            self.check(saved, window, cx);
        }
        let recorded = State::get(cx).database.record_use(&connection);
        self.check(recorded, window, cx);
        State::library_changed(cx);

        self.next_session += 1;
        let tabs = match connection.id {
            Some(id) => {
                let tabs = State::get(cx).database.tabs(id);
                self.check(tabs, window, cx).unwrap_or_default()
            }
            None => vec![],
        };
        self.form = None;
        let names = Names::new(driver.dialect(), &State::get(cx).config);
        let completer = Completer {
            names: Rc::new(RefCell::new(names)),
            driver: Rc::new(RefCell::new(driver.clone())),
        };
        self.session = Some(Session {
            id: self.next_session,
            database: active_database(&connection),
            databases: vec![],
            tree: Tree::new(connection.kind != ConnectionKind::Redis, window, cx),
            tabs: Tabs::new(keep_texts(tabs, &State::get(cx).database)),
            tables: HashMap::new(),
            query_tabs: HashMap::new(),
            structures: HashMap::new(),
            builders: HashMap::new(),
            diagrams: HashMap::new(),
            tools: HashMap::new(),
            completer,
            viewer: Viewer::new(window, cx),
            history: vec![],
            history_open: true,
            connection,
            driver,
        });
        self.load_queries(window, cx);
        self.load_names(window, cx);
        self.load_databases(window, cx);
        self.load_entities(window, cx);
        self.update_title(window, cx);
        self.focus.focus(window, cx);
    }

    pub(crate) fn update_title(&self, window: &mut Window, _: &Context<Self>) {
        let title = match &self.session {
            Some(session) => {
                let name = session.connection.title(session.database.as_deref());
                format!("{name} - Selisik")
            }
            None => "Selisik".into(),
        };
        window.set_window_title(&title);
    }

    pub(crate) fn disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quick_search = None;
        self.write_texts(cx);
        // Its queries are canceled with it.
        if let Some(session) = self.session.take() {
            let driver = session.driver;
            self.run(
                async move { driver.disconnect().await },
                |_, (), _, _| {},
                window,
                cx,
            );
        }
        self.update_title(window, cx);
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn ask_disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leaving(|this, window, cx| this.disconnect(window, cx), window, cx);
    }

    pub(crate) fn switch_connection(
        &mut self,
        connection: SavedConnection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.disconnect(window, cx);
            this.connect(connection.clone(), window, cx);
        };
        self.leaving(run, window, cx);
    }

    pub(crate) fn reconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        let mut connection = session.connection.clone();
        connection.database = session.database.clone();
        self.toast(Tone::Info, "Reconnecting...", window, cx);
        let done = |this: &mut Self,
                    result: selisik_db::Result<Arc<dyn Driver>>,
                    window: &mut Window,
                    cx: &mut Context<Self>| match result {
            Ok(driver) => {
                this.replace_driver(driver, None, window, cx);
                this.toast(Tone::Success, "Connected", window, cx);
            }
            Err(error) => {
                tracing::warn!("Reconnecting failed: {error}");
                let text = "Reconnection failed. Would you like to try again?";
                let retry: crate::overlay::Run =
                    Rc::new(|this, window, cx| this.reconnect(window, cx));
                let buttons = vec![
                    (
                        "Close",
                        Rc::new(|_: &mut Self, _: &mut Window, _: &mut Context<Self>| {}) as _,
                    ),
                    ("Reconnect", retry),
                ];
                this.toast_with(Tone::Danger, text, buttons, window, cx);
            }
        };
        self.open_driver(connection, done, window, cx);
    }

    fn open_driver(
        &self,
        connection: SavedConnection,
        done: impl FnOnce(
            &mut Self,
            selisik_db::Result<Arc<dyn Driver>>,
            &mut Window,
            &mut Context<Self>,
        ) + 'static,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let limits = limits(connection.kind, cx);
        let work = async move { selisik_db::connect(&connection, &limits).await };
        self.run_in_session(work, done, window, cx);
    }

    fn replace_driver(
        &mut self,
        driver: Arc<dyn Driver>,
        database: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = &mut self.session else {
            return;
        };
        *session.completer.driver.borrow_mut() = driver.clone();
        let old = std::mem::replace(&mut session.driver, driver);
        // Results of the old one are dropped.
        self.next_session += 1;
        session.id = self.next_session;
        if let Some(database) = database {
            session.database = Some(database);
            session.tree.clear();
            session.tabs.leave_tables();
            // The same names are other tables there.
            session.tables.clear();
            session.structures.clear();
            session.diagrams.clear();
            session.tools.clear();
            session.viewer.stale = true;
        }
        self.run(
            async move { old.disconnect().await },
            |_, (), _, _| {},
            window,
            cx,
        );
        self.reset_queries(cx);
        self.resume_tables(window, cx);
        self.resume_structures(window, cx);
        self.resume_builders();
        self.resume_tools();
        self.resume_diagrams(window, cx);
        self.load_names(window, cx);
        self.load_databases(window, cx);
        self.load_entities(window, cx);
        self.update_title(window, cx);
    }

    pub(crate) fn change_database(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self.session.as_ref().and_then(|s| s.database.as_ref());
        if open != Some(&name) {
            let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.open_database(name.clone(), window, cx);
            };
            self.leaving(run, window, cx);
        }
    }

    fn open_database(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let mut connection = session.connection.clone();
        connection.database = Some(name.clone());
        session.tree.loading = true;
        cx.notify();
        let done = move |this: &mut Self,
                         result: selisik_db::Result<Arc<dyn Driver>>,
                         window: &mut Window,
                         cx: &mut Context<Self>| match result {
            Ok(driver) => this.replace_driver(driver, Some(name), window, cx),
            Err(error) => {
                if let Some(session) = &mut this.session {
                    session.tree.loading = false;
                }
                this.toast(Tone::Danger, error.to_string(), window, cx);
            }
        };
        self.open_driver(connection, done, window, cx);
    }

    pub(crate) fn load_databases(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref().filter(|s| !s.single_database()) else {
            return;
        };
        let driver = session.driver.clone();
        let work = async move { driver.list_databases(&NameFilter::default()).await };
        let done = |this: &mut Self, result, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(names) = this.check_driver(result, window, cx)
                && let Some(session) = &mut this.session
            {
                session.databases = names;
            }
        };
        self.run_in_session(work, done, window, cx);
    }

    pub(crate) fn load_entities(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        session.tree.loading = true;
        cx.notify();
        let work = entities(session.driver.clone());
        let done = |this: &mut Self, result, window: &mut Window, cx: &mut Context<Self>| {
            let loaded: Option<(Vec<Table>, _)> = this.check_driver(result, window, cx);
            let Some(session) = &mut this.session else {
                return;
            };
            session.tree.loading = false;
            if let Some((tables, routines)) = loaded {
                let default = session.driver.default_schema().map(String::from);
                let mut names = session.completer.names.borrow_mut();
                names.tables = tables.iter().map(Table::table_ref).collect();
                names.default_schema.clone_from(&default);
                // They may have changed, and are read again when needed.
                names.columns.clear();
                drop(names);
                session
                    .tree
                    .set_entities(tables, routines, default.as_deref());
            }
            this.tree_changed(cx);
        };
        self.run_in_session(work, done, window, cx);
    }

    /// Reads pinned and hidden items of the open database.
    pub(crate) fn load_names(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        let Some(id) = session.connection.id else {
            return;
        };
        let key = session.database_key().to_string();
        let database = &State::get(cx).database;
        let pins = database.pinned_entities(id, &key);
        let hidden = database.hidden_entities(id, &key);
        let schemas = database.hidden_schemas(id, &key);
        let pins = self.check(pins, window, cx).unwrap_or_default();
        let hidden = self.check(hidden, window, cx).unwrap_or_default();
        let schemas = self.check(schemas, window, cx).unwrap_or_default();
        if let Some(session) = &mut self.session {
            session.tree.pins = pins;
            session.tree.hidden = hidden;
            session.tree.hidden_schemas = schemas;
        }
        self.tree_changed(cx);
    }

    pub(crate) fn load_queries(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let database = &State::get(cx).database;
        let id = self.session.as_ref().and_then(|s| s.connection.id);
        let history = id.map_or(Ok(vec![]), |id| database.query_history(id, 100));
        let history = self.check(history, window, cx).unwrap_or_default();
        if let Some(session) = &mut self.session {
            session.history = history;
        }
        cx.notify();
    }

    /// Returns the value, or shows what the database answered. If the
    /// connection is gone, offers to open it again.
    pub(crate) fn check_driver<T>(
        &mut self,
        result: selisik_db::Result<T>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(Error::Connect(error)) => {
                if !matches!(self.dialog, Some(Dialog::Lost(_))) {
                    self.open_dialog(Dialog::Lost(format!("{error}.")), window, cx);
                }
                None
            }
            Err(error) => {
                self.toast(Tone::Danger, error.to_string(), window, cx);
                None
            }
        }
    }

    /// Runs a change to an entity, says how it went, and reads the list again.
    fn change_entity<F>(
        &mut self,
        work: impl FnOnce(Arc<dyn Driver>) -> F,
        success: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) where
        F: Future<Output = selisik_db::Result<()>> + Send + 'static,
    {
        let Some(session) = &self.session else {
            return;
        };
        let work = work(session.driver.clone());
        let done = move |this: &mut Self, result, window: &mut Window, cx: &mut Context<Self>| {
            if this.check_driver(result, window, cx).is_some() {
                this.toast(Tone::Success, success, window, cx);
                this.load_entities(window, cx);
            }
        };
        self.run_in_session(work, done, window, cx);
    }

    /// Why a change is not possible, if it is not.
    fn blocked(&self) -> Option<String> {
        let session = self.session.as_ref()?;
        if session.driver.read_only() {
            return Some("Read-only mode is enabled".into());
        }
        let redis = session.connection.kind == ConnectionKind::Redis;
        redis.then(|| "Not supported for Redis".into())
    }

    /// The menu of a table, view, routine, schema or parameter.
    pub(crate) fn entity_menu(&self, entry: &Entry) -> Vec<Item> {
        let copy_name = {
            let name = entry.name().to_string();
            Item::new("Copy Name", move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(name.clone()));
            })
        };
        if let Entry::Parameter(_) = entry {
            return vec![copy_name];
        }
        let hide = {
            let entry = entry.clone();
            Item::new("Hide", move |this, window, cx| {
                this.set_hidden(&entry, true, window, cx);
            })
        };
        let script = {
            let entry = entry.clone();
            Item::new("SQL: Create", move |this, window, cx| {
                this.open_script(entry.clone(), window, cx);
            })
        };
        let blocked = self.blocked();
        let element = entry.element();
        let rename = {
            let entry = entry.clone();
            Item::new("Rename", move |this, window, cx| {
                this.ask_rename(entry.clone(), window, cx);
            })
        };
        let drop = {
            let entry = entry.clone();
            Item::new("Drop", move |this, window, cx| {
                this.ask_drop(entry.clone(), window, cx);
            })
        };
        let truncate = {
            let entry = entry.clone();
            Item::new("Truncate", move |this, window, cx| {
                this.ask_truncate(entry.clone(), window, cx);
            })
        };
        let kind = self.session.as_ref().map(|session| session.connection.kind);
        let unless = |supported: bool, feature: &str| {
            blocked.clone().or_else(|| {
                let name = kind.map(crate::overlay::kind_name).unwrap_or_default();
                (!supported).then(|| format!("{feature} is not supported for {name}"))
            })
        };
        match entry {
            Entry::Routine(_) => vec![copy_name, hide, Item::separator(), script],
            Entry::Schema(schema) => {
                let postgres = kind == Some(ConnectionKind::Postgres);
                let schema = schema.to_string();
                let diagram = Item::new("View ERD", move |this, window, cx| {
                    this.open_diagram(Scope::Schema(schema.clone()), window, cx);
                });
                vec![
                    diagram,
                    hide,
                    Item::separator(),
                    rename.off(unless(postgres, "Renaming schemas")),
                    drop.off(unless(postgres, "Dropping schemas")),
                    truncate.off(unless(true, "Truncating")),
                ]
            }
            Entry::Table(table) => {
                let redis = kind == Some(ConnectionKind::Redis);
                let open = |label, structure| {
                    let table = table.clone();
                    Item::new(
                        label,
                        move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                            this.open_table(&table, structure, window, cx);
                        },
                    )
                };
                let select = {
                    let table = table.clone();
                    Item::new("SQL: Select Top", move |this, window, cx| {
                        this.open_select(&table, window, cx);
                    })
                };
                let duplicate = {
                    let table = table.clone();
                    Item::new("Duplicate", move |this, window, cx| {
                        this.ask_duplicate(table.table_ref(), window, cx);
                    })
                };
                let sqlite_view =
                    kind == Some(ConnectionKind::Sqlite) && element == Some(Kind::View);
                let is_table = element == Some(Kind::Table);
                let diagram = {
                    let table = table.clone();
                    Item::new("View ERD", move |this, window, cx| {
                        this.open_table_diagram(&table, window, cx);
                    })
                };
                let export = {
                    let table = table.clone();
                    Item::new("Export To File", move |this, window, cx| {
                        this.export_table(&table, Filter::default(), window, cx);
                    })
                };
                let import = {
                    let table = table.clone();
                    Item::new("Import From File", move |this, window, cx| {
                        this.open_import(&table, window, cx);
                    })
                };
                vec![
                    open("View Data", false),
                    open("View Columns", true),
                    diagram.disabled(redis || !is_table),
                    export.disabled(redis),
                    import.off(unless(is_table && !redis, "Importing into this")),
                    Item::separator(),
                    copy_name,
                    hide,
                    Item::separator(),
                    script.disabled(redis),
                    select.disabled(redis),
                    Item::separator(),
                    rename.off(unless(!sqlite_view, "Renaming views")),
                    duplicate.off(unless(is_table, "Duplicating views")),
                    Item::separator(),
                    truncate.off(unless(is_table, "Truncating views")).danger(),
                    drop.off(blocked.clone()).danger(),
                ]
            }
            Entry::Group(..) | Entry::Parameter(_) => vec![],
        }
    }

    fn open_script(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        let driver = session.driver.clone();
        let name = entry.name().to_string();
        let work: std::pin::Pin<Box<dyn Future<Output = selisik_db::Result<String>> + Send>> =
            match entry {
                Entry::Table(table) => {
                    let (name, kind) = (table.table_ref(), table.kind);
                    Box::pin(async move {
                        match kind {
                            selisik_db::TableKind::Table => driver.table_script(&name).await,
                            _ => driver.view_script(&name, kind).await,
                        }
                    })
                }
                Entry::Routine(routine) => {
                    let routine = (*routine).clone();
                    Box::pin(async move { driver.routine_script(&routine).await })
                }
                _ => return,
            };
        let done = move |this: &mut Self, result, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(sql) = this.check_driver(result, window, cx) {
                this.open_query(format!("SQL: {name}"), sql, window, cx);
            }
        };
        self.run_in_session(work, done, window, cx);
    }

    fn open_select(&mut self, table: &Table, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        let query = TableQuery {
            table: table.table_ref(),
            limit: Some(100),
            ..TableQuery::default()
        };
        let sql = session.driver.select_sql(&query);
        if let Some(sql) = self.check_driver(sql, window, cx) {
            self.open_query(format!("SQL: {}", table.name), sql, window, cx);
        }
    }

    pub(crate) fn open_query(
        &mut self,
        title: String,
        sql: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = Tab {
            unsaved_text: Some(sql),
            ..Tab::new(TabKind::Query, title)
        };
        self.open_tab(tab, window, cx);
    }

    fn ask_rename(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        let Some(element) = entry.element() else {
            return;
        };
        let what = match element {
            Kind::Table => "table",
            Kind::Schema => "schema",
            _ => "view",
        };
        let old = entry.name().to_string();
        let name = entry.table_ref();
        let changed = {
            let old = old.clone();
            move |new: &str| match new {
                "" => Err("Name is required".to_string()),
                new if new == old => Err("The name is the same".to_string()),
                _ => Ok(()),
            }
        };
        let to_sql: crate::overlay::PromptSubmit = {
            let (name, changed) = (name.clone(), changed.clone());
            Rc::new(move |this, new, window, cx| {
                changed(&new)?;
                let session = this.session.as_ref().ok_or("Not connected")?;
                let sql = session.driver.rename_sql(&name, element, &new);
                let sql = sql.map_err(|error| error.to_string())?;
                this.open_query(format!("SQL: {}", name.name), sql, window, cx);
                Ok(())
            })
        };
        let submit: crate::overlay::PromptSubmit = Rc::new(move |this, new, window, cx| {
            changed(&new)?;
            let name = name.clone();
            let rename = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                let (name, new) = (name.clone(), new.clone());
                let success = format!("{} renamed to {new}", name.name);
                let work = |driver: Arc<dyn Driver>| async move {
                    driver.rename(&name, element, &new).await
                };
                this.change_entity(work, success, window, cx);
            };
            let title = format!("Are you sure you want to rename the {what}?");
            let warning = "This may disrupt objects that reference it.";
            this.confirm(title, warning, "Yes", rename, window, cx);
            Ok(())
        });
        let input = cx.new(|cx| InputState::new(window, cx).default_value(old));
        let prompt = Prompt {
            title: format!("Rename {what}").into(),
            warning: Some(
                "Be cautious when renaming database object, as it may disrupt related queries, \
                 functions, procedures, or other objects that reference it.",
            ),
            label: "Name",
            input,
            yes: "Apply",
            submit,
            other: Some(("Copy to SQL", to_sql)),
            error: None,
        };
        self.open_dialog(Dialog::Prompt(prompt), window, cx);
    }

    fn ask_drop(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        let Some(element) = entry.element() else {
            return;
        };
        let name = entry.table_ref();
        let title = format!("Really Drop {}?", name.name);
        let yes = format!("Drop {}", name.name);
        let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let name = name.clone();
            let success = format!("{} dropped successfully", name.name);
            if element != Kind::Schema {
                this.close_table_tabs(&name, window, cx);
            }
            let work =
                |driver: Arc<dyn Driver>| async move { driver.drop_element(&name, element).await };
            this.change_entity(work, success, window, cx);
        };
        self.confirm(title, "This change cannot be undone", yes, run, window, cx);
    }

    fn ask_truncate(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        let schema = matches!(entry, Entry::Schema(_));
        let name = entry.table_ref();
        let title = format!("Really Truncate {}?", name.name);
        let yes = format!("Truncate {}", name.name);
        let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let name = name.clone();
            let success = format!("{} truncated successfully", name.name);
            let work = |driver: Arc<dyn Driver>| async move {
                match schema {
                    true => driver.truncate_all(Some(&name.name)).await,
                    false => driver.truncate(&name).await,
                }
            };
            this.change_entity(work, success, window, cx);
        };
        self.confirm(title, "This change cannot be undone", yes, run, window, cx);
    }

    fn ask_duplicate(&mut self, table: TableRef, window: &mut Window, cx: &mut Context<Self>) {
        let input =
            cx.new(|cx| InputState::new(window, cx).default_value(format!("{}_copy", table.name)));
        let title = format!("Duplicate {}", table.name);
        let submit: crate::overlay::PromptSubmit = Rc::new(move |this, new, window, cx| {
            if new.is_empty() {
                return Err("Name is required".into());
            }
            let table = table.clone();
            let success = format!("{} duplicated to {new}", table.name);
            let work =
                |driver: Arc<dyn Driver>| async move { driver.duplicate(&table, &new).await };
            this.change_entity(work, success, window, cx);
            Ok(())
        });
        let prompt = Prompt {
            title: title.into(),
            warning: None,
            label: "New table name",
            input,
            yes: "Duplicate",
            submit,
            other: None,
            error: None,
        };
        self.open_dialog(Dialog::Prompt(prompt), window, cx);
    }

    /// Opens the dialog, then fills in what the server supports.
    pub(crate) fn ask_add_database(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        let driver = session.driver.clone();
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Database Name"));
        let form = AddDatabase {
            name,
            charsets: vec![],
            charset: String::new(),
            collations: vec![],
            collation: String::new(),
            error: None,
        };
        self.open_dialog(Dialog::AddDatabase(form), window, cx);
        let work = async move {
            let charsets = driver.list_charsets().await?;
            let default = driver.default_charset().await?;
            Ok((charsets, default))
        };
        let done = |this: &mut Self,
                    result: selisik_db::Result<(Vec<String>, Option<String>)>,
                    window: &mut Window,
                    cx: &mut Context<Self>| {
            if let Some((charsets, default)) = this.check_driver(result, window, cx)
                && let Some(Dialog::AddDatabase(form)) = &mut this.dialog
            {
                let charset = default.or_else(|| charsets.first().cloned());
                form.charsets = charsets;
                this.choose_charset(charset.unwrap_or_default(), window, cx);
            }
        };
        self.run_in_session(work, done, window, cx);
    }

    pub(crate) fn choose_charset(
        &mut self,
        charset: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(session), Some(Dialog::AddDatabase(form))) = (&self.session, &mut self.dialog)
        else {
            return;
        };
        form.charset = charset.clone();
        let driver = session.driver.clone();
        let work = async move { driver.list_collations(&charset).await };
        let done = |this: &mut Self, result, window: &mut Window, cx: &mut Context<Self>| {
            let collations: Option<Vec<String>> = this.check_driver(result, window, cx);
            if let Some(Dialog::AddDatabase(form)) = &mut this.dialog {
                form.collations = collations.unwrap_or_default();
                form.collation = form.collations.first().cloned().unwrap_or_default();
            }
        };
        self.run_in_session(work, done, window, cx);
    }

    pub(crate) fn charset_select(&self, form: &AddDatabase, cx: &mut Context<Self>) -> AnyElement {
        let choices = |this: &Self, _: &mut Window, _: &mut Context<Self>| {
            let Some(Dialog::AddDatabase(form)) = &this.dialog else {
                return vec![];
            };
            let item = |name: &String| {
                let name = name.clone();
                Item::new(
                    name.clone(),
                    move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        this.choose_charset(name.clone(), window, cx);
                    },
                )
            };
            form.charsets.iter().map(item).collect()
        };
        self.select("add-database-charset", form.charset.clone(), choices, cx)
            .into_any_element()
    }

    pub(crate) fn collation_select(
        &self,
        form: &AddDatabase,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let choices = |this: &Self, _: &mut Window, _: &mut Context<Self>| {
            let Some(Dialog::AddDatabase(form)) = &this.dialog else {
                return vec![];
            };
            let item = |name: &String| {
                let name = name.clone();
                Item::new(
                    name.clone(),
                    move |this: &mut Self, _: &mut Window, _: &mut Context<Self>| {
                        if let Some(Dialog::AddDatabase(form)) = &mut this.dialog {
                            form.collation = name.clone();
                        }
                    },
                )
            };
            form.collations.iter().map(item).collect()
        };
        self.select(
            "add-database-collation",
            form.collation.clone(),
            choices,
            cx,
        )
        .into_any_element()
    }

    pub(crate) fn add_database(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(session), Some(Dialog::AddDatabase(form))) = (&self.session, &mut self.dialog)
        else {
            return;
        };
        let name = form.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            form.error = Some("Name is required".into());
            cx.notify();
            return;
        }
        let (charset, collation) = (form.charset.clone(), form.collation.clone());
        let driver = session.driver.clone();
        let work = async move { driver.create_database(&name, &charset, &collation).await };
        let done = |this: &mut Self,
                    result: selisik_db::Result<String>,
                    window: &mut Window,
                    cx: &mut Context<Self>| match result {
            Ok(name) => {
                this.close_dialog(window, cx);
                this.toast(Tone::Success, "The database was created", window, cx);
                this.change_database(name, window, cx);
            }
            Err(error) => {
                if let Some(Dialog::AddDatabase(form)) = &mut this.dialog {
                    form.error = Some(format!("The database could not be created: {error}"));
                }
            }
        };
        self.run_in_session(work, done, window, cx);
    }

    /// Opens the dialog that saves the open connection.
    pub(crate) fn ask_save_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        let connection = &session.connection;
        let name = connection.name.clone();
        let form = SaveOpen {
            name: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Connection Name")
                    .default_value(name)
            }),
            color: connection.label_color.clone(),
            remember_password: connection.remember_password,
            folder: connection.folder_id,
            error: None,
        };
        self.open_dialog(Dialog::Save(form), window, cx);
    }

    pub(crate) fn save_open_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(session), Some(Dialog::Save(form))) = (&mut self.session, &mut self.dialog)
        else {
            return;
        };
        let name = form.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            form.error = Some("Name is required".into());
            cx.notify();
            return;
        }
        let connection = &mut session.connection;
        connection.name = name;
        connection.label_color = form.color.clone();
        connection.remember_password = form.remember_password;
        connection.folder_id = form.folder;
        let was_saved = connection.id.is_some();
        match State::get(cx).database.save_connection(connection) {
            Ok(id) => {
                connection.id = Some(id);
                if !was_saved {
                    // From now on, its tabs are kept.
                    let tabs = session.tabs.list.iter_mut();
                    let old: Vec<_> = tabs.map(|tab| std::mem::take(&mut tab.id)).collect();
                    let mut tables = std::mem::take(&mut session.tables);
                    let mut queries = std::mem::take(&mut session.query_tabs);
                    let mut structures = std::mem::take(&mut session.structures);
                    self.save_tabs(window, cx);
                    if let Some(session) = &mut self.session {
                        let ids = old.iter().zip(&session.tabs.list);
                        for (old, tab) in ids {
                            if let Some(table) = tables.remove(old) {
                                session.tables.insert(tab.id, table);
                            }
                            if let Some(query) = queries.remove(old) {
                                session.query_tabs.insert(tab.id, query);
                            }
                            if let Some(structure) = structures.remove(old) {
                                session.structures.insert(tab.id, structure);
                            }
                        }
                        session.tabs.renumber(&old);
                    }
                    self.save_tabs(window, cx);
                }
                self.close_dialog(window, cx);
                self.toast(Tone::Success, "Connection Saved", window, cx);
                self.update_title(window, cx);
                State::library_changed(cx);
            }
            Err(error) => {
                form.error = Some(error.to_string());
                cx.notify();
            }
        }
    }

    /// Tries a connection without opening it.
    pub(crate) fn test_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else {
            return;
        };
        let connection = form.read(cx);
        form.error = None;
        form.testing = true;
        cx.notify();
        let mut limits = limits(connection.kind, cx);
        limits.idle_timeout = Duration::from_secs(1);
        let work = async move {
            let driver = selisik_db::connect(&connection, &limits).await?;
            driver.disconnect().await;
            Ok(())
        };
        let done = |this: &mut Self,
                    result: selisik_db::Result<()>,
                    window: &mut Window,
                    cx: &mut Context<Self>| {
            let Some(form) = &mut this.form else {
                return;
            };
            form.testing = false;
            match result {
                Ok(()) => this.toast(Tone::Success, "Connection looks good!", window, cx),
                Err(error) => {
                    form.error = Some(error.to_string());
                    let text = "Error establishing a connection";
                    this.toast(Tone::Danger, text, window, cx);
                }
            }
        };
        self.run(work, done, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn saved_queries_keep_their_text() {
        let dir = tempfile::tempdir().unwrap();
        let database = Database::open(dir.path()).unwrap();
        let id = database.save_query(None, "Old", "select 1", None).unwrap();
        let tab = Tab {
            id: 1,
            saved_query_id: Some(id),
            ..Tab::new(TabKind::Query, "Old")
        };
        let edited = Tab {
            id: 2,
            unsaved_changes: true,
            unsaved_text: Some("select 2".into()),
            ..tab.clone()
        };
        let tabs = keep_texts(vec![tab, edited], &database);
        let texts: Vec<_> = tabs.iter().map(|tab| tab.unsaved_text.as_deref()).collect();
        assert_eq!(texts, [Some("select 1"), Some("select 2")]);
        assert!(tabs.iter().all(|tab| tab.saved_query_id.is_none()));
        // What was saved is still there.
        assert_eq!(database.saved_query_text(id).unwrap(), "select 1");
    }
}
