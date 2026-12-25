//! The sidebar of a connection: its databases, tables, views and routines.

use crate::overlay::{Dialog, Item};
use crate::tabs::{table_icon, table_kind_id};
use crate::{State, Workspace};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::ConnectionKind;
use selisik_core::library::EntityName;
use selisik_core::settings::SortOrder;
use selisik_core::tab::TabKind;
use selisik_db::{Column, Element as Kind, Routine, RoutineKind, Table, TableKind, TableRef};
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Group {
    Tables,
    Views,
    Routines,
}

impl Group {
    fn of(entity: &Entity) -> Self {
        match entity {
            Entity::Table(table) if table.kind == TableKind::Table => Self::Tables,
            Entity::Table(_) => Self::Views,
            _ => Self::Routines,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Tables => "Tables",
            Self::Views => "Views",
            Self::Routines => "Routines",
        }
    }
}

/// What a line of the tree stands for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Entity {
    Schema(String),
    /// The tables, views or routines of a schema.
    Group(Group, String),
    Table(Rc<Table>),
    Routine(Rc<Routine>),
    /// A column or a parameter.
    Column(String),
}

impl Entity {
    pub fn name(&self) -> &str {
        match self {
            Self::Schema(name) | Self::Column(name) => name,
            Self::Group(group, _) => group.name(),
            Self::Table(table) => &table.name,
            Self::Routine(routine) => &routine.name,
        }
    }

    /// What it is for `DROP` and the like.
    pub fn element(&self) -> Option<Kind> {
        match self {
            Self::Schema(_) => Some(Kind::Schema),
            Self::Table(table) => Some(match table.kind {
                TableKind::Table => Kind::Table,
                TableKind::View => Kind::View,
                TableKind::MaterializedView => Kind::MaterializedView,
            }),
            Self::Group(..) | Self::Routine(_) | Self::Column(_) => None,
        }
    }

    pub fn table_ref(&self) -> TableRef {
        match self {
            Self::Table(table) => table.table_ref(),
            _ => TableRef::new(None, self.name()),
        }
    }

    fn stored(&self) -> Option<EntityName> {
        let (schema, kind) = match self {
            Self::Table(table) => (&table.schema, table_kind_id(table.kind)),
            Self::Routine(routine) => (&routine.schema, "routine"),
            Self::Schema(_) | Self::Group(..) | Self::Column(_) => return None,
        };
        Some(EntityName {
            schema: schema.clone(),
            name: self.name().into(),
            kind: kind.into(),
        })
    }

    /// Different for each line, except for columns.
    fn key(&self) -> String {
        match self {
            Self::Schema(name) => format!("schema {name}"),
            Self::Group(group, schema) => format!("group {schema} {}", group.name()),
            Self::Routine(routine) => {
                let schema = routine.schema.as_deref().unwrap_or_default();
                format!("routine {schema}.{} {}", routine.name, routine.id)
            }
            Self::Table(table) => {
                let schema = table.schema.as_deref().unwrap_or_default();
                format!("table {schema}.{}", table.name)
            }
            Self::Column(name) => name.clone(),
        }
    }
}

/// A line as it is drawn.
#[derive(Clone, Debug)]
struct Row {
    entity: Entity,
    key: String,
    level: usize,
    expanded: bool,
    pinned: bool,
    /// The type of a column or a parameter, or how much is in a group.
    data_type: Option<String>,
    /// A line that says something, such as that there are no columns.
    note: bool,
}

pub(crate) struct Tree {
    pub tables: Vec<Rc<Table>>,
    pub routines: Vec<Rc<Routine>>,
    pub loading: bool,
    pub pins: Vec<EntityName>,
    pub hidden: Vec<EntityName>,
    pub hidden_schemas: Vec<String>,
    filter: gpui_kit::Entity<InputState>,
    /// Tables, views, routines.
    shown_kinds: [bool; 3],
    grouped: bool,
    expanded: HashSet<String>,
    /// Groups are open unless they are in here.
    closed: HashSet<String>,
    /// Whether the default schema was expanded already.
    started: bool,
    columns: HashMap<String, Vec<Column>>,
    selected: Option<String>,
    rows: Rc<Vec<Row>>,
    pin_rows: Vec<Row>,
    shown: usize,
    scroll: UniformListScrollHandle,
}

impl Tree {
    /// `grouped` puts tables, views and routines in groups.
    pub fn new(grouped: bool, window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.tree_changed(cx);
            }
        })
        .detach();
        Self {
            tables: vec![],
            routines: vec![],
            loading: false,
            pins: vec![],
            hidden: vec![],
            hidden_schemas: vec![],
            filter,
            shown_kinds: [true; 3],
            grouped,
            expanded: HashSet::new(),
            closed: HashSet::new(),
            started: false,
            columns: HashMap::new(),
            selected: None,
            rows: Rc::new(vec![]),
            pin_rows: vec![],
            shown: 0,
            scroll: UniformListScrollHandle::new(),
        }
    }

    /// Forgets everything of the database that was open.
    pub fn clear(&mut self) {
        self.tables.clear();
        self.routines.clear();
        self.columns.clear();
        self.expanded.clear();
        self.started = false;
        self.selected = None;
    }

    pub fn set_entities(
        &mut self,
        tables: Vec<Table>,
        routines: Vec<Routine>,
        default_schema: Option<&str>,
    ) {
        self.tables = tables.into_iter().map(Rc::new).collect();
        self.routines = routines.into_iter().map(Rc::new).collect();
        if !self.started {
            self.started = true;
            let schema = default_schema.map(|name| Entity::Schema(name.into()).key());
            self.expanded.extend(schema);
        }
    }

    fn find(&self, name: &EntityName) -> Option<Entity> {
        if name.kind == "routine" {
            let same = |r: &&Rc<Routine>| r.name == name.name && r.schema == name.schema;
            return self
                .routines
                .iter()
                .find(same)
                .cloned()
                .map(Entity::Routine);
        }
        let same = |t: &&Rc<Table>| t.name == name.name && t.schema == name.schema;
        self.tables.iter().find(same).cloned().map(Entity::Table)
    }

    fn matches(&self, entity: &Entity, filter: &str) -> bool {
        let shown = match entity {
            Entity::Table(table) if table.kind == TableKind::Table => self.shown_kinds[0],
            Entity::Table(_) => self.shown_kinds[1],
            _ => self.shown_kinds[2],
        };
        shown && entity.name().to_lowercase().contains(filter)
    }

    /// Works out which lines there are.
    fn rebuild(&mut self, cx: &App) {
        let filter = self.filter.read(cx).value().trim().to_lowercase();
        let mut schemas: Vec<_> = self.tables.iter().map(|table| &table.schema).collect();
        schemas.sort();
        schemas.dedup();
        let folders = schemas.len() > 1;

        // `public` first, as in the Electron app.
        let mut groups: BTreeMap<(bool, String), Vec<Entity>> = BTreeMap::new();
        let tables = self.tables.iter().cloned().map(Entity::Table);
        let routines = self.routines.iter().cloned().map(Entity::Routine);
        self.shown = 0;
        for entity in tables.chain(routines) {
            let hidden = entity
                .stored()
                .is_some_and(|name| self.hidden.contains(&name));
            if hidden || !self.matches(&entity, &filter) {
                continue;
            }
            let schema = match &entity {
                Entity::Table(table) => table.schema.clone(),
                Entity::Routine(routine) => routine.schema.clone(),
                _ => None,
            };
            let schema = schema.filter(|_| folders).unwrap_or_default();
            if self.hidden_schemas.contains(&schema) {
                continue;
            }
            self.shown += 1;
            let group = groups.entry((schema != "public", schema)).or_default();
            group.push(entity);
        }

        let mut rows = Vec::new();
        for ((_, schema), entities) in groups {
            if folders {
                let entity = Entity::Schema(schema.clone());
                let key = entity.key();
                // A search looks everywhere.
                let expanded = self.expanded.contains(&key) || !filter.is_empty();
                rows.push(Row {
                    entity,
                    key,
                    level: 0,
                    expanded,
                    pinned: false,
                    data_type: None,
                    note: false,
                });
                if !expanded {
                    continue;
                }
            }
            let level = folders as usize;
            if !self.grouped {
                for entity in entities {
                    self.push_rows(entity, level, &mut rows);
                }
                continue;
            }
            let mut parts: BTreeMap<Group, Vec<Entity>> = BTreeMap::new();
            for entity in entities {
                parts.entry(Group::of(&entity)).or_default().push(entity);
            }
            for (group, entities) in parts {
                let entity = Entity::Group(group, schema.clone());
                let key = entity.key();
                let expanded = !self.closed.contains(&key) || !filter.is_empty();
                rows.push(Row {
                    entity,
                    key,
                    level,
                    expanded,
                    pinned: false,
                    data_type: Some(entities.len().to_string()),
                    note: false,
                });
                if expanded {
                    for entity in entities {
                        self.push_rows(entity, level + 1, &mut rows);
                    }
                }
            }
        }
        self.rows = Rc::new(rows);

        let pins: Vec<_> = self.pins.iter().filter_map(|pin| self.find(pin)).collect();
        let mut rows = Vec::new();
        for entity in pins {
            self.push_rows(entity, 0, &mut rows);
        }
        self.pin_rows = rows;
    }

    fn push_rows(&self, entity: Entity, level: usize, rows: &mut Vec<Row>) {
        let key = entity.key();
        let expanded = self.expanded.contains(&key);
        let pinned = entity
            .stored()
            .is_some_and(|name| self.pins.contains(&name));
        let details: Vec<(String, Option<String>)> = match &entity {
            _ if !expanded => vec![],
            Entity::Table(_) => match self.columns.get(&key) {
                Some(columns) if columns.is_empty() => vec![("No Columns".into(), None)],
                Some(columns) => columns
                    .iter()
                    .map(|column| (column.name.clone(), Some(column.data_type.clone())))
                    .collect(),
                None => vec![("Loading columns...".into(), None)],
            },
            Entity::Routine(routine) => routine_details(routine),
            _ => vec![],
        };
        rows.push(Row {
            entity,
            key: key.clone(),
            level,
            expanded,
            pinned,
            data_type: None,
            note: false,
        });
        rows.extend(details.into_iter().map(|(name, data_type)| Row {
            note: data_type.is_none(),
            entity: Entity::Column(name),
            key: key.clone(),
            level: level + 1,
            expanded: false,
            pinned: false,
            data_type,
        }));
    }
}

fn routine_details(routine: &Routine) -> Vec<(String, Option<String>)> {
    let sized = |data_type: &str, length: Option<u64>| match length {
        Some(length) => format!("{data_type}({length})"),
        None => data_type.into(),
    };
    let params = routine.params.iter().flatten();
    let mut details: Vec<_> = params
        .map(|param| {
            (
                param.name.clone(),
                Some(sized(&param.data_type, param.length)),
            )
        })
        .collect();
    if let Some(data_type) = &routine.return_type {
        details.push((
            "RETURN".into(),
            Some(sized(data_type, routine.return_length)),
        ));
    }
    details
}

impl Workspace {
    fn tree_mut(&mut self) -> Option<&mut Tree> {
        self.session.as_mut().map(|session| &mut session.tree)
    }

    pub(crate) fn tree_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(tree) = self.tree_mut() {
            tree.rebuild(cx);
        }
        cx.notify();
    }

    fn toggle_row(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tree) = self.tree_mut() else {
            return;
        };
        if let Entity::Group(..) = row.entity {
            if !tree.closed.remove(&row.key) {
                tree.closed.insert(row.key.clone());
            }
            return self.tree_changed(cx);
        }
        if !tree.expanded.remove(&row.key) {
            tree.expanded.insert(row.key.clone());
            if let Entity::Table(table) = &row.entity {
                self.load_columns(table.clone(), window, cx);
            }
        }
        self.tree_changed(cx);
    }

    fn load_columns(&mut self, table: Rc<Table>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        let driver = session.driver.clone();
        let name = table.table_ref();
        let key = Entity::Table(table).key();
        let work = async move { driver.list_columns(Some(&name)).await };
        let done = move |this: &mut Self, result, window: &mut Window, cx: &mut Context<Self>| {
            let columns = this.check_driver(result, window, cx).unwrap_or_default();
            if let Some(tree) = this.tree_mut() {
                tree.columns.insert(key, columns);
            }
            this.tree_changed(cx);
        };
        self.run_in_session(work, done, window, cx);
    }

    /// Reads the columns that are visible again, after a change.
    pub(crate) fn load_expanded_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tree) = self.tree_mut() else {
            return;
        };
        let tables = tree.tables.iter().filter(|table| {
            let key = Entity::Table((*table).clone()).key();
            tree.expanded.contains(&key)
        });
        let tables: Vec<_> = tables.cloned().collect();
        tree.columns.clear();
        for table in tables {
            self.load_columns(table, window, cx);
        }
    }

    /// Opens all schemas, or closes everything. Tables stay closed, because
    /// their columns would all have to be read.
    fn expand_all(&mut self, cx: &mut Context<Self>) {
        if let Some(tree) = self.tree_mut() {
            if tree.collapses() {
                tree.expanded.clear();
            } else {
                let schemas = tree.tables.iter().filter_map(|table| table.schema.clone());
                let keys: Vec<_> = schemas.map(|name| Entity::Schema(name).key()).collect();
                tree.expanded.extend(keys);
            }
        }
        self.tree_changed(cx);
    }

    fn toggle_pin(&mut self, entity: &Entity, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(name), Some(session)) = (entity.stored(), &mut self.session) else {
            return;
        };
        let pins = &mut session.tree.pins;
        match pins.iter().position(|pin| *pin == name) {
            Some(index) => {
                pins.remove(index);
            }
            None => pins.push(name),
        }
        self.save_pins(window, cx);
    }

    fn save_pins(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        if let Some(id) = session.connection.id {
            let database = &State::get(cx).database;
            let pins = &session.tree.pins;
            let result = database.set_pinned_entities(id, session.database_key(), pins);
            self.check(result, window, cx);
        }
        self.tree_changed(cx);
    }

    fn sort_pins(&mut self, order: SortOrder, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tree) = self.tree_mut() {
            tree.pins.sort_by_key(|pin| pin.name.to_lowercase());
            if order == SortOrder::Desc {
                tree.pins.reverse();
            }
        }
        self.save_pins(window, cx);
    }

    fn move_pin(
        &mut self,
        from: &Entity,
        to: &Entity,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(from), Some(to), Some(tree)) = (from.stored(), to.stored(), self.tree_mut())
        else {
            return;
        };
        let place = |pins: &[EntityName], name| pins.iter().position(|pin| *pin == name);
        if let (Some(from), Some(to)) = (place(&tree.pins, from), place(&tree.pins, to)) {
            let pin = tree.pins.remove(from);
            tree.pins.insert(to, pin);
            self.save_pins(window, cx);
        }
    }

    pub(crate) fn set_hidden(
        &mut self,
        entity: &Entity,
        hide: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = &mut self.session else {
            return;
        };
        let tree = &mut session.tree;
        let mut result = Ok(());
        let database = &State::get(cx).database;
        let (id, key) = (
            session.connection.id,
            session.database.clone().unwrap_or_default(),
        );
        match (entity, entity.stored()) {
            (Entity::Schema(name), _) => {
                tree.hidden_schemas.retain(|schema| schema != name);
                if hide {
                    tree.hidden_schemas.push(name.clone());
                }
                if let Some(id) = id {
                    result = database.hide_schema(id, &key, name, hide);
                }
            }
            (_, Some(name)) => {
                tree.hidden.retain(|other| *other != name);
                if let Some(id) = id {
                    result = database.hide_entity(id, &key, &name, hide);
                }
                if hide {
                    tree.hidden.push(name);
                }
            }
            _ => {}
        }
        self.check(result, window, cx);
        self.tree_changed(cx);
    }

    /// The list in the dialog of hidden items.
    pub(crate) fn render_hidden(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(tree) = self.session.as_ref().map(|session| &session.tree) else {
            return div().into_any_element();
        };
        let schemas = tree.hidden_schemas.iter().cloned().map(Entity::Schema);
        let entities = tree.hidden.iter().map(|name| {
            // One that is gone can still be shown again.
            tree.find(name).unwrap_or_else(|| {
                let kind = match name.kind.as_str() {
                    "view" => TableKind::View,
                    "materialized-view" => TableKind::MaterializedView,
                    _ => TableKind::Table,
                };
                Entity::Table(Rc::new(Table {
                    schema: name.schema.clone(),
                    name: name.name.clone(),
                    kind,
                    partitioned: false,
                    is_partition: false,
                }))
            })
        });
        let hidden: Vec<_> = schemas.chain(entities).collect();
        let none = hidden.is_empty();
        let rows = hidden.into_iter().enumerate().map(|(index, entity)| {
            let line = div()
                .flex()
                .items_center()
                .gap(r(0.4))
                .py(r(0.2))
                .child(entity_icon(&entity, cx))
                .child(div().flex_1().truncate().child(entity.name().to_string()));
            let show = small(button(("unhide", index), "Unhide", ButtonKind::Flat, cx));
            line.child(
                show.on_click(cx.listener(move |this, _, window, cx| {
                    this.set_hidden(&entity, false, window, cx);
                }))
                .seen(),
            )
        });
        div()
            .id("hidden-list")
            .min_h(r(6.))
            .max_h(r(24.))
            .overflow_y_scroll()
            .children(rows)
            .when(none, |this| this.child("No hidden entities"))
            .into_any_element()
    }

    pub(crate) fn render_tree(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(session) = &self.session else {
            return vec![];
        };
        let theme = theme(cx);
        let gray = &theme.palette.gray;
        let tree = &session.tree;
        let mut parts = vec![self.render_tree_heading(cx)];
        if !session.single_database() {
            parts.push(self.render_databases(cx));
        }

        let routines = session.driver.features().routines;
        let filtered = !tree.shown_kinds.iter().all(|shown| *shown);
        let filter_menu = {
            let name = match filtered {
                true => "Filter active",
                false => "No filters",
            };
            let button = icon_frame("entity-filter", name, 14., cx)
                .child(outlined_icon(icons::FILTER_ALT).text_size(z(14.)))
                .when(filtered, |this| {
                    this.text_color(Hsla::from(theme.palette.primary.solid(9)))
                });
            let choices = move |this: &Self, _: &mut Window, _: &mut Context<Self>| {
                let shown = this
                    .session
                    .as_ref()
                    .map_or([true; 3], |session| session.tree.shown_kinds);
                let item = |(index, name): (usize, &'static str)| {
                    Item::new(
                        name,
                        move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                            if let Some(tree) = this.tree_mut() {
                                tree.shown_kinds[index] = !tree.shown_kinds[index];
                            }
                            this.tree_changed(cx);
                        },
                    )
                    .checked(shown[index])
                };
                let names = ["Tables", "Views", "Routines"];
                let count = if routines { 3 } else { 2 };
                names
                    .into_iter()
                    .enumerate()
                    .take(count)
                    .map(item)
                    .collect()
            };
            self.with_menu("entity-filter", button, choices, cx)
        };
        let has_text = !tree.filter.read(cx).value().is_empty();
        let clear = has_text.then(|| {
            icon_button("entity-filter-clear", icons::CANCEL, "Clear", 14., cx)
                .on_click(cx.listener(|this, _, window, cx| {
                    if let Some(tree) = this.tree_mut() {
                        tree.filter
                            .update(cx, |filter, cx| filter.set_value("", window, cx));
                    }
                    this.tree_changed(cx);
                }))
                .seen()
        });
        let end = div()
            .flex()
            .items_center()
            .pr(r(0.2))
            .children(clear)
            .child(filter_menu);
        parts.push(
            div()
                .flex_none()
                .px(r(0.7))
                .pb(r(0.6))
                .child(text_field(
                    "entity-filter-text",
                    &tree.filter,
                    Some(end.into_any_element()),
                    window,
                    cx,
                ))
                .into_any_element(),
        );
        if tree.loading {
            let color = Hsla::from(theme.palette.primary.solid(9));
            let bar = div().h(z(3.)).bg(color).with_animation(
                "loading",
                Animation::new(std::time::Duration::from_secs(1)).repeat(),
                |bar, progress| bar.ml(relative(progress * 0.7)).w(relative(0.3)),
            );
            parts.push(
                div()
                    .flex_none()
                    .overflow_hidden()
                    .child(bar)
                    .into_any_element(),
            );
        }
        if !tree.pin_rows.is_empty() {
            parts.push(self.render_pins(cx));
        }
        if tree.tables.is_empty() && tree.routines.is_empty() {
            let text = match (&session.database, tree.loading) {
                (_, true) => "Loading tables...".to_string(),
                (Some(_), _) if session.single_database() => {
                    "There are no entities in this database".into()
                }
                (Some(name), _) => format!("There are no entities in the {name} database"),
                (None, _) if session.connection.kind == ConnectionKind::Postgres => {
                    "There are no entities in this database".into()
                }
                (None, _) => {
                    "Please select a database to see tables, views, and other entities".into()
                }
            };
            parts.push(
                div()
                    .id("no-entities")
                    .aria_label(text.clone())
                    .flex_1()
                    .p(r(0.8))
                    .text_size(r(0.85))
                    .text_color(Hsla::from(gray.solid(10)))
                    .child(text)
                    .seen(),
            );
            return parts;
        }
        let rows = tree.rows.clone();
        let list = uniform_list(
            "entities",
            rows.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let rows = rows[range.clone()].iter().zip(range);
                rows.map(|(row, index)| this.render_row(row, "entity", index, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&tree.scroll)
        .size_full()
        .px(r(0.5))
        .pb(r(0.6));
        parts.push(
            div()
                .flex_1()
                .min_h(px(0.))
                .relative()
                .child(list)
                .vertical_scrollbar(&tree.scroll)
                .into_any_element(),
        );
        parts
    }

    fn render_databases(&self, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.as_ref().expect("connected");
        let name = session.database.clone();
        let choices = |this: &Self, _: &mut Window, _: &mut Context<Self>| {
            let Some(session) = &this.session else {
                return vec![];
            };
            let item = |name: &String| {
                let open = session.database.as_ref() == Some(name);
                let name = name.clone();
                Item::new(
                    name.clone(),
                    move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        this.change_database(name.clone(), window, cx);
                    },
                )
                .checked(open)
            };
            session.databases.iter().map(item).collect()
        };
        let label = name.unwrap_or_else(|| "Select a database...".into());
        let refresh = icon_button(
            "refresh-databases",
            icons::REFRESH,
            "Refresh Databases",
            16.,
            cx,
        )
        .on_click(cx.listener(|this, _, window, cx| this.load_databases(window, cx)))
        .seen();
        let can_add =
            !session.driver.read_only() && session.connection.kind != ConnectionKind::Redis;
        let add = can_add.then(|| {
            icon_button("add-database", icons::ADD, "Add Database", 16., cx)
                .on_click(cx.listener(|this, _, window, cx| this.ask_add_database(window, cx)))
                .seen()
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(r(0.2))
            .px(r(0.7))
            .pb(r(0.5))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(self.select("databases", label, choices, cx)),
            )
            .child(refresh)
            .children(add)
            .into_any_element()
    }

    fn render_pins(&self, cx: &mut Context<Self>) -> AnyElement {
        let tree = &self.session.as_ref().expect("connected").tree;
        let sort = icon_button("sort-pins", icons::SORT, "Sort", 16., cx);
        let choices = |_: &Self, _: &mut Window, _: &mut Context<Self>| {
            vec![
                Item::heading("Sort by"),
                Item::new("Alphanumeric", |this, window, cx| {
                    this.sort_pins(SortOrder::Asc, window, cx);
                }),
                Item::new("Alphanumeric, descending", |this, window, cx| {
                    this.sort_pins(SortOrder::Desc, window, cx);
                }),
            ]
        };
        let rows: Vec<_> = tree
            .pin_rows
            .iter()
            .enumerate()
            .map(|(index, row)| self.render_row(row, "pin", index, cx))
            .collect();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .max_h(relative(0.4))
            .border_b_1()
            .border_color(Hsla::from(theme(cx).palette.gray.alpha(4)))
            .child(
                heading("Pinned", cx)
                    .child(badge(tree.pins.len().to_string(), cx))
                    .child(div().flex_1())
                    .child(self.with_menu("sort-pins", sort, choices, cx)),
            )
            .child(
                div()
                    .id("pins")
                    .overflow_y_scroll()
                    .pl(r(0.7))
                    .pr(r(0.4))
                    .pb(r(0.4))
                    .children(rows),
            )
            .into_any_element()
    }

    fn render_tree_heading(&self, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.as_ref().expect("connected");
        let tree = &session.tree;
        let total = tree.tables.len() + tree.routines.len();
        let filtered = !tree.filter.read(cx).value().is_empty()
            || !tree.shown_kinds.iter().all(|shown| *shown);
        let count = filtered.then(|| badge(format!("{} / {total}", tree.shown), cx));
        let hidden = tree.hidden.len() + tree.hidden_schemas.len();
        let hidden = (hidden > 0).then(|| {
            let count = if hidden > 99 {
                "99+".into()
            } else {
                hidden.to_string()
            };
            badge("", cx)
                .id("hidden-entities")
                .aria_label("View hidden")
                .flex()
                .items_center()
                .gap(r(0.2))
                .cursor_pointer()
                .child(icon(icons::VISIBILITY_OFF).text_size(z(11.)))
                .child(count)
                .tooltip(tooltip("Right click an entity to hide it. View hidden"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_dialog(Dialog::Hidden, window, cx);
                }))
                .seen()
        });
        let all = tree.collapses();
        let (glyph, name) = match all {
            true => (icons::UNFOLD_LESS, "Collapse All"),
            false => (icons::UNFOLD_MORE, "Expand All"),
        };
        let expand = icon_button("expand-all", glyph, name, 16., cx)
            .on_click(cx.listener(|this, _, _, cx| this.expand_all(cx)))
            .seen();
        let refresh = icon_button("refresh-entities", icons::REFRESH, "Refresh", 16., cx)
            .on_click(cx.listener(|this, _, window, cx| this.load_entities(window, cx)))
            .seen();
        let add = (!session.driver.read_only()).then(|| {
            let redis = session.connection.kind == ConnectionKind::Redis;
            let button = icon_button("add-entity", icons::ADD, "Add", 16., cx)
                .w(z(28.))
                .child(icon(icons::ARROW_DROP_DOWN).text_size(z(12.)));
            let choices = move |_: &Self, _: &mut Window, _: &mut Context<Self>| {
                let reason = redis.then(|| "Creating tables is not supported for Redis".into());
                vec![
                    Item::new("New Table", |this, window, cx| {
                        this.new_tab_of(TabKind::TableBuilder, window, cx);
                    })
                    .off(reason.clone()),
                    Item::new("New Table From File", |this, window, cx| {
                        this.open_tool(TabKind::ImportTable, window, cx);
                    })
                    .off(reason),
                ]
            };
            self.with_menu("add-entity", button, choices, cx)
        });
        heading("", cx)
            .h(z(38.))
            .py(px(0.))
            .child(
                div()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(r(0.93))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(Hsla::from(theme(cx).palette.gray.solid(12)))
                    .child("Database"),
            )
            .children(count)
            .children(hidden)
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(z(2.))
                    .children(add)
                    .child(refresh)
                    .child(expand),
            )
            .into_any_element()
    }

    fn render_row(
        &self,
        row: &Row,
        list: &'static str,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme(cx);
        let gray = &theme.palette.gray;
        let name = row.entity.name().to_string();
        let hover = Hsla::from(gray.alpha(4));
        let group_row = matches!(row.entity, Entity::Group(..));
        let frame = div()
            .id((list, index))
            .aria_label(name.clone())
            .flex()
            .items_center()
            .w_full()
            .h(z(28.))
            .pr(r(0.6))
            .pl(z(4. + row.level as f32 * 16.))
            .rounded(z(6.))
            .text_size(r(0.95))
            .text_color(Hsla::from(theme.sidebar_fg));
        let menu = {
            let entity = row.entity.clone();
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                let items = this.entity_menu(&entity);
                this.open_context_menu(event.position, items, cx);
            })
        };
        if let Entity::Column(_) = &row.entity {
            let muted = Hsla::from(gray.solid(10));
            return frame
                .pl(z(25. + row.level as f32 * 16.))
                .gap(z(8.))
                .when(row.note, |this| this.text_color(muted))
                .when(!row.note, |this| {
                    this.child(icon(icons::VIEW_COLUMN).text_size(z(14.)).text_color(muted))
                })
                .child(div().min_w(px(0.)).truncate().child(name))
                .children(row.data_type.clone().map(|data_type| {
                    div()
                        .flex_none()
                        .max_w(relative(0.5))
                        .truncate()
                        .text_size(r(0.85))
                        .text_color(muted)
                        .child(data_type)
                }))
                .when(!row.note, |this| {
                    this.hover(move |style| style.bg(hover))
                        .on_mouse_down(MouseButton::Right, menu)
                })
                .seen();
        }

        let active = self
            .tabs()
            .and_then(|tabs| tabs.current())
            .is_some_and(|tab| {
                matches!(&row.entity, Entity::Table(table)
                if tab.entity.as_ref() == Some(&table.name) && tab.schema == table.schema)
            });
        let selected = self
            .session
            .as_ref()
            .is_some_and(|session| session.tree.selected.as_ref() == Some(&row.key));
        let opens = match &row.entity {
            Entity::Routine(routine) => !routine_details(routine).is_empty(),
            _ => true,
        };
        let chevron = if row.expanded {
            icons::EXPAND_MORE
        } else {
            icons::KEYBOARD_ARROW_RIGHT
        };
        let toggle = {
            let row = row.clone();
            div()
                .id((list, index * 4 + 1_000_001))
                .aria_label(format!("Expand {name}"))
                .flex()
                .flex_none()
                .items_center()
                .w(z(20.8))
                .h_full()
                .cursor_pointer()
                .when(opens, |this| {
                    this.child(
                        icon(chevron)
                            .text_size(z(18.))
                            .text_color(Hsla::from(gray.solid(10))),
                    )
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.toggle_row(&row, window, cx);
                }))
                .seen()
        };
        let group = SharedString::from(format!("{list}-row-{index}"));
        let schema = group_row || matches!(row.entity, Entity::Schema(_));
        let pin = (!schema).then(|| {
            let entity = row.entity.clone();
            let (path, label) = match row.pinned {
                true => (icons::PIN, "Unpin"),
                false => (icons::PIN_OUTLINE, "Pin"),
            };
            let button = image_button((list, index * 4 + 1_000_002), path, label, 13., cx)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.toggle_pin(&entity, window, cx);
                }))
                .seen();
            div()
                .flex_none()
                .when(!row.pinned, |this| {
                    this.invisible()
                        .group_hover(group.clone(), |style| style.visible())
                })
                .child(button)
        });
        let click = {
            let row = row.clone();
            cx.listener(move |this, event: &ClickEvent, window, cx| {
                if schema {
                    this.toggle_row(&row, window, cx);
                    return;
                }
                if let Some(tree) = this.tree_mut() {
                    tree.selected = Some(row.key.clone());
                }
                if event.click_count() > 1
                    && let Entity::Table(table) = &row.entity
                {
                    this.open_table(table, false, false, window, cx);
                }
                cx.notify();
            })
        };
        let dragged = DraggedPin(row.entity.clone());
        let target = row.entity.clone();
        frame
            .group(group.clone())
            .hover(move |style| style.bg(hover))
            // The open table stands out most.
            .when(active, |this| {
                this.bg(Hsla::from(theme.palette.primary.alpha(5)))
            })
            .when(selected && !active, |this| {
                this.bg(Hsla::from(gray.alpha(5)))
            })
            .child(toggle)
            .child(entity_icon(&row.entity, cx))
            .child(div().min_w(px(0.)).truncate().child(name))
            .children(row.data_type.clone().map(|count| {
                div()
                    .flex_none()
                    .ml(z(8.))
                    .text_size(r(0.85))
                    .text_color(Hsla::from(gray.solid(10)))
                    .child(count)
            }))
            .child(div().flex_1())
            .children(pin)
            .on_click(click)
            .when(!group_row, |this| {
                this.on_mouse_down(MouseButton::Right, menu)
            })
            .when(list == "pin", |this| {
                this.on_drag(dragged, |pin, _, _, cx| cx.new(|_| pin.clone()))
                    .on_drop(cx.listener(move |this, pin: &DraggedPin, window, cx| {
                        this.move_pin(&pin.0, &target, window, cx);
                    }))
            })
            .seen()
    }
}

impl Tree {
    /// Whether the button closes everything, because there is nothing to open.
    fn collapses(&self) -> bool {
        let mut schemas = self
            .rows
            .iter()
            .filter(|row| matches!(row.entity, Entity::Schema(_)));
        schemas.all(|row| row.expanded)
    }
}

/// A pinned item that is being moved.
#[derive(Clone)]
struct DraggedPin(Entity);

impl Render for DraggedPin {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        div()
            .px(r(0.6))
            .rounded(z(4.))
            .bg(Hsla::from(theme.panel_bg))
            .text_color(Hsla::from(theme.panel_fg))
            .child(self.0.name().to_string())
    }
}

/// A row with the name of a list, and space for its buttons.
pub(crate) fn heading(title: &'static str, cx: &App) -> Div {
    let title = (!title.is_empty()).then(|| {
        div()
            .text_size(r(0.93))
            .font_weight(FontWeight::SEMIBOLD)
            .child(title)
    });
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(r(0.4))
        .pl(r(0.9))
        .pr(r(0.6))
        .py(r(0.4))
        .text_color(Hsla::from(theme(cx).palette.gray.solid(12)))
        .children(title)
}

pub(crate) fn entity_icon(entity: &Entity, cx: &App) -> Div {
    let theme = theme(cx);
    let (glyph, color) = match entity {
        Entity::Schema(_) => (icons::SCHEMA, theme.icon_schema_fg),
        Entity::Group(..) => (icons::FOLDER, theme.icon_schema_fg),
        Entity::Table(table) => table_icon(table_kind_id(table.kind), theme),
        Entity::Routine(routine) => {
            let color = match routine.kind {
                RoutineKind::Function => theme.icon_function_fg,
                RoutineKind::Procedure => theme.icon_procedure_fg,
                RoutineKind::Aggregate => theme.icon_aggregate_fg,
                RoutineKind::Window => theme.icon_window_fg,
            };
            (icons::FUNCTIONS, color)
        }
        Entity::Column(_) => (icons::GRID_ON, theme.icon_table_fg),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .w(z(23.))
        .child(icon(glyph).text_size(z(15.)).text_color(Hsla::from(color)))
}
