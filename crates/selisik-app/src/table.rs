//! The data of a table: reading, filtering, sorting and editing it in a tab.

use crate::copy::Format;
use crate::filter::{self, OPERATORS};
use crate::grid::{Grid, GridColumn, GridEvent, Mark, Target, Widths};
use crate::overlay::{Dialog, Item};
use crate::sheet::Sheet;
use crate::{State, Workspace, cell, toggle_sidebar};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::ConnectionKind;
use selisik_core::keybindings::Os;
use selisik_core::tab::{Tab, TabKind};
use selisik_db::{
    Column, Condition, Direction, Driver, Field, Filter, ForeignKey, Operator, OrderBy, Rows,
    Table, TableKind, TableQuery, TableRef, Value,
};
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};
use serde_json::{Value as Json, json};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Above this, columns get a fixed width instead of one that fits.
const MANY_COLUMNS: usize = 30;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Count {
    Unknown,
    Loading,
    Known(u64),
    Failed,
}

/// One line of the filter builder.
struct Line {
    column: String,
    operator: Operator,
    input: Entity<InputState>,
    or: bool,
    /// Values that were not typed, with the text they are shown as.
    exact: Option<(String, Vec<Value>)>,
    _events: Subscription,
}

pub(crate) struct TableTab {
    pub grid: Entity<Grid>,
    pub table: TableRef,
    /// Not a view.
    is_table: bool,
    /// Whether the columns are known.
    ready: bool,
    pub keys: Vec<ForeignKey>,
    /// Whether the filter is written as SQL.
    raw: bool,
    raw_input: Entity<InputState>,
    lines: Vec<Line>,
    /// The filter of the rows that are shown.
    filter: Filter,
    sort: Option<OrderBy>,
    /// From 1.
    page: u64,
    page_input: Entity<InputState>,
    has_next: bool,
    count: Count,
    updated: Option<Instant>,
    error: Option<String>,
    /// The number of the last request. Results of older ones are dropped.
    request: u64,
    applying: bool,
    _events: Vec<Subscription>,
    _clock: Task<()>,
}

/// What is known about a table besides its rows.
struct Meta {
    columns: Vec<Column>,
    primary: Vec<String>,
    foreign: Vec<ForeignKey>,
}

/// Gets the number of rows.
type AfterCount = Box<dyn FnOnce(&mut Workspace, u64, &mut Window, &mut Context<Workspace>)>;

struct Loaded {
    /// If it was asked for, or if the columns turned out to be different.
    meta: Option<Meta>,
    sort: Option<OrderBy>,
    rows: selisik_db::Result<Rows>,
}

struct Request {
    query: TableQuery,
    /// The columns as they are known.
    known: Vec<String>,
    /// Sorts by the first column if there is no other order.
    sort_first: bool,
}

/// How a column was left by the user.
#[derive(Clone)]
pub(crate) struct Layout {
    name: String,
    width: f32,
    hidden: bool,
}

fn can_sort(kind: ConnectionKind, data_type: &str) -> bool {
    let name = data_type.to_lowercase();
    let base = name.split('(').next().unwrap_or_default().trim();
    let not: &[&str] = match kind {
        ConnectionKind::Redis => return false,
        ConnectionKind::Postgres => &["json", "jsonb", "geometry", "bytea", "xml", "hstore"],
        ConnectionKind::Mysql | ConnectionKind::Mariadb => {
            &["json", "blob", "varbinary", "geometry"]
        }
        ConnectionKind::Sqlite => &["blob"],
    };
    !not.contains(&base)
}

async fn read_meta(driver: &dyn Driver, table: &TableRef) -> selisik_db::Result<Meta> {
    let columns = driver.list_columns(Some(table)).await?;
    let mut primary = driver.primary_keys(table).await?;
    primary.sort_by_key(|key| key.position);
    Ok(Meta {
        columns,
        primary: primary.into_iter().map(|key| key.name).collect(),
        foreign: driver.outgoing_keys(table).await?,
    })
}

async fn read(driver: Arc<dyn Driver>, request: Request) -> Loaded {
    let Request {
        mut query,
        known,
        sort_first,
    } = request;
    let mut meta = None;
    if known.is_empty() {
        match read_meta(driver.as_ref(), &query.table).await {
            Ok(read) => meta = Some(read),
            Err(error) => {
                return Loaded {
                    meta: None,
                    sort: None,
                    rows: Err(error),
                };
            }
        }
    }
    if let Some(meta) = &meta {
        let kind = driver.kind();
        // The column may be gone.
        query.order.retain(|order| {
            meta.columns
                .iter()
                .any(|column| column.name == order.column)
        });
        let first = meta.columns.first();
        let first = first.filter(|column| sort_first && can_sort(kind, &column.data_type));
        if let Some(first) = first.filter(|_| query.order.is_empty()) {
            query.order.push(OrderBy {
                column: first.name.clone(),
                direction: Direction::Asc,
            });
        }
    }
    let rows = driver.select(&query).await;
    if let (Ok(rows), None) = (&rows, &meta) {
        let mut before: Vec<_> = known.iter().collect();
        let mut now: Vec<_> = rows.fields.iter().map(|field| &field.name).collect();
        before.sort();
        now.sort();
        if before != now {
            meta = read_meta(driver.as_ref(), &query.table).await.ok();
        }
    }
    Loaded {
        meta,
        sort: query.order.into_iter().next(),
        rows,
    }
}

/// How often a word is needed, such as `1 pending change`.
pub(crate) fn plural(count: usize, one: &str) -> String {
    let end = if count == 1 { "" } else { "s" };
    format!("{count} {one}{end}")
}

/// The keys of a shortcut, as a tooltip or menu shows them.
pub(crate) fn keys(name: &str, cx: &App) -> Option<String> {
    let shortcuts = State::get(cx).config.shortcuts(name, Os::CURRENT);
    let between = if cfg!(target_os = "macos") { "" } else { "+" };
    let first = shortcuts.first()?;
    Some(first.labels(Os::CURRENT).join(between))
}

impl TableTab {
    fn new(tab: &Tab, window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let config = &State::get(cx).config;
        let number = |name: &str| config.number(&format!("ui.tableTable.{name}")) as f32;
        let widths = Widths {
            min: number("minColumnWidth"),
            max: number("maxColumnWidth"),
            max_initial: number("maxInitialWidth"),
        };
        let grid = cx.new(|cx| {
            let mut grid = Grid::new(widths, cx);
            grid.loading = true;
            grid
        });
        let raw_input = cx.new(|cx| InputState::new(window, cx));
        let page_input = cx.new(|cx| InputState::new(window, cx).default_value("1"));
        let events = vec![
            cx.subscribe_in(&grid, window, |this, grid, event, window, cx| {
                this.grid_event(grid, event, window, cx);
            }),
            cx.subscribe_in(&raw_input, window, |this, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.submit_filter(window, cx);
                }
            }),
            cx.subscribe_in(&page_input, window, |this, input, event, window, cx| {
                if let InputEvent::PressEnter { .. } | InputEvent::Blur = event {
                    let page = input.read(cx).value().trim().parse();
                    let now = this.active_table().map(|table| table.page);
                    match page {
                        Ok(page) if page > 0 && Some(page) != now => {
                            this.go_to_page(page, window, cx);
                        }
                        _ => this.show_page(window, cx),
                    }
                }
            }),
        ];
        // How long ago the rows were read is shown.
        let clock = cx.spawn(async move |this, cx| {
            loop {
                let timer = cx.background_executor().timer(Duration::from_secs(10));
                timer.await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        let filter = tab.filters.as_ref().map(filter::from_json);
        Self {
            grid,
            table: TableRef {
                schema: tab.schema.clone(),
                name: tab.entity.clone().unwrap_or_default(),
            },
            is_table: tab
                .entity_kind
                .as_deref()
                .is_none_or(|kind| kind == "table"),
            ready: false,
            keys: vec![],
            raw: true,
            raw_input,
            lines: vec![],
            filter: filter.unwrap_or_default(),
            sort: None,
            page: 1,
            page_input,
            has_next: false,
            count: Count::Unknown,
            updated: None,
            error: None,
            request: 0,
            applying: false,
            _events: events,
            _clock: clock,
        }
    }

    pub fn pending(&self, cx: &App) -> usize {
        self.grid.read(cx).sheet.pending()
    }

    fn typed_filter(&self, cx: &App) -> Filter {
        if self.raw {
            return Filter::Sql(self.raw_input.read(cx).value().trim().to_string());
        }
        let conditions = self.lines.iter().filter_map(|line| {
            let text = line.input.read(cx).value();
            let mut read = filter::condition(&line.column, line.operator, &text, line.or)?;
            if let Some((shown, values)) = &line.exact
                && *shown == *text
                && !filter::is_null_check(line.operator)
                && (values.len() == 1 || filter::is_list(line.operator))
            {
                read.values.clone_from(values);
            }
            Some(read)
        });
        Filter::Conditions(conditions.collect())
    }

    /// The foreign keys that start with a column. Simple ones come first.
    pub fn keys_of(&self, column: &str) -> Vec<&ForeignKey> {
        let keys = self.keys.iter();
        let keys = keys.filter(|key| key.from_columns.iter().any(|name| name == column));
        let mut keys: Vec<_> = keys.collect();
        keys.sort_by_key(|key| key.from_columns.len());
        keys
    }
}

impl Workspace {
    pub(crate) fn active_table(&self) -> Option<&TableTab> {
        let session = self.session.as_ref()?;
        session.tables.get(&session.tabs.current()?.id)
    }

    /// The cells of the active tab, of a table or of a result.
    pub(crate) fn active_grid(&self) -> Option<&Entity<Grid>> {
        let table = self.active_table().map(|table| &table.grid);
        table.or_else(|| {
            let query = self.active_query()?;
            let result = query.results.get(query.selected)?;
            (!result.data.fields.is_empty()).then_some(&query.grid)
        })
    }

    fn active_table_mut(&mut self) -> Option<&mut TableTab> {
        let session = self.session.as_mut()?;
        session.tables.get_mut(&session.tabs.current()?.id)
    }

    fn active_id(&self) -> Option<i64> {
        self.active_table()?;
        Some(self.tabs()?.current()?.id)
    }

    fn table_mut(&mut self, id: i64) -> Option<&mut TableTab> {
        self.session.as_mut()?.tables.get_mut(&id)
    }

    pub(crate) fn with_grid(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut Grid, &mut Window, &mut Context<Grid>),
    ) {
        if let Some(grid) = self.active_grid().cloned() {
            grid.update(cx, |grid, cx| run(grid, window, cx));
        }
    }

    /// Reads the table of the active tab when it is shown for the first time.
    pub(crate) fn prepare_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let active = session.tabs.active;
        let Some(tab) = session.tabs.list.get_mut(active) else {
            return;
        };
        if tab.kind != TabKind::Table || session.tables.contains_key(&tab.id) {
            return;
        }
        // Edits are not kept when the app closes.
        tab.unsaved_changes = false;
        let (id, redis) = (tab.id, session.connection.kind == ConnectionKind::Redis);
        let table = TableTab::new(tab, window, cx);
        let filter = table.filter.clone();
        let placeholder = if redis {
            "Search"
        } else {
            "name like 'Matthew%'"
        };
        table.raw_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
        });
        session.tables.insert(id, table);
        self.show_filter(id, &filter, window, cx);
        self.load_rows(id, true, window, cx);
    }

    /// Writes a filter into the fields it can be edited in.
    fn show_filter(
        &mut self,
        id: i64,
        filter: &Filter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lines = match filter {
            Filter::Conditions(conditions) => conditions
                .iter()
                .map(|condition| self.filter_line(condition, window, cx))
                .collect(),
            Filter::Sql(_) => vec![],
        };
        let Some(table) = self.table_mut(id) else {
            return;
        };
        match filter {
            Filter::Sql(text) => {
                table.raw = true;
                let text = text.clone();
                let input = table.raw_input.clone();
                input.update(cx, |input, cx| input.set_value(text, window, cx));
            }
            Filter::Conditions(_) if !lines.is_empty() => {
                table.raw = false;
                table.lines = lines;
            }
            Filter::Conditions(_) => {}
        }
    }

    fn filter_line(
        &self,
        condition: &Condition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Line {
        let text = filter::values_text(&condition.values);
        let input = cx.new(|cx| InputState::new(window, cx).default_value(text.clone()));
        let events = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            match event {
                InputEvent::PressEnter { .. } => this.submit_filter(window, cx),
                // An only line that was emptied filters nothing.
                InputEvent::Change if input.read(cx).value().is_empty() => {
                    let only = this.active_table().is_some_and(|table| {
                        table.lines.len() == 1 && !filter::is_empty(&table.filter)
                    });
                    if only {
                        this.submit_filter(window, cx);
                    }
                }
                _ => {}
            }
        });
        Line {
            column: condition.column.clone(),
            operator: condition.operator,
            input,
            or: condition.or,
            exact: Some((text, condition.values.clone())),
            _events: events,
        }
    }

    fn load_rows(&mut self, id: i64, meta: bool, window: &mut Window, cx: &mut Context<Self>) {
        let page_size = State::get(cx)
            .config
            .number("ui.tableTable.pageSize")
            .max(1.) as u64;
        let Some(session) = &mut self.session else {
            return;
        };
        let (driver, sql) = (session.driver.clone(), session.driver.dialect().is_some());
        let Some(table) = session.tables.get_mut(&id) else {
            return;
        };
        table.request += 1;
        let number = table.request;
        let known = match meta || !table.ready {
            true => vec![],
            false => {
                let columns = &table.grid.read(cx).sheet.columns;
                columns.iter().map(|column| column.name.clone()).collect()
            }
        };
        let request = Request {
            query: TableQuery {
                table: table.table.clone(),
                columns: vec![],
                filter: table.filter.clone(),
                order: table.sort.iter().cloned().collect(),
                // One more, to know if there is another page.
                limit: Some(page_size + 1),
                offset: Some((table.page - 1) * page_size),
            },
            known,
            sort_first: sql && table.sort.is_none(),
        };
        table.grid.update(cx, |grid, cx| {
            grid.loading = true;
            cx.notify();
        });
        cx.notify();
        let work = read(driver, request);
        let done =
            move |this: &mut Self, loaded: Loaded, window: &mut Window, cx: &mut Context<Self>| {
                // The tab can have another id by now, but not another request.
                let current = this.table_mut(id).is_some_and(|t| t.request == number);
                if current {
                    this.show_rows(id, loaded, page_size, window, cx);
                }
            };
        self.run_in_session(work, done, window, cx);
    }

    fn show_rows(
        &mut self,
        id: i64,
        loaded: Loaded,
        page_size: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Loaded { meta, sort, rows } = loaded;
        let lost = matches!(&rows, Err(selisik_db::Error::Connect(_)));
        let layout = match &meta {
            Some(_) => self.saved_layout(id, cx),
            None => vec![],
        };
        let (editable, kind) = match &self.session {
            Some(session) => (!session.driver.read_only(), session.connection.kind),
            None => return,
        };
        let config = &State::get(cx).config;
        let fixed = (
            config.number("ui.tableTable.defaultColumnWidth") as f32,
            config.number("ui.tableTable.largeFieldWidth") as f32,
        );
        let Some(table) = self.table_mut(id) else {
            return;
        };
        let (fields, mut values, error) = match rows {
            Ok(rows) => (rows.fields, rows.rows, None),
            Err(error) => (vec![], vec![], Some(error)),
        };
        table.error = error.as_ref().map(ToString::to_string);
        table.has_next = values.len() as u64 > page_size;
        values.truncate(page_size as usize);
        table.updated = Some(Instant::now());
        if error.is_none() {
            table.sort = sort;
        }
        let grid = table.grid.clone();
        let mut new_columns = None;
        let (mut columns, mut primary) = {
            let sheet = &grid.read(cx).sheet;
            (sheet.columns.clone(), sheet.keys.clone())
        };
        if let Some(meta) = meta {
            table.ready = true;
            table.keys = meta.foreign;
            columns = with_fields(meta.columns, &fields);
            let place = |name: &String| columns.iter().position(|column| column.name == *name);
            primary = meta.primary.iter().filter_map(place).collect();
            new_columns = Some(columns.clone());
        }
        let values = in_order(&columns, &fields, values);
        let sorted = table.sort.as_ref().and_then(|order| {
            let index = columns
                .iter()
                .position(|column| column.name == order.column);
            Some((index?, order.direction))
        });
        let (page, keyed, is_table) = (table.page, !primary.is_empty(), table.is_table);
        let new_columns = new_columns.map(|new| {
            let mut shown = grid_columns(&new, &primary, &table.keys, kind, &layout);
            if new.len() > MANY_COLUMNS {
                for column in shown.iter_mut().filter(|column| column.width <= 0.) {
                    let large = cell::is_large(&new[column.index].data_type);
                    column.width = if large { fixed.1 } else { fixed.0 };
                }
            }
            shown
        });
        if table.lines.is_empty()
            && let Some(first) = columns.first()
        {
            let empty = Condition {
                column: first.name.clone(),
                operator: Operator::Equal,
                values: vec![],
                or: false,
            };
            let line = self.filter_line(&empty, window, cx);
            if let Some(table) = self.table_mut(id) {
                table.lines.push(line);
            }
        }
        grid.update(cx, |grid, cx| {
            grid.loading = false;
            grid.insertable = editable && is_table;
            grid.editable = grid.insertable && keyed;
            grid.editable_keys = kind == ConnectionKind::Redis;
            grid.sort = sorted;
            grid.first_row = ((page - 1) * page_size) as usize;
            if let Some(columns) = new_columns {
                grid.columns = columns;
            }
            grid.set_sheet(Sheet::new(columns, primary, values), cx);
            grid.fit_new(window);
        });
        self.update_tab(id, window, cx);
        self.show_page(window, cx);
        self.show_foreign_rows(window, cx);
        if lost && let Some(error) = error {
            self.check_driver::<()>(Err(error), window, cx);
        }
    }

    /// Rows can be added, although not changed, to a table without a key.
    fn can_insert(&self, cx: &App) -> bool {
        self.active_table()
            .is_some_and(|table| table.ready && table.grid.read(cx).insertable)
    }

    /// Keeps the filter and the title of a tab.
    fn update_tab(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let Some(table) = session.tables.get(&id) else {
            return;
        };
        let primary = {
            let sheet = &table.grid.read(cx).sheet;
            let names = sheet
                .keys
                .iter()
                .map(|key| sheet.columns[*key].name.clone());
            names.collect::<Vec<_>>()
        };
        let scope = match &table.filter {
            filter if filter::is_empty(filter) => "all".into(),
            Filter::Conditions(list) => match list.as_slice() {
                [one] if one.operator == Operator::Equal && primary.contains(&one.column) => {
                    filter::values_text(&one.values)
                }
                _ => "custom".into(),
            },
            Filter::Sql(_) => "custom".into(),
        };
        let filters = filter::to_json(&table.filter);
        let Some(tab) = session.tabs.list.iter_mut().find(|tab| tab.id == id) else {
            return;
        };
        tab.unsaved_changes = false;
        if tab.title_scope.as_ref() != Some(&scope) || tab.filters != filters {
            tab.title_scope = Some(scope);
            tab.filters = filters;
            // So that it is written, although it did not move.
            tab.position = 0.;
            self.save_tabs(window, cx);
        }
    }

    fn show_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(table) = self.active_table() {
            let page = table.page.to_string();
            table.page_input.update(cx, |input, cx| {
                if input.value() != page {
                    input.set_value(page, window, cx);
                }
            });
        }
    }

    /// The name of the grid that a layout is stored with.
    fn grid_name(&self, id: i64) -> Option<(i64, String)> {
        let session = self.session.as_ref()?;
        let table = &session.tables.get(&id)?.table;
        let database = match session.database_key() {
            "" => "none",
            name => name,
        };
        let schema = table.schema.as_deref().unwrap_or("none");
        let name = format!("db-{database}.schema-{schema}.table-{}", table.name);
        Some((session.connection.id?, name))
    }

    /// How the columns were left, now or the last time.
    fn saved_layout(&self, id: i64, cx: &App) -> Vec<Layout> {
        let table = self.session.as_ref().and_then(|s| s.tables.get(&id));
        if let Some(table) = table.filter(|table| table.ready) {
            let grid = table.grid.read(cx);
            let columns = grid.columns.iter().map(|column| Layout {
                name: grid.sheet.columns[column.index].name.clone(),
                width: column.width,
                hidden: column.hidden,
            });
            return columns.collect();
        }
        let Some((connection, name)) = self.grid_name(id) else {
            return vec![];
        };
        let saved = State::get(cx).database.grid_layout(connection, &name);
        let saved = saved.unwrap_or_else(|error| {
            tracing::warn!("The layout of a table could not be read: {error}");
            None
        });
        let columns = saved.as_ref().and_then(Json::as_array);
        let column = |column: &Json| {
            Some(Layout {
                name: column["field"].as_str()?.into(),
                width: column["width"].as_f64().unwrap_or(0.) as f32,
                hidden: column["visible"] == false,
            })
        };
        columns.into_iter().flatten().filter_map(column).collect()
    }

    fn save_layout(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some((connection, name)) = self.grid_name(id) else {
            return;
        };
        let Some(table) = self.table_mut(id) else {
            return;
        };
        let grid = table.grid.read(cx);
        let columns = grid.columns.iter().map(|column| {
            json!({
                "field": grid.sheet.columns[column.index].name,
                "width": column.width.round() as i64,
                "visible": !column.hidden,
            })
        });
        let layout = columns.collect();
        let saved = State::get(cx)
            .database
            .save_grid_layout(connection, &name, &layout);
        self.check(saved, window, cx);
    }

    fn reset_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_grid(window, cx, |grid, window, cx| {
            grid.columns.sort_by_key(|column| column.index);
            for column in &mut grid.columns {
                column.hidden = false;
                column.width = 0.;
            }
            grid.fit_new(window);
            cx.emit(GridEvent::Layout);
            cx.notify();
        });
    }

    /// Does something that reads the rows again, after asking if edits would
    /// be lost.
    fn discarding(
        &mut self,
        doing: &str,
        run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(table) = self.active_table() else {
            return;
        };
        if table.applying {
            return;
        }
        let pending = table.pending(cx);
        if pending == 0 {
            run(self, window, cx);
            return;
        }
        let message = format!(
            "{doing} will discard {} to {}. Are you sure?",
            plural(pending, "pending change"),
            table.table.name
        );
        self.confirm("Confirmation", message, "I'm Sure", run, window, cx);
        cx.notify();
    }

    /// How many edits are not saved, in all tabs.
    pub(crate) fn pending_edits(&self, cx: &App) -> usize {
        let tables = self
            .session
            .iter()
            .flat_map(|session| session.tables.values());
        let queries = self.session.iter().flat_map(|s| s.query_tabs.values());
        let queries: usize = queries.map(|query| query.pending(cx)).sum();
        let structures = self.session.iter().flat_map(|s| s.structures.values());
        let structures: usize = structures.map(|table| table.pending(cx)).sum();
        let builders = self.session.iter().flat_map(|s| s.builders.values());
        let builders = builders.filter(|builder| builder.touched).count();
        let tables: usize = tables.map(|table| table.pending(cx)).sum();
        tables + queries + structures + builders
    }

    /// Asks before leaving the open database, if edits would be lost.
    pub(crate) fn leaving(
        &mut self,
        run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let message = match (self.pending_edits(cx), self.open_transactions()) {
            (0, 0) => return run(self, window, cx),
            (0, open) => format!(
                "This will roll back {}. Are you sure?",
                plural(open, "active transaction")
            ),
            (pending, 0) => format!(
                "This will discard {}. Are you sure?",
                plural(pending, "pending change")
            ),
            (pending, open) => format!(
                "This will discard {} and roll back {}. Are you sure?",
                plural(pending, "pending change"),
                plural(open, "active transaction")
            ),
        };
        self.confirm("Confirmation", message, "I'm Sure", run, window, cx);
    }

    pub(crate) fn submit_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let run = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let Some(table) = this.active_table() else {
                return;
            };
            let filter = table.typed_filter(cx);
            this.apply_filter(filter, window, cx);
        };
        self.discarding("Sorting or Filtering", run, window, cx);
    }

    fn apply_filter(&mut self, filter: Filter, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active_id() else {
            return;
        };
        if let Some(table) = self.table_mut(id) {
            table.filter = filter;
            table.page = 1;
            table.count = Count::Unknown;
        }
        self.load_rows(id, false, window, cx);
    }

    /// Filters with conditions that were not typed.
    fn filter_by(
        &mut self,
        conditions: Vec<Condition>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let filter = Filter::Conditions(conditions.clone());
            if let Some(id) = this.active_id() {
                this.show_filter(id, &filter, window, cx);
                this.apply_filter(filter, window, cx);
            }
        };
        self.discarding("Sorting or Filtering", run, window, cx);
    }

    fn toggle_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialect = self
            .session
            .as_ref()
            .and_then(|session| session.driver.dialect());
        let Some(table) = self.active_table_mut() else {
            return;
        };
        if !table.raw && table.raw_input.read(cx).value().is_empty() {
            let filter = table.typed_filter(cx);
            if let Some(dialect) = dialect {
                let text = selisik_db::sql::condition_text(dialect, &filter);
                let input = table.raw_input.clone();
                input.update(cx, |input, cx| input.set_value(text, window, cx));
            }
        }
        table.raw = !table.raw;
        self.focus_filter(window, cx);
        self.submit_filter(window, cx);
    }

    pub(crate) fn focus_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.active_table() else {
            return;
        };
        let input = match (table.raw, table.lines.first()) {
            (false, Some(line)) => &line.input,
            _ => &table.raw_input,
        };
        input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn sort_by(
        &mut self,
        column: usize,
        to: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let Some(id) = this.active_id() else {
                return;
            };
            if let Some(table) = this.table_mut(id) {
                let name = table.grid.read(cx).sheet.columns[column].name.clone();
                table.sort = Some(OrderBy {
                    column: name,
                    direction: to,
                });
                table.page = 1;
            }
            this.load_rows(id, false, window, cx);
        };
        self.discarding("Sorting or Filtering", run, window, cx);
    }

    /// Reads the columns, the rows and the count again.
    pub(crate) fn refresh_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let run = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let Some(id) = this.active_id() else {
                return;
            };
            let counted = this.table_mut(id).map(|table| table.count);
            this.load_rows(id, true, window, cx);
            if !matches!(counted, None | Some(Count::Unknown)) {
                this.count_rows(None, window, cx);
            }
        };
        self.discarding("Refreshing", run, window, cx);
    }

    pub(crate) fn go_to_page(&mut self, page: u64, window: &mut Window, cx: &mut Context<Self>) {
        let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(id) = this.active_id() {
                if let Some(table) = this.table_mut(id) {
                    table.page = page.max(1);
                }
                this.show_page(window, cx);
                this.load_rows(id, false, window, cx);
            }
        };
        self.discarding("Changing the page", run, window, cx);
    }

    /// For the shortcuts, which the grid and inputs have other uses for.
    pub(crate) fn turn_page(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.active_table() else {
            cx.propagate();
            return;
        };
        if table.grid.read(cx).focus.contains_focused(window, cx) {
            cx.propagate();
        } else if forward && table.has_next {
            self.go_to_page(table.page + 1, window, cx);
        } else if !forward && table.page > 1 {
            self.go_to_page(table.page - 1, window, cx);
        }
    }

    pub(crate) fn go_to_last_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let size = State::get(cx)
            .config
            .number("ui.tableTable.pageSize")
            .max(1.) as u64;
        let go = move |this: &mut Self, total: u64, window: &mut Window, cx: &mut Context<Self>| {
            let last = total.div_ceil(size).max(1);
            if this.active_table().is_some_and(|table| table.page != last) {
                this.go_to_page(last, window, cx);
            }
        };
        if !self.can_skip_to_last() {
            return;
        }
        match self.active_table().map(|table| table.count) {
            Some(Count::Known(total)) => go(self, total, window, cx),
            Some(Count::Loading) | None => {}
            _ => self.count_rows(Some(Box::new(go)), window, cx),
        }
    }

    fn can_skip_to_last(&self) -> bool {
        let kind = self.session.as_ref().map(|session| session.connection.kind);
        kind != Some(ConnectionKind::Redis)
    }

    fn count_rows(
        &mut self,
        then: Option<AfterCount>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.active_id() else {
            return;
        };
        let Some(session) = &mut self.session else {
            return;
        };
        let driver = session.driver.clone();
        let Some(table) = session.tables.get_mut(&id) else {
            return;
        };
        table.count = Count::Loading;
        let (name, filter) = (table.table.clone(), table.filter.clone());
        let of = filter.clone();
        cx.notify();
        let work = async move { driver.count(&name, &filter).await };
        let done = move |this: &mut Self,
                         result: selisik_db::Result<u64>,
                         window: &mut Window,
                         cx: &mut Context<Self>| {
            let active = this.active_id() == Some(id);
            // Of another filter by now.
            let Some(table) = this.table_mut(id).filter(|table| table.filter == of) else {
                return;
            };
            match result {
                Ok(total) => {
                    table.count = Count::Known(total);
                    if let Some(then) = then.filter(|_| active) {
                        then(this, total, window, cx);
                    }
                }
                Err(error) => {
                    table.count = Count::Failed;
                    this.check_driver::<()>(Err(error), window, cx);
                }
            }
        };
        self.run_in_session(work, done, window, cx);
    }

    pub(crate) fn add_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.can_insert(cx) {
            self.with_grid(window, cx, |grid, window, cx| {
                grid.focus.focus(window, cx);
                let empty = vec![None; grid.sheet.columns.len()];
                grid.add_rows(vec![empty], cx);
            });
        }
    }

    pub(crate) fn paste_as_new_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_table().is_none() {
            return;
        }
        if self.can_insert(cx) {
            self.with_grid(window, cx, |grid, _, cx| grid.paste_rows(cx));
        } else {
            let text = "Paste as new rows isn't available for read-only tables";
            self.toast(Tone::Danger, text, window, cx);
        }
    }

    /// Saves all pending changes together.
    pub(crate) fn apply_edits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active_id() else {
            return;
        };
        if self.active_table().is_none_or(|table| table.applying) {
            return;
        }
        self.with_grid(window, cx, |grid, window, cx| grid.finish(window, cx));
        let Some(session) = &mut self.session else {
            return;
        };
        let driver = session.driver.clone();
        let Some(table) = session.tables.get_mut(&id) else {
            return;
        };
        let (changes, pending) = {
            let sheet = &table.grid.read(cx).sheet;
            (sheet.changes(&table.table), sheet.pending())
        };
        if pending == 0 {
            return;
        }
        table.applying = true;
        table.error = None;
        // Nothing can be changed until it is known how it went.
        let was_editable = table.grid.update(cx, |grid, cx| {
            cx.notify();
            let before = (grid.editable, grid.insertable);
            (grid.editable, grid.insertable) = (false, false);
            before
        });
        cx.notify();
        let work = async move { driver.apply_changes(&changes, None).await };
        let done = move |this: &mut Self,
                         result: selisik_db::Result<Vec<Rows>>,
                         window: &mut Window,
                         cx: &mut Context<Self>| {
            let Some(table) = this.table_mut(id) else {
                return;
            };
            table.applying = false;
            let grid = table.grid.clone();
            grid.update(cx, |grid, _| {
                (grid.editable, grid.insertable) = was_editable;
            });
            match result {
                Ok(results) => {
                    if grid.read(cx).sheet.needs_reload() {
                        table.count = Count::Unknown;
                        let done = format!("{} successfully applied", plural(pending, "change"));
                        this.toast(Tone::Success, done, window, cx);
                        this.load_rows(id, false, window, cx);
                    } else {
                        grid.update(cx, |grid, cx| {
                            let cells = grid.sheet.saved(&results);
                            grid.show_saved(cells, cx);
                        });
                    }
                }
                Err(error) => {
                    table.error = Some(error.to_string());
                    grid.update(cx, |grid, cx| {
                        grid.sheet.failed = true;
                        cx.notify();
                    });
                    this.check_driver::<()>(Err(error), window, cx);
                }
            }
        };
        self.run_in_session(work, done, window, cx);
    }

    fn discard_edits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(table) = self.active_table_mut().filter(|table| !table.applying) {
            table.error = None;
            self.with_grid(window, cx, |grid, _, cx| grid.discard(cx));
        }
    }

    /// Opens a query that would save the pending changes.
    pub(crate) fn edits_to_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_grid(window, cx, |grid, window, cx| grid.finish(window, cx));
        let (Some(session), Some(table)) = (&self.session, self.active_table()) else {
            return;
        };
        let sheet = &table.grid.read(cx).sheet;
        if sheet.pending() == 0 {
            return;
        }
        let changes = sheet.changes(&table.table);
        let (driver, title) = (session.driver.clone(), format!("SQL: {}", table.table.name));
        let work = async move { driver.changes_sql(&changes).await };
        let done = move |this: &mut Self, result, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(Some(sql)) = this.check_driver(result, window, cx) {
                this.open_query(title, sql, window, cx);
            }
        };
        self.run_in_session(work, done, window, cx);
    }

    fn grid_event(
        &mut self,
        grid: &Entity<Grid>,
        event: &GridEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = &mut self.session else {
            return;
        };
        let found = session.tables.iter().find(|(_, table)| table.grid == *grid);
        let Some(id) = found.map(|(id, _)| *id) else {
            return;
        };
        match event {
            GridEvent::Menu(target, position) => {
                let items = self.grid_menu(*target, cx);
                if !items.is_empty() {
                    self.open_context_menu(*position, items, cx);
                }
            }
            GridEvent::Sort(column) => {
                let to = match grid.read(cx).sort {
                    Some((same, Direction::Asc)) if same == *column => Direction::Desc,
                    _ => Direction::Asc,
                };
                self.sort_by(*column, to, window, cx);
            }
            GridEvent::Selected => self.show_foreign_rows(window, cx),
            GridEvent::Edited => {
                let pending = grid.read(cx).sheet.pending() > 0;
                if let Some(tab) = session.tabs.list.iter_mut().find(|tab| tab.id == id) {
                    tab.unsaved_changes = pending;
                }
                if let Some(table) = session.tables.get_mut(&id) {
                    table.error = None;
                }
            }
            GridEvent::Layout => self.save_layout(id, window, cx),
            GridEvent::OpenKey(row, column) => {
                let table = &session.tables[&id];
                let name = &grid.read(cx).sheet.columns[*column].name;
                if let Some(key) = table.keys_of(name).first().copied().cloned() {
                    self.open_key(&key, *row, window, cx);
                }
            }
            GridEvent::Problem(text) => self.toast(Tone::Danger, text.clone(), window, cx),
        }
        cx.notify();
    }

    /// Opens the row a foreign key points to.
    fn open_key(
        &mut self,
        key: &ForeignKey,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(table) = self.active_table() else {
            return;
        };
        let sheet = &table.grid.read(cx).sheet;
        let Some(conditions) = key_conditions(key, sheet, row) else {
            return;
        };
        let session = self.session.as_ref().expect("has a table");
        let found = session.tree.tables.iter().find(|table| {
            let schema = key.to.schema.is_none() || key.to.schema == table.schema;
            schema && table.name == key.to.name
        });
        let Some(target) = found.cloned() else {
            let text = format!(
                "Table link: unable to find destination table '{}'",
                key.to.name
            );
            self.toast(Tone::Danger, text, window, cx);
            return;
        };
        if !State::get(cx).settings().secondary_sidebar_open {
            toggle_sidebar(false, cx);
        }
        let values = conditions.iter().flat_map(|condition| &condition.values);
        let scope = filter::values_text(&values.cloned().collect::<Vec<_>>());
        let tab = Tab {
            schema: target.schema.clone(),
            entity: Some(target.name.clone()),
            entity_kind: Some(crate::tabs::table_kind_id(target.kind).into()),
            title_scope: Some(scope),
            filters: filter::to_json(&Filter::Conditions(conditions.clone())),
            ..Tab::new(TabKind::Table, target.name.clone())
        };
        self.open_tab(tab, false, window, cx);
        // It may be open already, with another filter.
        if self.active_table().is_some() {
            self.filter_by(conditions, window, cx);
        } else if let Some(tabs) = self.session.as_mut().map(|session| &mut session.tabs)
            && let Some(tab) = tabs.list.get_mut(tabs.active)
        {
            tab.filters = filter::to_json(&Filter::Conditions(conditions));
        }
    }

    /// The ways to copy the selected cells.
    pub(crate) fn copy_items(&self, cx: &App) -> Vec<Item> {
        let (Some(session), Some(grid)) = (&self.session, self.active_grid()) else {
            return vec![];
        };
        let grid = grid.read(cx);
        let (_, columns) = grid.selection();
        let copy =
            |label: &'static str, format| on_grid(label, move |grid, _, cx| grid.copy(format, cx));
        let names: Vec<_> = columns
            .iter()
            .map(|column| grid.sheet.columns[*column].name.clone())
            .collect();
        let sql = session.driver.dialect();
        let mut copies = vec![
            copy("Copy", Format::Plain).shortcut(keys("general.copySelection", cx)),
            on_grid("Copy Column Name", move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(names.join("\t")));
            }),
            copy("Copy as TSV for Excel", Format::Tsv),
            copy("Copy as JSON", Format::Json),
            copy("Copy as Markdown", Format::Markdown),
            Item::new("Copy as SQL", |this, _, cx| {
                let table = this.active_table().map(|table| table.table.clone());
                let table = table.unwrap_or_else(|| TableRef::new(None, "mytable"));
                this.cells_as_sql(table, cx);
            })
            .disabled(sql.is_none()),
        ];
        if columns.len() == 1 {
            copies.push(copy("Copy for IN statement", Format::List).disabled(sql.is_none()));
        }
        copies
    }

    /// The ways to resize all columns.
    pub(crate) fn width_items(&self, column: usize, cx: &App) -> Vec<Item> {
        let Some(grid) = self.active_grid() else {
            return vec![];
        };
        let width = grid.read(cx).width_of(column);
        let all = |label: &'static str, width: f32| {
            on_grid(label, move |grid, _, cx| grid.resize_all(width, cx))
        };
        let fit = on_grid("Resize all columns to fit content", |grid, window, cx| {
            let max = grid.widths.max;
            grid.fit(None, max, window, cx);
            cx.emit(GridEvent::Layout);
        });
        vec![
            all("Resize all columns to match", width),
            fit,
            all("Resize all columns to fixed width", 200.),
        ]
    }

    fn grid_menu(&self, target: Target, cx: &App) -> Vec<Item> {
        let (Some(session), Some(table)) = (&self.session, self.active_table()) else {
            return vec![];
        };
        let add = Item::new("Add row", |this, window, cx| this.add_row(window, cx))
            .shortcut(keys("general.addRow", cx))
            .disabled(!self.can_insert(cx));
        if target == Target::Empty {
            return vec![add];
        }
        let grid = table.grid.read(cx);
        let (rows, columns) = grid.selection();
        let Some((row, column)) = grid.active() else {
            return vec![add];
        };
        let editable = grid.editable;
        let info = &grid.sheet.columns[column];
        let value = &grid.sheet.rows[row].values[column];
        let can_null = columns
            .iter()
            .any(|column| rows.iter().any(|row| grid.can_edit(*row, *column)));
        let set_null = on_grid("Set as NULL", |grid, _, cx| grid.set_null(cx))
            .shortcut(keys("tableTable.nullSelection", cx))
            .disabled(!can_null);
        let view_json = Item::new("View as JSON", |_, _, cx| {
            if !State::get(cx).settings().secondary_sidebar_open {
                toggle_sidebar(false, cx);
            }
        })
        .icon(icons::DATA_OBJECT);

        let copies = self.copy_items(cx);

        let which = |verb: &str| match (rows.len(), rows.first(), rows.last()) {
            (1, ..) => format!("{verb} row"),
            (count, Some(first), Some(last)) if last - first + 1 == count => {
                let (first, last) = (grid.first_row + first + 1, grid.first_row + last + 1);
                format!("{verb} rows {first} - {last}")
            }
            (count, ..) => format!("{verb} {count} selected rows"),
        };
        let only_new = rows.iter().all(|row| grid.is_new(*row));
        let row_items = [
            add,
            on_grid(which("Clone"), |grid, _, cx| grid.clone_rows(cx))
                .shortcut(keys("general.cloneSelection", cx))
                .disabled(!self.can_insert(cx)),
            on_grid(which("Delete"), |grid, _, cx| grid.delete_rows(cx))
                .shortcut(keys("general.deleteSelection", cx))
                .disabled(!editable && !(only_new && self.can_insert(cx))),
        ];
        let widths = self.width_items(column, cx);
        let choose = Item::new("Open Column Filter", |this, window, cx| {
            this.ask_columns(window, cx);
        });

        let mut items = Vec::new();
        match target {
            Target::Cell => {
                let verb = if grid.can_edit(row, column) {
                    "Edit"
                } else {
                    "View"
                };
                items.extend([
                    view_json,
                    Item::separator(),
                    Item::new(format!("{verb} in modal"), |this, window, cx| {
                        this.open_value_editor(window, cx);
                    })
                    .shortcut(keys("tableTable.openEditorModal", cx)),
                    set_null,
                    Item::separator(),
                    self.quick_filter(column, value, cx),
                ]);
                items.extend(copies);
                items.extend([
                    Item::separator(),
                    on_grid("Paste", |grid, _, cx| grid.paste(cx))
                        .shortcut(keys("general.pasteSelection", cx))
                        .disabled(!editable),
                    Item::new("Paste as new rows", |this, window, cx| {
                        this.paste_as_new_rows(window, cx);
                    })
                    .shortcut(keys("tableTable.pasteAsNewRows", cx))
                    .disabled(!self.can_insert(cx)),
                    Item::separator(),
                ]);
                items.extend(row_items);
                for key in table.keys_of(&info.name) {
                    let label = format!("Go to {} ({})", key.to.name, key.to_columns.join(", "));
                    let key = key.clone();
                    items.push(
                        Item::new(label, move |this, window, cx| {
                            this.open_key(&key, row, window, cx);
                        })
                        .disabled(value.is_null()),
                    );
                }
            }
            Target::Row => {
                items.extend([view_json, Item::separator(), set_null, Item::separator()]);
                items.extend(copies);
                items.push(Item::separator());
                items.extend(row_items);
            }
            Target::Column => {
                let sort = |label: &'static str, to: Direction| {
                    Item::new(label, move |this, window, cx| {
                        this.sort_by(column, to, window, cx);
                    })
                    .disabled(!can_sort(session.connection.kind, &info.data_type))
                };
                let mut hide = format!("Hide {}", info.name);
                if hide.chars().count() > 33 {
                    hide = hide.chars().take(30).collect::<String>() + "...";
                }
                items.extend([set_null, Item::separator()]);
                items.extend(copies);
                items.extend([
                    Item::separator(),
                    sort("Sort ascending", Direction::Asc),
                    sort("Sort descending", Direction::Desc),
                    Item::separator(),
                ]);
                items.extend(widths);
                items.extend([
                    Item::separator(),
                    on_grid(hide, move |grid, _, cx| grid.hide(column, true, cx)),
                    Item::new("Reset layout", |this, window, cx| {
                        this.reset_layout(window, cx);
                    }),
                    choose,
                ]);
            }
            Target::Corner => {
                items.extend([set_null, Item::separator()]);
                items.extend(copies);
                items.push(Item::separator());
                items.extend(widths.into_iter().skip(1));
                items.push(choose);
            }
            Target::Empty => {}
        }
        items
    }

    fn quick_filter(&self, column: usize, value: &Value, cx: &App) -> Item {
        let (Some(session), Some(table)) = (&self.session, self.active_table()) else {
            return Item::separator();
        };
        let grid = table.grid.read(cx);
        let name = &grid.sheet.columns[column].name;
        let text = cell::text(value);
        let shown: String = match text.chars().count() {
            0..=20 => text.clone(),
            _ => text.chars().take(17).collect::<String>() + "...",
        };
        let shown = shown.replace('\n', " ");
        let item = |sign: &str, operator: Operator, values: Vec<Value>, shown: &str| {
            let condition = Condition {
                column: name.clone(),
                operator,
                values,
                or: false,
            };
            Item::new(
                format!("{name} {sign} {shown}"),
                move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    this.filter_by(vec![condition.clone()], window, cx);
                },
            )
        };
        let one = |sign, operator| item(sign, operator, vec![value.clone()], &shown);
        let (rows, _) = grid.selection();
        let mut several = Vec::new();
        for row in rows {
            let value = &grid.sheet.rows[row].values[column];
            if !value.is_null() && !several.contains(value) {
                several.push(value.clone());
            }
        }
        let list = match several.len() {
            1 => format!("({shown})"),
            count => format!("({count} values)"),
        };
        let items = vec![
            one("=", Operator::Equal),
            one("!=", Operator::NotEqual),
            one("<", Operator::Less),
            one("<=", Operator::LessOrEqual),
            one(">", Operator::Greater),
            one(">=", Operator::GreaterOrEqual),
            item("in", Operator::In, several.clone(), &list),
            item("not in", Operator::NotIn, several, &list),
            item(
                "like",
                Operator::Like,
                vec![format!("%{text}%").into()],
                &format!("%{shown}%"),
            ),
        ];
        // Redis has no conditions, and bytes cannot be written in the builder.
        let off = value.is_null()
            || matches!(value, Value::Bytes(_))
            || session.driver.dialect().is_none();
        Item::submenu("Quick Filter", items)
            .icon(icons::FILTER_ALT)
            .disabled(off)
    }

    fn ask_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.active_table() else {
            return;
        };
        let grid = table.grid.read(cx);
        let columns = grid.columns.iter().map(|column| ColumnChoice {
            index: column.index,
            name: grid.sheet.columns[column.index].name.clone(),
            data_type: grid.sheet.columns[column.index].data_type.clone(),
            shown: !column.hidden,
        });
        let columns = columns.collect();
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        cx.observe(&filter, |_, _, cx| cx.notify()).detach();
        self.open_dialog(Dialog::Columns(ColumnsForm { filter, columns }), window, cx);
    }

    pub(crate) fn apply_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Columns(form)) = &self.dialog else {
            return;
        };
        if !form.columns.iter().any(|column| column.shown) {
            return;
        }
        let hidden = form.columns.iter().filter(|column| !column.shown);
        let hidden: Vec<_> = hidden.map(|column| column.index).collect();
        self.close_dialog(window, cx);
        self.with_grid(window, cx, |grid, _, cx| grid.set_hidden(&hidden, cx));
    }

    pub(crate) fn render_columns_form(
        &self,
        form: &ColumnsForm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = Hsla::from(theme(cx).palette.gray.solid(10));
        let term = form.filter.read(cx).value().trim().to_lowercase();
        let all = form.columns.iter().all(|column| column.shown);
        let everything = term.is_empty().then(|| {
            checkbox("column-all", "All", all, cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(Dialog::Columns(form)) = &mut this.dialog {
                        for column in &mut form.columns {
                            column.shown = !all;
                        }
                    }
                    cx.notify();
                }))
                .seen()
        });
        let found = form
            .columns
            .iter()
            .enumerate()
            .filter(|(_, column)| column.name.to_lowercase().contains(&term));
        let rows = found.map(|(place, column)| {
            let toggle = checkbox(
                ("column-choice", place),
                column.name.clone(),
                column.shown,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(Dialog::Columns(form)) = &mut this.dialog {
                    let column = &mut form.columns[place];
                    column.shown = !column.shown;
                }
                cx.notify();
            }))
            .seen();
            div()
                .flex()
                .items_center()
                .justify_between()
                .h(z(28.))
                .child(toggle)
                .child(
                    div()
                        .text_size(r(0.8))
                        .text_color(muted)
                        .child(column.data_type.clone()),
                )
        });
        let rows: Vec<_> = rows.collect();
        let none = rows.is_empty();
        div()
            .flex()
            .flex_col()
            .gap(r(0.4))
            .child(text_field("dialog-input", &form.filter, None, window, cx))
            .children(everything)
            .child(
                div()
                    .id("column-choices")
                    .max_h(r(22.))
                    .overflow_y_scroll()
                    .children(rows)
                    .when(none, |this| this.child("No matching results")),
            )
            .into_any_element()
    }

    pub(crate) fn render_table(
        &self,
        table: &TableTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.render_table_toolbar(table, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .child(table.grid.clone()),
            )
            .into_any_element()
    }

    fn render_table_toolbar(
        &self,
        table: &TableTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme(cx);
        let muted = Hsla::from(theme.palette.gray.solid(10));
        let grid = table.grid.read(cx);
        let (editable, pending) = (grid.editable, grid.sheet.pending());
        let hidden = grid.columns.iter().filter(|column| column.hidden).count();
        let read_only = self
            .session
            .as_ref()
            .is_some_and(|session| session.driver.read_only());
        let with_keys = |name: &str, action: &str, cx: &App| match keys(action, cx) {
            Some(keys) => format!("{name} ({keys})"),
            None => name.into(),
        };
        let refresh = toolbar_button(
            "table-refresh",
            icon(icons::REFRESH),
            "Refresh table",
            with_keys("Refresh table", "general.refresh", cx),
            cx,
        )
        .on_click(cx.listener(|this, _, window, cx| this.refresh_table(window, cx)))
        .seen();
        let can_insert = self.can_insert(cx);
        let hint = match read_only {
            true => "Read Only Mode is enabled for this connection. Cannot add rows.".into(),
            false => with_keys("Add row", "general.addRow", cx),
        };
        let add = toolbar_button("table-add-row", icon(icons::ADD), "Add row", hint, cx)
            .when(!can_insert, |this| this.opacity(0.4).cursor_default())
            .on_click(cx.listener(|this, _, window, cx| this.add_row(window, cx)))
            .seen();
        let can_delete = editable && grid.has_selection();
        let delete = toolbar_button(
            "table-delete-row",
            icon(icons::REMOVE),
            "Delete row",
            "Delete selected rows",
            cx,
        )
        .when(!can_delete, |this| this.opacity(0.4).cursor_default())
        .on_click(cx.listener(move |this, _, window, cx| {
            if can_delete {
                this.with_grid(window, cx, |grid, _, cx| grid.delete_rows(cx));
            }
        }))
        .seen();
        let hidden_columns = (hidden > 0).then(|| {
            let hint = format!("{} hidden", plural(hidden, "column"));
            toolbar_button(
                "table-hidden-columns",
                icon(icons::VISIBILITY_OFF),
                "Hidden columns",
                hint,
                cx,
            )
            .on_click(cx.listener(|this, _, window, cx| this.ask_columns(window, cx)))
            .seen()
        });
        let show_notice = table.ready && !table.applying && !editable;
        let notice = show_notice.then(|| {
            let why = match read_only {
                true => "Read Only Mode is enabled for this connection. Editing is disabled.",
                false => {
                    "Tables without a primary key column only support inserts. \
                     Editing of existing records is disabled."
                }
            };
            div()
                .id("table-not-editable")
                .aria_label("Editing Disabled")
                .flex()
                .flex_none()
                .items_center()
                .gap(r(0.25))
                .px(r(0.4))
                .text_color(muted)
                .child(icon(icons::INFO).text_size(z(15.)))
                .child("Editing Disabled")
                .tooltip(tooltip(why))
                .seen()
        });
        let edits = (pending > 0).then(|| {
            let reset = tool(button("table-reset", "Discard", ButtonKind::Flat, cx))
                .on_click(cx.listener(|this, _, window, cx| this.discard_edits(window, cx)))
                .seen();
            let label = if table.applying { "Applying" } else { "Apply" };
            let apply = tool(button("table-apply", label, ButtonKind::Primary, cx))
                .rounded_r_none()
                .gap(r(0.3))
                .child(primary_badge(pending.to_string(), cx))
                .on_click(cx.listener(|this, _, window, cx| this.apply_edits(window, cx)))
                .seen();
            let more = tool(button("table-apply-menu", "", ButtonKind::Primary, cx))
                .rounded_l_none()
                .px(z(2.))
                .border_l_1()
                .child(icon(icons::ARROW_DROP_DOWN).text_size(z(16.)));
            let sql = self
                .session
                .as_ref()
                .is_some_and(|session| session.driver.dialect().is_some());
            let items = move |_: &Self, _: &mut Window, cx: &mut Context<Self>| {
                vec![
                    Item::new("Apply", |this, window, cx| this.apply_edits(window, cx))
                        .shortcut(keys("general.save", cx)),
                    Item::new("Copy to SQL", |this, window, cx| {
                        this.edits_to_sql(window, cx);
                    })
                    .shortcut(keys("general.openInSqlEditor", cx))
                    .disabled(!sql),
                ]
            };
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(r(0.25))
                .child(reset)
                .child(div().flex().child(apply).child(self.with_menu(
                    "table-apply-menu",
                    more,
                    items,
                    cx,
                )))
        });
        let structure =
            toolbar_text_button("table-structure", icon(icons::VIEW_COLUMN), "Structure", cx)
                .tooltip(tooltip("Columns, indexes and relations"))
                .on_click(cx.listener(|this, _, window, cx| this.open_structure(window, cx)))
                .seen();
        let filtered = !filter::is_empty(&table.filter);
        let is_table = table.is_table;
        let more = toolbar_button("table-more", icon(icons::MORE_HORIZ), "More", "More", cx);
        let items = move |this: &Self, _: &mut Window, _: &mut Context<Self>| {
            let sql = this
                .session
                .as_ref()
                .is_some_and(|session| session.driver.dialect().is_some());
            let hide = match hidden {
                0 => "Hide columns".to_string(),
                count => format!("Hide columns ({count})"),
            };
            vec![
                Item::new("Export whole table", |this, window, cx| {
                    this.export_active(false, window, cx);
                })
                .disabled(!sql),
                Item::new("Export filtered view", |this, window, cx| {
                    this.export_active(true, window, cx);
                })
                .disabled(!sql || !filtered),
                Item::new("Import From File", |this, window, cx| {
                    this.import_active(window, cx);
                })
                .disabled(!sql || !is_table),
                Item::separator(),
                Item::new(hide, |this, window, cx| this.ask_columns(window, cx)),
                Item::new("Copy view to SQL", |this, window, cx| {
                    this.view_to_sql(window, cx);
                })
                .disabled(!sql),
            ]
        };
        let line = Hsla::from(theme.palette.gray.alpha(5));
        div()
            .flex_none()
            .child(
                div()
                    .id("table-toolbar")
                    .flex()
                    .items_center()
                    .gap(z(2.))
                    .h(z(40.))
                    .px(z(8.))
                    // In a narrow window.
                    .overflow_x_scroll()
                    .text_size(r(0.9))
                    .border_b_1()
                    .border_color(line)
                    .child(self.render_pages(table, cx))
                    .child(toolbar_line(cx))
                    .child(refresh)
                    .child(add)
                    .child(delete)
                    .children(hidden_columns)
                    .children(notice)
                    .children(edits.map(|edits| {
                        div()
                            .flex()
                            .items_center()
                            .gap(z(4.))
                            .child(toolbar_line(cx))
                            .child(edits)
                    }))
                    .child(div().flex_1())
                    .child(structure)
                    .child(self.with_menu("table-more", more, items, cx)),
            )
            .child(
                div()
                    .flex()
                    .px(z(8.))
                    .py(z(4.))
                    .text_size(r(0.9))
                    .border_b_1()
                    .border_color(line)
                    .child(self.render_filter(table, window, cx)),
            )
            .into_any_element()
    }

    fn open_structure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs().and_then(|tabs| tabs.current()) else {
            return;
        };
        let tab = Tab {
            schema: tab.schema.clone(),
            entity: tab.entity.clone(),
            entity_kind: tab.entity_kind.clone(),
            ..Tab::new(TabKind::TableProperties, tab.title.clone())
        };
        self.open_tab(tab, false, window, cx);
    }

    /// Opens a query that reads what the tab shows.
    /// What the tab shows, as the tree knows it.
    fn active_entity(&self) -> Option<(Table, Filter)> {
        let session = self.session.as_ref()?;
        let shown = self.active_table()?;
        let mut tables = session.tree.tables.iter();
        let known = tables.find(|table| table.table_ref() == shown.table);
        let table = known
            .map(|table| (**table).clone())
            .unwrap_or_else(|| Table {
                schema: shown.table.schema.clone(),
                name: shown.table.name.clone(),
                kind: match shown.is_table {
                    true => TableKind::Table,
                    false => TableKind::View,
                },
                partitioned: false,
                is_partition: false,
            });
        Some((table, shown.filter.clone()))
    }

    fn export_active(&mut self, filtered: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((table, filter)) = self.active_entity() {
            let filter = if filtered { filter } else { Filter::default() };
            self.export_table(&table, filter, window, cx);
        }
    }

    fn import_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((table, _)) = self.active_entity() {
            self.open_import(&table, window, cx);
        }
    }

    fn view_to_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(session), Some(table)) = (&self.session, self.active_table()) else {
            return;
        };
        let size = State::get(cx)
            .config
            .number("ui.tableTable.pageSize")
            .max(1.) as u64;
        let query = TableQuery {
            table: table.table.clone(),
            columns: vec![],
            filter: table.filter.clone(),
            order: table.sort.iter().cloned().collect(),
            limit: Some(size),
            offset: Some((table.page - 1) * size),
        };
        let title = format!("SQL: {}", table.table.name);
        let sql = session.driver.select_sql(&query);
        if let Some(sql) = self.check_driver(sql, window, cx) {
            self.open_query(title, sql, window, cx);
        }
    }

    fn render_filter(
        &self,
        table: &TableTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = Hsla::from(theme(cx).palette.gray.solid(10));
        let sql = self
            .session
            .as_ref()
            .is_some_and(|session| session.driver.dialect().is_some());
        let toggle = sql.then(|| {
            let (glyph, label) = match table.raw {
                true => (outlined_icon(icons::FILTER_ALT), "Filter builder"),
                false => (icon(icons::CODE), "Write SQL"),
            };
            toolbar_text_button("filter-type", glyph, label, cx)
                .aria_label("Toggle Filter Type")
                .tooltip(tooltip(match table.raw {
                    true => "Choose columns and values instead of writing SQL",
                    false => "Write the condition as SQL",
                }))
                .on_click(cx.listener(|this, _, window, cx| this.toggle_filter(window, cx)))
                .seen()
        });
        let submit = tool(button(
            "filter-submit",
            "Apply filter",
            ButtonKind::Flat,
            cx,
        ))
        .on_click(cx.listener(|this, _, window, cx| this.submit_filter(window, cx)))
        .seen();
        let row = || {
            div()
                .flex()
                .items_center()
                .gap(z(6.))
                .w_full()
                .min_h(z(32.))
        };
        if table.raw {
            let clear = icon_button("filter-clear", icons::CANCEL, "Clear", 14., cx)
                .on_click(cx.listener(|this, _, window, cx| {
                    if let Some(table) = this.active_table() {
                        let input = table.raw_input.clone();
                        input.update(cx, |input, cx| input.set_value("", window, cx));
                    }
                }))
                .seen();
            let empty = table.raw_input.read(cx).value().is_empty();
            let focused = table.raw_input.read(cx).focus_handle(cx).is_focused(window);
            let field = field_frame(focused, cx)
                .id("filter-text")
                .when(sql, |this| {
                    this.child(
                        div()
                            .flex_none()
                            .pl(r(0.6))
                            .font_family(crate::home::MONO)
                            .text_size(r(0.85))
                            .text_color(muted)
                            .child("WHERE"),
                    )
                })
                .child(bare_input(&table.raw_input).font_family(crate::home::MONO))
                .when(!empty, |this| this.child(clear))
                .seen();
            return row()
                .flex_1()
                .min_w(px(0.))
                .child(div().flex_1().min_w(px(0.)).child(field))
                .child(submit)
                .children(toggle)
                .into_any_element();
        }
        let ilike = self
            .session
            .as_ref()
            .is_some_and(|session| session.driver.features().ilike);
        let lines = table.lines.iter().enumerate().map(|(index, line)| {
            let columns = move |this: &Self, _: &mut Window, cx: &mut Context<Self>| {
                let Some(table) = this.active_table() else {
                    return vec![];
                };
                let columns = &table.grid.read(cx).sheet.columns;
                let item = |column: &Column| {
                    let name = column.name.clone();
                    Item::new(
                        name.clone(),
                        move |this: &mut Self, _: &mut Window, _: &mut Context<Self>| {
                            this.change_line(index, |line| line.column = name.clone());
                        },
                    )
                };
                columns.iter().map(item).collect()
            };
            let operators = move |_: &Self, _: &mut Window, _: &mut Context<Self>| {
                let known = OPERATORS.iter().filter(|(operator, ..)| {
                    ilike || !matches!(operator, Operator::Ilike | Operator::NotIlike)
                });
                let item = |(operator, _, label): &(Operator, &str, &'static str)| {
                    let operator = *operator;
                    Item::new(
                        *label,
                        move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                            this.change_line(index, |line| line.operator = operator);
                            this.update_line(index, window, cx);
                        },
                    )
                };
                known.map(item).collect()
            };
            let joined = (index > 0).then(|| {
                let label = if line.or { "OR" } else { "AND" };
                small(button(("filter-join", index), label, ButtonKind::Flat, cx))
                    .w(z(42.))
                    .px(px(0.))
                    .tooltip(tooltip("Toggle Filter AND / OR"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change_line(index, |line| line.or = !line.or);
                        cx.notify();
                    }))
                    .seen()
            });
            let start = match index {
                0 => div().w(z(46.)).flex_none().text_color(muted).child("Where"),
                _ => div().w(z(46.)).flex_none().children(joined),
            };
            let remove = icon_button(
                ("filter-remove", index),
                icons::REMOVE,
                "Remove filter",
                17.,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(table) = this.active_table_mut() {
                    table.lines.remove(index);
                }
                cx.notify();
            }))
            .seen();
            let null = filter::is_null_check(line.operator);
            let value = text_field(("filter-value", index), &line.input, None, window, cx);
            row()
                .child(start)
                .child(div().flex_none().w(r(14.)).child(self.select(
                    format!("filter-column-{index}"),
                    line.column.clone(),
                    columns,
                    cx,
                )))
                .child(div().flex_none().w(r(11.)).child(self.select(
                    format!("filter-operator-{index}"),
                    filter::label(line.operator),
                    operators,
                    cx,
                )))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .when(null, |this| this.opacity(0.4))
                        .child(value),
                )
                .when(table.lines.len() > 1, |this| this.child(remove))
        });
        let lines: Vec<_> = lines.collect();
        let add = toolbar_button(
            "filter-add",
            icon(icons::ADD),
            "Add filter",
            "Add filter",
            cx,
        )
        .on_click(cx.listener(|this, _, window, cx| this.add_line(window, cx)))
        .seen();
        let lines = div()
            .id("filter-lines")
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .max_h(z(180.))
            .overflow_y_scroll()
            .children(lines);
        div()
            .flex()
            .flex_1()
            .min_w(px(0.))
            .items_start()
            .gap(z(6.))
            .child(lines)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(z(6.))
                    .h(z(32.))
                    .child(add)
                    .child(submit)
                    .children(toggle),
            )
            .into_any_element()
    }

    fn change_line(&mut self, index: usize, change: impl FnOnce(&mut Line)) {
        if let Some(line) = self
            .active_table_mut()
            .and_then(|table| table.lines.get_mut(index))
        {
            change(line);
        }
    }

    /// Whether the value can be typed depends on the operator.
    fn update_line(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let line = self.active_table().and_then(|table| table.lines.get(index));
        if let Some(line) = line {
            let null = filter::is_null_check(line.operator);
            let placeholder = match filter::is_list(line.operator) {
                true => "Enter values separated by comma, eg: foo,bar",
                false => "Enter Value",
            };
            line.input.clone().update(cx, |input, cx| {
                input.set_readonly(null, cx);
                let shown = if null { "" } else { placeholder };
                input.set_placeholder(shown, window, cx);
            });
        }
        cx.notify();
    }

    fn add_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(last) = self.active_table().and_then(|table| table.lines.last()) else {
            return;
        };
        let text = last.input.read(cx).value();
        let same = Condition {
            column: last.column.clone(),
            operator: last.operator,
            values: vec![Value::from(text.as_ref())],
            or: last.or,
        };
        let line = Line {
            exact: None,
            ..self.filter_line(&same, window, cx)
        };
        if let Some(table) = self.active_table_mut() {
            table.lines.push(line);
            let index = table.lines.len() - 1;
            self.update_line(index, window, cx);
        }
    }

    /// The page of a table, and how many rows it has.
    fn render_pages(&self, table: &TableTab, cx: &mut Context<Self>) -> AnyElement {
        let (count, hint): (String, String) = match table.count {
            Count::Unknown => (
                "Count rows".into(),
                "Click to fetch total record count".into(),
            ),
            Count::Loading => ("loading...".into(), "Counting rows".into()),
            Count::Known(count) => (
                format!("~{} rows", grouped(count)),
                format!(
                    "Approximately {} Records (click to refresh)",
                    grouped(count)
                ),
            ),
            Count::Failed => ("error".into(), "Click to fetch total record count".into()),
        };
        let count = tool(button("status-count", count, ButtonKind::Plain, cx))
            .tooltip(tooltip(hint))
            .on_click(cx.listener(|this, _, window, cx| this.count_rows(None, window, cx)))
            .seen();
        let (page, back, next) = (table.page, table.page > 1, table.has_next);
        // Always there, so that nothing moves while turning pages.
        let step = |id: &'static str, glyph: char, name: &'static str, on: bool, cx: &App| {
            toolbar_button(id, icon(glyph), name, name, cx)
                .w(z(24.))
                .when(!on, |this| this.opacity(0.35).cursor_default())
        };
        let last = next && self.can_skip_to_last();
        div()
            .flex()
            .flex_none()
            .items_center()
            .child(
                step("page-first", icons::FIRST_PAGE, "First Page", back, cx)
                    .when(back, |this| {
                        this.on_click(cx.listener(|this, _, window, cx| {
                            this.go_to_page(1, window, cx);
                        }))
                    })
                    .seen(),
            )
            .child(
                step(
                    "page-previous",
                    icons::NAVIGATE_BEFORE,
                    "Previous Page",
                    back,
                    cx,
                )
                .when(back, |this| {
                    this.on_click(cx.listener(move |this, _, window, cx| {
                        this.go_to_page(page - 1, window, cx);
                    }))
                })
                .seen(),
            )
            .child(div().ml(z(4.)).child("Page"))
            .child(
                field_frame(false, cx)
                    .id("page-number")
                    .w(z(44.))
                    .h(z(24.))
                    .mx(z(6.))
                    .overflow_hidden()
                    .child(
                        bare_input(&table.page_input)
                            .h(z(22.))
                            .px(z(4.))
                            .py(px(0.))
                            .text_align(TextAlign::Center),
                    )
                    .seen(),
            )
            .child(
                step("page-next", icons::NAVIGATE_NEXT, "Next Page", next, cx)
                    .when(next, |this| {
                        this.on_click(cx.listener(move |this, _, window, cx| {
                            this.go_to_page(page + 1, window, cx);
                        }))
                    })
                    .seen(),
            )
            .child(
                step("page-last", icons::LAST_PAGE, "Last Page", last, cx)
                    .when(last, |this| {
                        this.on_click(cx.listener(|this, _, window, cx| {
                            this.go_to_last_page(window, cx);
                        }))
                    })
                    .seen(),
            )
            .child(count)
            .into_any_element()
    }

    /// What the status bar shows for a table.
    pub(crate) fn render_table_status(
        &self,
        table: &TableTab,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let hover = Hsla::from(theme(cx).palette.gray.alpha(4));
        let updated = table.updated.map(|at| {
            let ago = match at.elapsed().as_secs() {
                0..10 => "just now".into(),
                seconds => crate::text::time_ago(seconds as i64),
            };
            let text = format!("Updated {ago}");
            div()
                .id("status-updated")
                .role(Role::Button)
                .aria_label(text.clone())
                .flex()
                .flex_none()
                .items_center()
                .h_full()
                .px(z(8.))
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .child(text)
                .tooltip(tooltip("Click to refresh"))
                .on_click(cx.listener(|this, _, window, cx| this.refresh_table(window, cx)))
                .seen()
        });
        let error = table.error.clone().map(|error| {
            let line = error.replace('\n', " ");
            div()
                .id("status-error")
                .aria_label(line.clone())
                .flex()
                .items_center()
                .min_w(px(0.))
                .gap(r(0.5))
                .px(z(8.))
                .child(icon(icons::ERROR_OUTLINE).text_size(z(16.)))
                .child(div().min_w(px(0.)).truncate().child(line))
                .tooltip(tooltip(error))
                .seen()
        });
        error.into_iter().chain(updated).collect()
    }

    /// Whether the last read or save of the active table failed, or if it has
    /// changes that are not saved. The status bar has a color for each.
    pub(crate) fn table_state(&self, cx: &App) -> (bool, bool) {
        if let Some(query) = self.active_query() {
            return (query.error.is_some(), query.pending(cx) > 0);
        }
        if let Some(structure) = self.active_structure() {
            return structure.state(cx);
        }
        if let Some(builder) = self.active_builder() {
            return builder.state();
        }
        let table = self.active_table();
        let failed = table.is_some_and(|table| table.error.is_some());
        (failed, table.is_some_and(|table| table.pending(cx) > 0))
    }

    /// Reads tables again that were waiting for a connection that is gone.
    pub(crate) fn resume_tables(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let mut again = Vec::new();
        for (id, table) in &mut session.tables {
            if table.applying {
                table.applying = false;
                table.error = Some("The connection was lost while saving".into());
                let editable = !session.driver.read_only();
                table.grid.update(cx, |grid, _| {
                    grid.insertable = editable;
                    grid.editable = editable && !grid.sheet.keys.is_empty();
                });
            }
            if table.count == Count::Loading {
                table.count = Count::Unknown;
            }
            let unread = table.error.is_some() && table.pending(cx) == 0;
            if table.grid.read(cx).loading || unread {
                again.push(*id);
            }
        }
        for id in again {
            self.load_rows(id, false, window, cx);
        }
    }
}

/// A menu entry that works on the active grid.
fn on_grid(
    label: impl Into<SharedString>,
    run: impl Fn(&mut Grid, &mut Window, &mut Context<Grid>) + 'static,
) -> Item {
    Item::new(label, move |this, window, cx| {
        this.with_grid(window, cx, |grid, window, cx| run(grid, window, cx));
    })
}

/// Adds columns the catalog does not know, such as some of a view.
fn with_fields(mut columns: Vec<Column>, fields: &[Field]) -> Vec<Column> {
    for field in fields {
        if !columns.iter().any(|column| column.name == field.name) {
            columns.push(Column {
                name: field.name.clone(),
                data_type: field.data_type.clone().unwrap_or_default(),
                binary: field.binary,
                generated: true,
                ..Column::default()
            });
        }
    }
    columns
}

/// Puts the values of a result in the order of the columns.
fn in_order(columns: &[Column], fields: &[Field], rows: Vec<Vec<Value>>) -> Vec<Vec<Value>> {
    let places: Vec<_> = columns
        .iter()
        .map(|column| fields.iter().position(|field| field.name == column.name))
        .collect();
    let row = |mut row: Vec<Value>| {
        let take = |place: &Option<usize>| match place {
            Some(place) => row
                .get_mut(*place)
                .map_or(Value::Null, |value| std::mem::replace(value, Value::Null)),
            None => Value::Null,
        };
        places.iter().map(take).collect()
    };
    rows.into_iter().map(row).collect()
}

/// The columns and rows of a result, for a sheet.
pub(crate) fn plain_columns(columns: Vec<Column>, rows: Rows) -> (Vec<Column>, Vec<Vec<Value>>) {
    let columns = with_fields(columns, &rows.fields);
    let rows = in_order(&columns, &rows.fields, rows.rows);
    (columns, rows)
}

/// A number with commas between the thousands.
pub(crate) fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// The conditions that find the row a foreign key points to. `None` if the
/// key is not set.
pub(crate) fn key_conditions(
    key: &ForeignKey,
    sheet: &Sheet,
    row: usize,
) -> Option<Vec<Condition>> {
    let pairs = key.from_columns.iter().zip(&key.to_columns);
    let conditions = pairs.map(|(from, to)| {
        let index = sheet
            .columns
            .iter()
            .position(|column| column.name == *from)?;
        let value = sheet.rows.get(row)?.values.get(index)?;
        (!value.is_null()).then(|| Condition {
            column: to.clone(),
            operator: Operator::Equal,
            values: vec![value.clone()],
            or: false,
        })
    });
    let conditions: Option<Vec<_>> = conditions.collect();
    conditions.filter(|conditions| !conditions.is_empty())
}

/// The columns as the grid shows them, in the order they were left.
pub(crate) fn grid_columns(
    columns: &[Column],
    primary: &[usize],
    foreign: &[ForeignKey],
    kind: ConnectionKind,
    layout: &[Layout],
) -> Vec<GridColumn> {
    let mut shown: Vec<_> = columns
        .iter()
        .enumerate()
        .map(|(index, column)| {
            let is_primary = primary.contains(&index);
            let keys = foreign
                .iter()
                .filter(|key| key.from_columns.contains(&column.name));
            let keys: Vec<_> = keys.collect();
            let mut tooltip = format!("{} {}", column.name, column.data_type);
            if column.generated {
                tooltip.insert_str(0, "[Generated] ");
            }
            if !keys.is_empty() {
                let targets = keys
                    .iter()
                    .map(|key| format!("{}({})", key.to.name, key.to_columns.join(", ")));
                tooltip += " -> ";
                tooltip += &targets.collect::<Vec<_>>().join(", or ");
            } else if is_primary {
                tooltip += " [Primary Key]";
            }
            let comment = column.comment.as_deref().filter(|text| !text.is_empty());
            if let Some(comment) = comment {
                tooltip += "\n";
                tooltip += comment;
            }
            let saved = layout.iter().find(|saved| saved.name == column.name);
            GridColumn {
                index,
                width: saved.map_or(0., |saved| saved.width),
                hidden: saved.is_some_and(|saved| saved.hidden),
                right: cell::is_numeric(&column.data_type) || cell::is_date(&column.data_type),
                mark: match (is_primary, keys.is_empty(), column.generated) {
                    (true, ..) => Mark::Primary,
                    (_, false, _) => Mark::Foreign,
                    (_, _, true) => Mark::Generated,
                    _ => Mark::None,
                },
                sortable: can_sort(kind, &column.data_type),
                tooltip,
                link: (!keys.is_empty()).then(|| {
                    let names = keys.iter().map(|key| key.to.name.as_str());
                    names.collect::<Vec<_>>().join(", or ")
                }),
            }
        })
        .collect();
    // New columns come last.
    shown.sort_by_key(|column| {
        let name = &columns[column.index].name;
        let place = layout.iter().position(|saved| saved.name == *name);
        place.unwrap_or(layout.len() + column.index)
    });
    // There would be nothing to click on.
    if shown.iter().all(|column| column.hidden) {
        for column in &mut shown {
            column.hidden = false;
        }
    }
    shown
}

pub(crate) struct ColumnChoice {
    index: usize,
    name: String,
    data_type: String,
    shown: bool,
}

/// Which columns the grid shows.
pub(crate) struct ColumnsForm {
    pub filter: Entity<InputState>,
    columns: Vec<ColumnChoice>,
}

impl ColumnsForm {
    pub fn is_valid(&self) -> bool {
        self.columns.iter().any(|column| column.shown)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Column, ConnectionKind, ForeignKey, Layout, Sheet, Value, grid_columns, grouped,
        key_conditions,
    };

    fn column(name: &str, data_type: &str) -> Column {
        Column {
            name: name.into(),
            data_type: data_type.into(),
            ..Column::default()
        }
    }

    fn key(from: &[&str], to: &[&str]) -> ForeignKey {
        let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        ForeignKey {
            name: "key".into(),
            from: "orders".into(),
            from_columns: names(from),
            to: "customers".into(),
            to_columns: names(to),
            on_update: None,
            on_delete: None,
        }
    }

    #[test]
    fn describes_columns() {
        let columns = [
            column("id", "int"),
            column("customer", "int"),
            column("note", "json"),
        ];
        let layout = [
            Layout {
                name: "note".into(),
                width: 240.,
                hidden: true,
            },
            Layout {
                name: "gone".into(),
                width: 10.,
                hidden: false,
            },
        ];
        let kind = ConnectionKind::Postgres;
        let shown = grid_columns(
            &columns,
            &[0],
            &[key(&["customer"], &["id"])],
            kind,
            &layout,
        );
        let order: Vec<_> = shown.iter().map(|column| column.index).collect();
        assert_eq!(order, [2, 0, 1]);
        assert!(shown[0].hidden && !shown[0].sortable && shown[0].width == 240.);
        assert_eq!(shown[1].tooltip, "id int [Primary Key]");
        assert_eq!(shown[2].tooltip, "customer int -> customers(id)");
        assert_eq!(shown[2].link.as_deref(), Some("customers"));
        // Not all of them can be hidden.
        let shown = grid_columns(&columns[2..], &[], &[], kind, &layout);
        assert!(!shown[0].hidden);
    }

    #[test]
    fn follows_keys() {
        let rows = vec![vec![1.into(), 7.into()], vec![2.into(), Value::Null]];
        let columns = vec![column("id", "int"), column("customer", "int")];
        let sheet = Sheet::new(columns, vec![0], rows);
        let found = key_conditions(&key(&["customer"], &["id"]), &sheet, 0).unwrap();
        assert_eq!(
            (found[0].column.as_str(), &found[0].values),
            ("id", &vec![7.into()])
        );
        assert_eq!(
            key_conditions(&key(&["customer"], &["id"]), &sheet, 1),
            None
        );
        let both = key(&["id", "customer"], &["a", "b"]);
        assert_eq!(key_conditions(&both, &sheet, 0).unwrap().len(), 2);
    }

    #[test]
    fn groups_digits() {
        let numbers = [0, 999, 1000, 1_234_567].map(grouped);
        assert_eq!(numbers, ["0", "999", "1,000", "1,234,567"]);
    }
}
