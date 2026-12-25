//! The structure of a table in a tab: its columns, indexes, relations,
//! triggers and partitions.

use crate::Workspace;
use crate::alter::{self, Alter};
use crate::complete::Names;
use crate::copy::{Format, copy};
use crate::diagram::Scope;
use crate::fields::{FieldColumn, FieldEvent, Fields, Kind, Options};
use crate::overlay::Item;
use crate::table::{grouped, keys};
use crate::tabs::Tabs;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::tab::{Tab, TabKind};
use selisik_db::sql::Dialect;
use selisik_db::{Column, Driver, PrimaryKeyColumn, TableProperties, TableRef, Value};
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Columns,
    Indexes,
    Relations,
    Triggers,
    Partitions,
}

impl Section {
    fn title(self) -> &'static str {
        match self {
            Self::Columns => "Columns",
            Self::Indexes => "Indexes",
            Self::Relations => "Relations",
            Self::Triggers => "Triggers",
            Self::Partitions => "Partitions",
        }
    }

    fn one(self) -> &'static str {
        match self {
            Self::Columns => "Column",
            Self::Indexes => "Index",
            Self::Relations => "Relation",
            Self::Triggers => "Trigger",
            Self::Partitions => "Partition",
        }
    }

    fn empty(self) -> &'static str {
        match self {
            Self::Columns => "No Columns",
            Self::Indexes => "No Indexes",
            Self::Relations => "No Relations",
            Self::Triggers => "No triggers",
            Self::Partitions => "No Partitions",
        }
    }
}

struct Part {
    section: Section,
    fields: Entity<Fields>,
    filter: Entity<InputState>,
    error: Option<String>,
    applying: bool,
    /// Whether rows can be added.
    can_add: bool,
    /// Filters after a pause in typing.
    _later: Option<Task<()>>,
    _events: Vec<Subscription>,
}

pub(crate) struct StructureTab {
    pub table: TableRef,
    kind: String,
    parts: Vec<Part>,
    active: usize,
    loading: bool,
    error: Option<String>,
    columns: Vec<Column>,
    properties: TableProperties,
    length: Option<u64>,
}

struct Loaded {
    columns: Vec<Column>,
    primary: Vec<PrimaryKeyColumn>,
    properties: Option<TableProperties>,
    length: Option<u64>,
}

async fn read(
    driver: Arc<dyn Driver>,
    table: TableRef,
    is_table: bool,
) -> selisik_db::Result<Loaded> {
    let columns = driver.list_columns(Some(&table)).await?;
    if !is_table {
        return Ok(Loaded {
            columns,
            primary: vec![],
            properties: None,
            length: None,
        });
    }
    let primary = driver.primary_keys(&table).await?;
    let properties = match driver.features().properties {
        true => Some(driver.table_properties(&table).await?),
        false => None,
    };
    Ok(Loaded {
        columns,
        primary,
        properties,
        // Only shown, so the rest does not depend on it.
        length: driver.table_length(&table).await.ok(),
    })
}

fn options(find: impl Fn(&[Value]) -> Vec<String> + 'static) -> Options {
    Rc::new(find)
}

fn fixed_options(list: Vec<String>) -> Options {
    options(move |_| list.clone())
}

fn sorted(mut list: Vec<String>) -> Vec<String> {
    list.sort_by_key(|name| name.to_lowercase());
    list.dedup();
    list
}

/// The columns of the list of columns, here and in the table builder.
pub(crate) fn column_fields(dialect: Option<Dialect>, building: bool) -> Vec<FieldColumn> {
    let Some(dialect) = dialect else {
        return vec![
            FieldColumn::new("Name", Kind::Text).wide().read_only(),
            FieldColumn::new("Type", Kind::Text).read_only(),
        ];
    };
    let types = fixed_options(alter::data_types(dialect, building));
    // SQLite can only rename columns.
    let alters = dialect != Dialect::Sqlite;
    let mut columns = vec![
        FieldColumn::new("Name", Kind::Text).wide(),
        FieldColumn::new("Type", Kind::Suggest(types)).when_editable(alters),
        FieldColumn::new("Nullable", Kind::Check).when_editable(alters),
        FieldColumn::new("Default Value", Kind::Nullable)
            .hint("Be sure to 'quote' string values.")
            .when_editable(alters),
    ];
    if dialect == Dialect::Mysql && !building {
        let extra = FieldColumn::new("Extra", Kind::Nullable).hint("eg AUTO_INCREMENT");
        columns.push(extra.read_only());
    }
    if dialect != Dialect::Sqlite {
        columns.push(FieldColumn::new("Comment", Kind::Nullable));
    }
    let primary = FieldColumn::new("Primary", Kind::Check);
    columns.push(if building {
        primary
    } else {
        primary.read_only()
    });
    columns
}

fn optional(text: Option<&String>) -> Value {
    text.map_or(Value::Null, |text| Value::Text(text.clone()))
}

fn column_rows(columns: &[FieldColumn], loaded: &Loaded) -> Vec<Vec<Value>> {
    let rows = loaded.columns.iter().map(|column| {
        let value = |field: &FieldColumn| match field.title {
            "Name" => Value::Text(column.name.clone()),
            "Type" => Value::Text(column.data_type.clone()),
            "Nullable" => Value::Bool(column.nullable),
            "Default Value" => optional(column.default.as_ref()),
            "Extra" => optional(column.extra.as_ref()),
            "Comment" => optional(column.comment.as_ref()),
            "Primary" => {
                let mut keys = loaded.primary.iter();
                Value::Bool(keys.any(|key| key.name == column.name))
            }
            _ => Value::Null,
        };
        columns.iter().map(value).collect()
    });
    rows.collect()
}

fn relation_fields(
    dialect: Dialect,
    names: &Rc<RefCell<Names>>,
    table: &TableRef,
) -> Vec<FieldColumn> {
    let schemas = dialect == Dialect::Postgres;
    let own = table.schema.clone();
    // Where the table of a row is. The schema has a field only in PostgreSQL.
    let target = move |row: &[Value]| {
        let text = |index: usize| row.get(index).map(crate::cell::text).unwrap_or_default();
        let (schema, name) = match schemas {
            true => (Some(text(2)), text(3)),
            false => (own.clone(), text(2)),
        };
        TableRef { schema, name }
    };
    let of_schema = {
        let (names, target) = (names.clone(), target.clone());
        options(move |row| {
            let schema = target(row).schema;
            let names = names.borrow();
            let tables = names.tables.iter();
            let tables = tables.filter(|table| !schemas || table.schema == schema);
            sorted(tables.map(|table| table.name.clone()).collect())
        })
    };
    let of_table = {
        let names = names.clone();
        options(move |row| {
            let table = target(row);
            let names = names.borrow();
            let mut known = names.columns.iter();
            let found = known.find(|(name, _)| {
                name.name == table.name && (!schemas || name.schema == table.schema)
            });
            found
                .map(|(_, columns)| columns.clone())
                .unwrap_or_default()
        })
    };
    let own_columns = {
        let (names, table) = (names.clone(), table.clone());
        options(move |_| {
            names
                .borrow()
                .columns
                .get(&table)
                .cloned()
                .unwrap_or_default()
        })
    };
    let all_schemas = {
        let names = names.clone();
        options(move |_| {
            let names = names.borrow();
            let schemas = names.tables.iter().filter_map(|table| table.schema.clone());
            sorted(schemas.collect())
        })
    };
    let actions = [
        "NO ACTION",
        "SET NULL",
        "SET DEFAULT",
        "CASCADE",
        "RESTRICT",
    ];
    let actions = fixed_options(actions.map(String::from).to_vec());
    let new = |title, kind| FieldColumn::new(title, kind).new_only();
    let mut columns = vec![
        new("Name", Kind::Text),
        new("Column", Kind::Choice(own_columns)),
    ];
    if schemas {
        columns.push(new("FK Schema", Kind::Choice(all_schemas)));
    }
    columns.extend([
        new("FK Table", Kind::Choice(of_schema)),
        new("FK Column", Kind::Choice(of_table)),
        new("On Update", Kind::Choice(actions.clone())),
        new("On Delete", Kind::Choice(actions)),
    ]);
    columns
}

/// The columns and the rows of the other lists.
fn part_fields(
    section: Section,
    dialect: Dialect,
    names: &Rc<RefCell<Names>>,
    table: &TableRef,
    loaded: &Loaded,
    nulls_not_distinct: bool,
) -> (Vec<FieldColumn>, Vec<Vec<Value>>) {
    let empty = TableProperties::default();
    let properties = loaded.properties.as_ref().unwrap_or(&empty);
    let text = |text: &str| Value::Text(text.into());
    match section {
        Section::Columns => {
            let columns = column_fields(Some(dialect), false);
            let rows = column_rows(&columns, loaded);
            (columns, rows)
        }
        Section::Indexes => {
            let own: Vec<_> = loaded.columns.iter().map(|c| c.name.clone()).collect();
            let choices = own.iter().flat_map(|name| {
                let descending = format!("{name} DESC");
                [name.clone(), descending]
            });
            let several = Kind::Several(fixed_options(choices.collect()));
            let mut columns = vec![
                FieldColumn::new("Name", Kind::Text).wide().new_only(),
                FieldColumn::new("Unique", Kind::Check).new_only(),
                FieldColumn::new("Primary", Kind::Check).read_only(),
            ];
            if nulls_not_distinct {
                columns.push(FieldColumn::new("Info", Kind::Text).read_only());
            }
            columns.push(FieldColumn::new("Columns", several).wide().new_only());
            let rows = properties.indexes.iter().map(|index| {
                let info = index.nulls_not_distinct.then(|| text("NULLS NOT DISTINCT"));
                let mut row = vec![text(&index.name), index.unique.into(), index.primary.into()];
                if nulls_not_distinct {
                    row.push(info.unwrap_or(Value::Null));
                }
                row.push(Value::Text(alter::index_text(index)));
                row
            });
            (columns, rows.collect())
        }
        Section::Relations => {
            let columns = relation_fields(dialect, names, table);
            let rows = properties.relations.iter().map(|key| {
                let mut row = vec![text(&key.name), text(&key.from_columns.join(", "))];
                if dialect == Dialect::Postgres {
                    row.push(optional(key.to.schema.as_ref()));
                }
                row.extend([
                    text(&key.to.name),
                    text(&key.to_columns.join(", ")),
                    optional(key.on_update.as_ref()),
                    optional(key.on_delete.as_ref()),
                ]);
                row
            });
            (columns, rows.collect())
        }
        Section::Triggers => {
            let titles: &[&str] = match dialect {
                Dialect::Sqlite => &["Name", "SQL"],
                _ => &["Name", "Timing", "Manipulation", "Action", "Condition"],
            };
            let columns = titles.iter().map(|title| {
                let column = FieldColumn::new(title, Kind::Text).read_only();
                match *title {
                    "SQL" | "Action" => column.wide(),
                    _ => column,
                }
            });
            let rows = properties.triggers.iter().map(|trigger| {
                let name = text(&trigger.name);
                match dialect {
                    Dialect::Sqlite => vec![name, optional(trigger.sql.as_ref())],
                    _ => vec![
                        name,
                        optional(trigger.timing.as_ref()),
                        optional(trigger.manipulation.as_ref()),
                        optional(trigger.action.as_ref()),
                        optional(trigger.condition.as_ref()),
                    ],
                }
            });
            (columns.collect(), rows.collect())
        }
        Section::Partitions => {
            let columns = vec![
                FieldColumn::new("Name", Kind::Text).new_only(),
                FieldColumn::new("Partition Expression", Kind::Text).wide(),
            ];
            let rows = properties.partitions.iter();
            let rows = rows.map(|part| vec![text(&part.name), text(&part.expression)]);
            (columns, rows.collect())
        }
    }
}

/// The name for one more item, such as `orders_index_3`.
fn next_name(start: &str, taken: &[String]) -> String {
    let free = |number: &usize| !taken.contains(&format!("{start}{number}"));
    let number = (taken.len() + 1..).find(free).unwrap_or_default();
    format!("{start}{number}")
}

impl StructureTab {
    pub fn pending(&self, cx: &App) -> usize {
        let parts = self.parts.iter();
        parts.map(|part| part.fields.read(cx).pending()).sum()
    }

    fn part(&self) -> Option<&Part> {
        self.parts.get(self.active)
    }

    fn is_table(&self) -> bool {
        self.kind == "table"
    }

    fn failed(&self) -> bool {
        self.error.is_some() || self.parts.iter().any(|part| part.error.is_some())
    }

    pub fn state(&self, cx: &App) -> (bool, bool) {
        (self.failed(), self.pending(cx) > 0)
    }

    pub fn focus(&self, cx: &App) -> Option<FocusHandle> {
        Some(self.part()?.fields.read(cx).focus.clone())
    }
}

impl Workspace {
    pub(crate) fn active_structure(&self) -> Option<&StructureTab> {
        let session = self.session.as_ref()?;
        session.structures.get(&session.tabs.current()?.id)
    }

    fn structure_mut(&mut self, id: i64) -> Option<&mut StructureTab> {
        self.session.as_mut()?.structures.get_mut(&id)
    }

    fn structure_id(&self) -> Option<i64> {
        self.active_structure()?;
        Some(self.tabs()?.current()?.id)
    }

    /// Reads the structure of the active tab when it is shown first.
    pub(crate) fn prepare_structure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let active = session.tabs.active;
        let Some(tab) = session.tabs.list.get_mut(active) else {
            return;
        };
        if tab.kind != TabKind::TableProperties || session.structures.contains_key(&tab.id) {
            return;
        }
        tab.unsaved_changes = false;
        let id = tab.id;
        let structure = StructureTab {
            table: TableRef {
                schema: tab.schema.clone(),
                name: tab.entity.clone().unwrap_or_default(),
            },
            kind: tab.entity_kind.clone().unwrap_or_else(|| "table".into()),
            parts: vec![],
            active: 0,
            loading: false,
            error: None,
            columns: vec![],
            properties: TableProperties::default(),
            length: None,
        };
        session.structures.insert(id, structure);
        self.load_structure(id, window, cx);
    }

    fn load_structure(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let driver = session.driver.clone();
        let Some(structure) = session.structures.get_mut(&id) else {
            return;
        };
        structure.loading = true;
        structure.error = None;
        cx.notify();
        let work = read(driver, structure.table.clone(), structure.is_table());
        let done = move |this: &mut Self,
                         result: selisik_db::Result<Loaded>,
                         window: &mut Window,
                         cx: &mut Context<Self>| {
            let Some(structure) = this.structure_mut(id) else {
                return;
            };
            structure.loading = false;
            match result {
                Ok(loaded) => this.show_structure(id, loaded, window, cx),
                Err(error) => {
                    structure.error = Some(error.to_string());
                    if let selisik_db::Error::Connect(_) = error {
                        this.check_driver::<()>(Err(error), window, cx);
                    }
                }
            }
        };
        self.run_in_session(work, done, window, cx);
    }

    fn show_structure(
        &mut self,
        id: i64,
        loaded: Loaded,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = &self.session else {
            return;
        };
        let Some(structure) = session.structures.get(&id) else {
            return;
        };
        let (dialect, features) = (session.driver.dialect(), session.driver.features());
        let is_table = structure.is_table();
        let table = structure.table.clone();
        let names = session.completer.names.clone();
        let own = loaded.columns.iter().map(|column| column.name.clone());
        names
            .borrow_mut()
            .columns
            .insert(table.clone(), own.collect());
        let can_change = is_table && dialect.is_some() && !session.driver.read_only();

        let mut sections = vec![Section::Columns];
        if is_table && dialect.is_some() && loaded.properties.is_some() {
            sections.extend([Section::Indexes, Section::Relations, Section::Triggers]);
            let parted = session
                .tree
                .tables
                .iter()
                .any(|other| other.partitioned && other.table_ref() == table);
            let parts = loaded.properties.as_ref().map(|p| !p.partitions.is_empty());
            if features.partitions && (parted || parts == Some(true)) {
                sections.push(Section::Partitions);
            }
        }
        let active = structure.part().map(|part| part.section);
        let mut parts = Vec::new();
        for section in sections {
            let (columns, rows) = match dialect {
                Some(dialect) => part_fields(
                    section,
                    dialect,
                    &names,
                    &table,
                    &loaded,
                    features.nulls_not_distinct,
                ),
                None => {
                    let columns = column_fields(None, false);
                    let rows = column_rows(&columns, &loaded);
                    (columns, rows)
                }
            };
            let sqlite = dialect == Some(Dialect::Sqlite);
            let editable = can_change
                && match section {
                    Section::Columns | Section::Indexes => true,
                    Section::Relations => !sqlite,
                    Section::Triggers => false,
                    Section::Partitions => features.edit_partitions,
                };
            // The list stays the same when it is read again.
            let known = structure.parts.iter().find(|part| part.section == section);
            let (fields, filter) = match known {
                Some(part) => (part.fields.clone(), part.filter.clone()),
                None => (
                    cx.new(|cx| Fields::new(columns.clone(), section.empty(), cx)),
                    cx.new(|cx| {
                        let text = format!("Filter {}", section.title().to_lowercase());
                        InputState::new(window, cx).placeholder(text)
                    }),
                ),
            };
            let generated: Vec<_> = loaded.columns.iter().map(|c| c.generated).collect();
            fields.update(cx, |fields, cx| {
                fields.columns = columns;
                fields.set_rows(rows, cx);
                fields.editable = editable;
                fields.removable = editable;
                fields.movable =
                    editable && section == Section::Columns && dialect == Some(Dialect::Mysql);
                if section == Section::Columns {
                    let locked = (0..).zip(&generated).filter(|(_, generated)| **generated);
                    fields.locked = locked.map(|(id, _)| id).collect();
                }
                if section == Section::Partitions {
                    fields.remove = "Detach";
                }
            });
            let events = vec![
                cx.subscribe_in(&fields, window, move |this, _, event, window, cx| {
                    this.fields_event(id, section, event, window, cx);
                }),
                cx.subscribe_in(&filter, window, move |this, _, event, window, cx| {
                    if let InputEvent::Change = event {
                        this.filter_later(id, section, window, cx);
                    }
                }),
            ];
            parts.push(Part {
                section,
                fields,
                filter,
                error: None,
                applying: false,
                can_add: editable,
                _later: None,
                _events: events,
            });
        }
        let at = parts.iter().position(|part| Some(part.section) == active);
        let Some(structure) = self.structure_mut(id) else {
            return;
        };
        structure.active = at.unwrap_or(0);
        structure.parts = parts;
        structure.columns = loaded.columns;
        structure.properties = loaded.properties.unwrap_or_default();
        structure.length = loaded.length;
        self.mark_structure(id, cx);
        if self.structure_id() == Some(id)
            && self.dialog.is_none()
            && self.quick_search.is_none()
            && self.focus.is_focused(window)
        {
            self.focus_tab(window, cx);
        }
    }

    /// Shows in the tab whether something is not saved.
    fn mark_structure(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let structure = session.structures.get(&id);
        let pending = structure.is_some_and(|structure| structure.pending(cx) > 0);
        if let Some(tab) = session.tabs.list.iter_mut().find(|tab| tab.id == id) {
            tab.unsaved_changes = pending;
        }
        cx.notify();
    }

    fn filter_later(
        &mut self,
        id: i64,
        section: Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let later = cx.spawn_in(window, async move |this, cx| {
            let timer = cx.background_executor().timer(Duration::from_millis(250));
            timer.await;
            this.update(cx, |this, cx| {
                let structure = this.structure_mut(id);
                let mut parts = structure.iter().flat_map(|structure| &structure.parts);
                if let Some(part) = parts.find(|part| part.section == section) {
                    let text = part.filter.read(cx).value();
                    let fields = part.fields.clone();
                    fields.update(cx, |fields, cx| fields.set_filter(&text, cx));
                }
                cx.notify();
            })
            .ok();
        });
        if let Some(structure) = self.structure_mut(id)
            && let Some(part) = structure.parts.iter_mut().find(|p| p.section == section)
        {
            part._later = Some(later);
        }
        cx.notify();
    }

    fn fields_event(
        &mut self,
        id: i64,
        section: Section,
        event: &FieldEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(structure) = self.structure_mut(id) else {
            return;
        };
        let mut parts = structure.parts.iter_mut();
        let Some(part) = parts.find(|part| part.section == section) else {
            return;
        };
        match *event {
            FieldEvent::Edited => {
                part.error = None;
                self.mark_structure(id, cx);
            }
            FieldEvent::Changed(row, column) if section == Section::Relations => {
                let fields = part.fields.clone();
                let own_schema = structure.table.schema.clone();
                let table = fields.update(cx, |fields, cx| {
                    let title = fields.columns[column].title;
                    let at = |title: &str| fields.columns.iter().position(|c| c.title == title);
                    let (schema, table, to) = (at("FK Schema"), at("FK Table"), at("FK Column"));
                    let clear = match title {
                        "FK Schema" => vec![table, to],
                        "FK Table" => vec![to],
                        _ => return None,
                    };
                    for column in clear.into_iter().flatten() {
                        fields.put(row, column, Value::Text(String::new()), cx);
                    }
                    let values = &fields.sheet.rows[row].values;
                    let text = |index: usize| crate::cell::text(&values[index]);
                    (title == "FK Table").then(|| TableRef {
                        schema: schema.map(text).or(own_schema),
                        name: table.map(text).unwrap_or_default(),
                    })
                });
                if let Some(table) = table {
                    self.load_column_names(table, window, cx);
                }
            }
            FieldEvent::Changed(..) => {}
        }
    }

    /// Reads the columns of a table, so that they can be chosen.
    pub(crate) fn load_column_names(
        &mut self,
        table: TableRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = &self.session else {
            return;
        };
        let names = session.completer.names.clone();
        if names.borrow().columns.contains_key(&table) {
            return;
        }
        let driver = session.driver.clone();
        let work = {
            let table = table.clone();
            async move { driver.list_columns(Some(&table)).await }
        };
        let done = move |this: &mut Self, result, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(columns) = this.check_driver::<Vec<Column>>(result, window, cx) {
                let list = columns.into_iter().map(|column| column.name).collect();
                names.borrow_mut().columns.insert(table, list);
            }
        };
        self.run_in_session(work, done, window, cx);
    }

    pub(crate) fn refresh_structure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.structure_id() else {
            return;
        };
        let pending = self.active_structure().map(|s| s.pending(cx));
        if pending == Some(0) {
            self.load_structure(id, window, cx);
            return;
        }
        let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.load_structure(id, window, cx);
        };
        let message = "You will lose unsaved changes";
        self.confirm("Are you sure?", message, "I'm Sure", run, window, cx);
    }

    /// Reads structures again that waited for a connection that is gone.
    pub(crate) fn resume_structures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let mut again = Vec::new();
        for (id, structure) in &mut session.structures {
            for part in &mut structure.parts {
                if std::mem::take(&mut part.applying) {
                    part.error = Some("The connection was lost while saving".into());
                }
            }
            if structure.loading || (structure.error.is_some() && structure.pending(cx) == 0) {
                again.push(*id);
            }
        }
        for id in again {
            self.load_structure(id, window, cx);
        }
    }

    pub(crate) fn add_structure_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(structure) = self.active_structure() else {
            return;
        };
        let Some(part) = structure.part().filter(|p| p.can_add && !p.applying) else {
            return;
        };
        let (section, table) = (part.section, structure.table.clone());
        let expression = structure.properties.partitions.first();
        let expression = expression.map(|part| alter::partition_template(&part.expression));
        let taken = structure.properties.partitions.len();
        part.fields.clone().update(cx, |fields, cx| {
            let rows = fields.sheet.rows.iter();
            let taken: Vec<_> = match section {
                // Numbered like the others, even if those have other names.
                Section::Partitions => vec![String::new(); taken.max(fields.sheet.rows.len())],
                _ => rows.map(|row| crate::cell::text(&row.values[0])).collect(),
            };
            let name = |kind: &str| next_name(&format!("{}_{kind}_", table.name), &taken);
            let value = |column: &FieldColumn| -> Value {
                let text = match (section, column.title) {
                    (Section::Columns, "Name") => next_name("column_", &taken),
                    (Section::Columns, "Type") => "VARCHAR(255)".into(),
                    (Section::Columns, "Nullable") | (Section::Indexes, "Unique") => {
                        return true.into();
                    }
                    (Section::Indexes, "Name") => name("index"),
                    (Section::Relations, "Name") => name("relation"),
                    (Section::Relations, "On Update" | "On Delete") => "NO ACTION".into(),
                    (Section::Relations, "FK Schema") => table.schema.clone().unwrap_or_default(),
                    (Section::Partitions, "Name") => name("partition"),
                    (Section::Partitions, "Partition Expression") => {
                        let start = expression.clone();
                        start.unwrap_or_else(|| "FOR VALUES ".into())
                    }
                    _ => match column.kind {
                        Kind::Check => return false.into(),
                        Kind::Nullable => return Value::Null,
                        _ => String::new(),
                    },
                };
                Value::Text(text)
            };
            let values = fields.columns.iter().map(value).collect();
            fields.add(values, window, cx);
        });
    }

    /// The changes of the list that is shown, or why they are not complete.
    fn structure_changes(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(i64, usize, Alter)> {
        let id = self.structure_id()?;
        let dialect = self.session.as_ref()?.driver.dialect()?;
        let part = self.active_structure()?.part()?;
        if part.applying {
            return None;
        }
        let (fields, section) = (part.fields.clone(), part.section);
        fields.update(cx, |fields, cx| fields.finish(window, cx));
        let structure = self.structure_mut(id)?;
        let table = structure.table.clone();
        let known: Vec<_> = structure.columns.iter().map(|c| c.name.clone()).collect();
        let fields = fields.read(cx);
        if fields.pending() == 0 {
            return None;
        }
        let changes = match section {
            Section::Columns => alter::columns(&table, fields),
            Section::Indexes => alter::indexes(&table, fields, &known, dialect),
            Section::Relations => alter::relations(&table, fields),
            Section::Partitions => alter::partitions(&table, fields),
            Section::Triggers => return None,
        };
        let at = structure.active;
        match changes {
            Ok(changes) => Some((id, at, changes)),
            Err(error) => {
                structure.parts[at].error = Some(error);
                cx.notify();
                None
            }
        }
    }

    pub(crate) fn apply_structure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, at, changes)) = self.structure_changes(window, cx) else {
            return;
        };
        let Some(session) = &mut self.session else {
            return;
        };
        let driver = session.driver.clone();
        let Some(structure) = session.structures.get_mut(&id) else {
            return;
        };
        let name = structure.table.name.clone();
        let part = &mut structure.parts[at];
        part.applying = true;
        part.error = None;
        let section = part.section;
        part.fields.update(cx, |fields, cx| {
            fields.editable = false;
            cx.notify();
        });
        cx.notify();
        let work = async move { changes.run(driver.as_ref()).await };
        let done = move |this: &mut Self,
                         result: selisik_db::Result<()>,
                         window: &mut Window,
                         cx: &mut Context<Self>| {
            let Some(structure) = this.structure_mut(id) else {
                return;
            };
            let Some(part) = structure.parts.get_mut(at) else {
                return;
            };
            part.applying = false;
            let failed = result.is_err();
            part.fields.update(cx, |fields, cx| {
                fields.editable = true;
                fields.sheet.failed = failed;
                cx.notify();
            });
            match result {
                Ok(()) => {
                    let text = match section {
                        Section::Indexes => "Indexes Updated".into(),
                        Section::Relations => "Relations Updated".into(),
                        Section::Partitions => format!("{name} Partitions Updated"),
                        _ => format!("{name} Updated"),
                    };
                    this.toast(Tone::Success, text, window, cx);
                    this.load_structure(id, window, cx);
                    this.table_changed(id, window, cx);
                }
                Err(error) => {
                    part.error = Some(error.to_string());
                    if let selisik_db::Error::Connect(_) = error {
                        this.check_driver::<()>(Err(error), window, cx);
                    }
                }
            }
        };
        self.run_in_session(work, done, window, cx);
    }

    /// The columns of a table may be others now, in the tree and in its tab.
    fn table_changed(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let Some(structure) = session.structures.get(&id) else {
            return;
        };
        let table = &structure.table;
        // Read again when it is shown, unless it has edits.
        session
            .tables
            .retain(|_, tab| tab.table != *table || tab.pending(cx) > 0);
        self.load_entities(window, cx);
    }

    pub(crate) fn structure_to_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, _, changes)) = self.structure_changes(window, cx) else {
            return;
        };
        let (Some(session), Some(structure)) = (&self.session, self.active_structure()) else {
            return;
        };
        debug_assert_eq!(self.structure_id(), Some(id));
        let title = format!("SQL: {}", structure.table.name);
        self.alter_to_sql(session.driver.clone(), changes, title, window, cx);
    }

    pub(crate) fn alter_to_sql(
        &self,
        driver: Arc<dyn Driver>,
        changes: Alter,
        title: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let work = async move { changes.sql(driver.as_ref()).await };
        let done = move |this: &mut Self, result, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(sql) = this.check_driver::<String>(result, window, cx) {
                this.open_query(title, sql, window, cx);
            }
        };
        self.run_in_session(work, done, window, cx);
    }

    fn reset_structure(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.structure_id() else {
            return;
        };
        if let Some(structure) = self.structure_mut(id)
            && let Some(part) = structure.parts.get_mut(structure.active)
            && !part.applying
        {
            part.error = None;
            part.fields
                .clone()
                .update(cx, |fields, cx| fields.discard(cx));
        }
    }

    /// Opens the rows of the table whose structure is shown.
    fn view_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs().and_then(Tabs::current) else {
            return;
        };
        let tab = Tab {
            schema: tab.schema.clone(),
            entity: tab.entity.clone(),
            entity_kind: tab.entity_kind.clone(),
            ..Tab::new(TabKind::Table, tab.title.clone())
        };
        self.open_tab(tab, false, window, cx);
    }

    fn structure_diagram(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(structure) = self.active_structure() {
            let scope = Scope::Table(structure.table.clone());
            self.open_diagram(scope, window, cx);
        }
    }

    pub(crate) fn render_structure(
        &self,
        structure: &StructureTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme(cx);
        let pills = structure.parts.iter().enumerate().map(|(index, part)| {
            let title = part.section.title();
            let dirty = part.fields.read(cx).pending() > 0;
            let label = if dirty {
                format!("{title}*")
            } else {
                title.into()
            };
            pill(("structure", index), label, index == structure.active, cx)
                .when(dirty, |this| this.tooltip(tooltip("Unsaved Changes")))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(id) = this.structure_id()
                        && let Some(structure) = this.structure_mut(id)
                    {
                        structure.active = index;
                    }
                    this.focus_tab(window, cx);
                    cx.notify();
                }))
                .seen()
        });
        let pills: Vec<_> = pills.collect();
        let sql = self
            .session
            .as_ref()
            .is_some_and(|session| session.driver.dialect().is_some());
        let diagram = (sql && structure.is_table()).then(|| {
            pill("structure-diagram", "ER Diagram", false, cx)
                .child(icon(icons::OPEN_IN_NEW).text_size(z(13.)))
                .tooltip(tooltip("Open ER Diagram in a new tab"))
                .on_click(cx.listener(|this, _, window, cx| this.structure_diagram(window, cx)))
                .seen()
        });
        let data = tool(icon_text_button(
            "structure-data",
            icons::TABLE_VIEW,
            "Data",
            ButtonKind::Flat,
            cx,
        ))
        .tooltip(tooltip("View Data"))
        .on_click(cx.listener(|this, _, window, cx| this.view_data(window, cx)))
        .seen();
        let more = menu_button("structure-more", icons::SETTINGS, "Actions", cx);
        let erd = diagram.is_some();
        let items = move |_: &Self, _: &mut Window, cx: &mut Context<Self>| {
            let mut items = vec![
                Item::new("Refresh", |this, window, cx| {
                    this.refresh_structure(window, cx)
                })
                .shortcut(keys("general.refresh", cx)),
                Item::new("View Data", |this, window, cx| this.view_data(window, cx)),
            ];
            if erd {
                items.push(Item::new("View ERD", |this, window, cx| {
                    this.structure_diagram(window, cx);
                }));
            }
            items
        };
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .h(z(38.))
            .pl(z(4.))
            .pr(z(8.))
            .gap(r(0.5))
            .border_b_1()
            .border_color(Hsla::from(theme.nav_pills_line))
            .child(
                div()
                    .id("structure-pills")
                    .flex()
                    .flex_1()
                    .h_full()
                    .min_w(px(0.))
                    .overflow_x_scroll()
                    .children(pills)
                    .children(diagram),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(r(0.25))
                    .child(data)
                    .child(self.with_menu("structure-more", more, items, cx)),
            );
        let error = structure.error.clone().map(|error| {
            div()
                .px(r(1.))
                .child(error_box("structure-failed", error, cx))
        });
        let loading = structure.loading;
        let part = structure
            .part()
            .filter(|_| !loading || structure.pending(cx) == 0);
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(Hsla::from(theme.background))
            .child(header)
            .when(loading, |this| {
                this.child(progress_bar("structure-loading", None, cx))
            })
            .children(error)
            .children(part.map(|part| self.render_part(structure, part, window, cx)))
            .into_any_element()
    }

    fn render_part(
        &self,
        structure: &StructureTab,
        part: &Part,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dialect = self.session.as_ref().and_then(|s| s.driver.dialect());
        let muted = Hsla::from(theme(cx).palette.gray.solid(10));
        let fields = part.fields.read(cx);
        let pending = fields.pending();
        let note = match (dialect, part.section) {
            _ if !structure.is_table() => None,
            (Some(Dialect::Sqlite), Section::Columns) => {
                Some("Note: SQLite does not support any column alterations except renaming")
            }
            (Some(Dialect::Sqlite), Section::Relations) => Some(
                "SQLite: Adding relations is not supported. Dropping constraints is not \
                 supported",
            ),
            (Some(Dialect::Mysql), Section::Indexes) => {
                Some("Only ascending indexes are supported in MySQL before version 8.0.")
            }
            _ => None,
        };
        let matching = fields.matching().map(|(some, all)| {
            div()
                .id("structure-matches")
                .aria_label(format!("{some}/{all}"))
                .pr(r(0.5))
                .text_size(z(12.))
                .text_color(muted)
                .child(format!("{some}/{all}"))
                .seen()
        });
        let focused = part.filter.read(cx).focus_handle(cx).is_focused(window);
        let filter = field_frame(focused, cx)
            .id("structure-filter")
            .h(z(30.))
            .max_w(z(380.))
            .pl(z(10.))
            .child(icon(icons::SEARCH).text_size(z(16.)).text_color(muted))
            .child(bare_input(&part.filter).px(z(7.)).text_size(z(13.)))
            .children(matching)
            .seen();
        let refresh = icon_button("structure-refresh", icons::REFRESH, "Refresh", 16., cx)
            .on_click(cx.listener(|this, _, window, cx| this.refresh_structure(window, cx)))
            .seen();
        let copy_button = icon_frame("structure-copy", "Copy structure", 15., cx)
            .w(z(36.))
            .gap(z(2.))
            .child(icon(icons::CONTENT_COPY).text_size(z(15.)))
            .child(icon(icons::ARROW_DROP_DOWN).text_size(z(14.)));
        let copies = |_: &Self, _: &mut Window, _: &mut Context<Self>| {
            let item = |label, format| {
                Item::new(
                    label,
                    move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                        let part = this.active_structure().and_then(StructureTab::part);
                        if let Some(part) = part {
                            let text = copy(&part.fields.read(cx).cells(), format);
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                        }
                    },
                )
            };
            vec![
                item("Copy as Markdown", Format::Markdown),
                item("Copy as CSV", Format::Csv),
                item("Copy as JSON", Format::Json),
            ]
        };
        let add = part.can_add.then(|| {
            small(icon_text_button(
                "structure-add",
                icons::ADD,
                part.section.one(),
                ButtonKind::Primary,
                cx,
            ))
            .h(z(30.))
            .px(z(10.))
            .rounded(z(6.))
            .text_size(z(13.))
            .font_weight(FontWeight::MEDIUM)
            .on_click(cx.listener(|this, _, window, cx| this.add_structure_row(window, cx)))
            .seen()
        });
        let changes = (pending > 0).then(|| {
            let reset = small(button("structure-reset", "Discard", ButtonKind::Flat, cx))
                .on_click(cx.listener(|this, _, _, cx| this.reset_structure(cx)))
                .seen();
            let count = match part.error {
                Some(_) => icon(icons::ERROR).text_size(z(14.)),
                None => badge(pending.to_string(), cx),
            };
            let label = if part.applying { "Applying" } else { "Apply" };
            let apply = small(button("structure-apply", label, ButtonKind::Primary, cx))
                .rounded_r_none()
                .child(count)
                .on_click(cx.listener(|this, _, window, cx| this.apply_structure(window, cx)))
                .seen();
            let more = small(button("structure-apply-menu", "", ButtonKind::Primary, cx))
                .rounded_l_none()
                .px(z(2.))
                .border_l_1()
                .child(icon(icons::ARROW_DROP_DOWN).text_size(z(16.)));
            let items = |_: &Self, _: &mut Window, cx: &mut Context<Self>| {
                vec![
                    Item::new("Apply", |this, window, cx| this.apply_structure(window, cx))
                        .shortcut(keys("general.save", cx)),
                    Item::new("Copy to SQL", |this, window, cx| {
                        this.structure_to_sql(window, cx);
                    })
                    .shortcut(keys("general.openInSqlEditor", cx)),
                ]
            };
            div().flex().items_center().gap(r(0.25)).child(reset).child(
                div().flex().child(apply).child(self.with_menu(
                    "structure-apply-menu",
                    more,
                    items,
                    cx,
                )),
            )
        });
        let error = part
            .error
            .clone()
            .map(|error| error_box("structure-error", error, cx));
        let note_gap = if note.is_some() { 16.6 } else { 11.2 };
        let note = note.map(|note| {
            div()
                .flex_none()
                .child(alert(Tone::Info, Some(icons::INFO), note, cx))
        });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .px(r(1.5))
            .pb(r(0.8))
            .children(note)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(z(16.))
                    .px(z(5.6))
                    .mt(z(note_gap))
                    .mb(z(5.6))
                    .child(filter)
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(z(11.))
                            .child(refresh)
                            .child(self.with_menu("structure-copy", copy_button, copies, cx))
                            .children(add)
                            .children(changes),
                    ),
            )
            .children(error)
            .child(div().flex_1().min_h(px(0.)).child(part.fields.clone()))
            .into_any_element()
    }

    /// Counts the rows of a table whose database does not know the number.
    fn count_structure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.structure_id() else {
            return;
        };
        let (Some(session), Some(structure)) = (&self.session, self.active_structure()) else {
            return;
        };
        let (driver, table) = (session.driver.clone(), structure.table.clone());
        let work = async move { driver.count(&table, &selisik_db::Filter::default()).await };
        let done = move |this: &mut Self, count, window: &mut Window, cx: &mut Context<Self>| {
            let Some(count) = this.check_driver(count, window, cx) else {
                return;
            };
            if let Some(structure) = this.structure_mut(id) {
                structure.length = Some(count);
            }
            cx.notify();
        };
        self.run_in_session(work, done, window, cx);
    }

    pub(crate) fn render_structure_status(
        &self,
        structure: &StructureTab,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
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
        };
        let properties = &structure.properties;
        let mut items = Vec::new();
        if structure.length.is_none() && structure.is_table() && !structure.parts.is_empty() {
            let hint = "Click to fetch total record count".into();
            let count = item("structure-length", icons::TAG, "Count rows".into(), hint)
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| this.count_structure(window, cx)));
            items.push(count.seen());
        }
        if let Some(length) = structure.length {
            let text = format!("~{} rows", grouped(length));
            let hint = format!("Approximately {} Records", grouped(length));
            items.push(item("structure-length", icons::TAG, text, hint).seen());
        }
        let bytes = self.session.as_ref().is_some_and(|session| {
            // The others count rows.
            matches!(
                session.driver.dialect(),
                Some(Dialect::Postgres | Dialect::Mysql)
            )
        });
        if bytes && structure.is_table() && !structure.parts.is_empty() {
            let size = crate::text::file_size(properties.size);
            let hint = format!("Table Size {size}");
            items.push(item("structure-size", icons::ASPECT_RATIO, size, hint).seen());
            let size = crate::text::file_size(properties.index_size);
            let hint = format!("Index Size {size}");
            items.push(
                item(
                    "structure-index-size",
                    icons::LOCATION_SEARCHING,
                    size,
                    hint,
                )
                .seen(),
            );
        }
        if !structure.is_table() {
            let hint = "Only tables can be edited.".into();
            let text = "Read Only".into();
            items.push(item("structure-read-only", icons::REPORT_PROBLEM, text, hint).seen());
        }
        if !properties.warnings.is_empty() {
            let warnings = properties.warnings.iter().map(|text| format!("\n• {text}"));
            let hint = "Some table information couldn't be displayed due to insufficient \
                        permissions:";
            let hint = format!("{hint}{}", warnings.collect::<String>());
            let text = "Limited Info".into();
            items.push(item("structure-limited", icons::WARNING, text, hint).seen());
        }
        items
    }
}

/// Whether the changes in tabs of this kind are lost when the app closes.
pub(crate) fn unsaved_kind(kind: TabKind) -> bool {
    matches!(
        kind,
        TabKind::Table | TabKind::TableProperties | TabKind::TableBuilder
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn numbers_new_items() {
        assert_eq!(next_name("t_index_", &[]), "t_index_1");
        let taken = ["a".to_string(), "t_index_3".into()];
        assert_eq!(next_name("t_index_", &taken), "t_index_4");
    }
}
