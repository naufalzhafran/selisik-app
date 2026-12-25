//! A tab that makes a new table.

use crate::alter::{self, Alter};
use crate::fields::{FieldEvent, Fields};
use crate::overlay::Item;
use crate::structure::column_fields;
use crate::table::keys;
use crate::tabs::Tabs;
use crate::{Workspace, cell};
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::tab::TabKind;
use selisik_db::sql::Dialect;
use selisik_db::{Table, TableKind, TableRef, Value};
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};

pub(crate) struct BuilderTab {
    /// `None` if the database has no schemas.
    schema: Option<Entity<InputState>>,
    name: Entity<InputState>,
    fields: Entity<Fields>,
    /// Whether something was filled in.
    pub touched: bool,
    creating: bool,
    error: Option<String>,
    _events: Vec<Subscription>,
}

impl BuilderTab {
    pub fn focus(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }

    pub fn state(&self) -> (bool, bool) {
        (self.error.is_some(), false)
    }
}

/// The values of a new column, in the order of the list.
fn column(
    fields: &Fields,
    name: &str,
    data_type: &str,
    default: Option<&str>,
    key: bool,
) -> Vec<Value> {
    let columns = fields.columns.iter();
    let value = |title| match title {
        "Name" => Value::Text(name.into()),
        "Type" => Value::Text(data_type.into()),
        "Nullable" => Value::Bool(!key && default.is_none()),
        "Default Value" => default.map(String::from).into(),
        "Primary" => Value::Bool(key),
        _ => Value::Null,
    };
    columns.map(|column| value(column.title)).collect()
}

impl Workspace {
    pub(crate) fn active_builder(&self) -> Option<&BuilderTab> {
        let session = self.session.as_ref()?;
        session.builders.get(&session.tabs.current()?.id)
    }

    fn builder_mut(&mut self, id: i64) -> Option<&mut BuilderTab> {
        self.session.as_mut()?.builders.get_mut(&id)
    }

    pub(crate) fn prepare_builder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let Some(tab) = session.tabs.current() else {
            return;
        };
        if tab.kind != TabKind::TableBuilder || session.builders.contains_key(&tab.id) {
            return;
        }
        let (id, asked) = (tab.id, tab.schema.clone());
        let Some(dialect) = session.driver.dialect() else {
            return;
        };
        let default = session.driver.default_schema().map(String::from);
        let schemas = dialect == Dialect::Postgres;
        let schema = default.filter(|_| schemas).map(|default| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(default)
                    .default_value(asked.unwrap_or_default())
            })
        });
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("untitled_table")
                .default_value("untitled_table")
        });
        let fields = cx.new(|cx| {
            let columns = column_fields(Some(dialect), true);
            let mut fields = Fields::new(columns, "No Columns", cx);
            (fields.editable, fields.removable, fields.movable) = (true, true, true);
            let (time, now) = match dialect {
                Dialect::Postgres => ("TIMESTAMP", "NOW()"),
                Dialect::Mysql => ("TIMESTAMP", "CURRENT_TIMESTAMP"),
                Dialect::Sqlite => ("DATETIME", "CURRENT_TIMESTAMP"),
            };
            let key = column(&fields, "id", "AUTOINCREMENT", None, true);
            let created = column(&fields, "created_at", time, Some(now), false);
            fields.sheet.append(key);
            fields.sheet.append(created);
            fields
        });
        let events = vec![
            cx.subscribe(&fields, move |this, _, event, cx| {
                if let (FieldEvent::Edited, Some(builder)) = (event, this.builder_mut(id)) {
                    builder.touched = true;
                    builder.error = None;
                    cx.notify();
                }
            }),
            cx.observe(&name, |_, _, cx| cx.notify()),
        ];
        let builder = BuilderTab {
            schema,
            name,
            fields,
            touched: false,
            creating: false,
            error: None,
            _events: events,
        };
        session.builders.insert(id, builder);
        if self.dialog.is_none() && self.quick_search.is_none() {
            self.focus_tab(window, cx);
        }
    }

    pub(crate) fn add_builder_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fields) = self.active_builder().map(|b| b.fields.clone()) else {
            return;
        };
        fields.update(cx, |fields, cx| {
            let rows = fields.sheet.rows.iter();
            let taken: Vec<_> = rows.map(|row| cell::text(&row.values[0])).collect();
            let free = |number: &usize| !taken.contains(&format!("column_{number}"));
            let number = (taken.len() + 1..).find(free).unwrap_or_default();
            let name = format!("column_{number}");
            let values = column(fields, &name, "VARCHAR(255)", None, false);
            fields.add(values, window, cx);
        });
    }

    fn new_table(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<(i64, Alter)> {
        let id = self.tabs().and_then(Tabs::current)?.id;
        let builder = self.active_builder().filter(|builder| !builder.creating)?;
        let fields = builder.fields.clone();
        fields.update(cx, |fields, cx| fields.finish(window, cx));
        let name = builder.name.read(cx).value().trim().to_string();
        let schema = builder.schema.as_ref().map(|schema| schema.read(cx));
        let schema = schema.map(|schema| schema.value().trim().to_string());
        let default = self.session.as_ref()?.driver.default_schema();
        let schema = match schema {
            Some(schema) if !schema.is_empty() => Some(schema),
            Some(_) => default.map(String::from),
            None => None,
        };
        let columns = match name.is_empty() {
            true => Err("Table Name cannot be empty".into()),
            false => alter::new_columns(fields.read(cx)),
        };
        match columns {
            Ok(columns) => Some((id, Alter::Create(TableRef { schema, name }, columns))),
            Err(error) => {
                self.builder_mut(id)?.error = Some(error);
                cx.notify();
                None
            }
        }
    }

    pub(crate) fn create_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, changes)) = self.new_table(window, cx) else {
            return;
        };
        let Alter::Create(table, _) = &changes else {
            return;
        };
        let Some(driver) = self.session.as_ref().map(|session| session.driver.clone()) else {
            return;
        };
        let (table, default) = (table.clone(), driver.default_schema().map(String::from));
        if let Some(builder) = self.builder_mut(id) {
            builder.creating = true;
            builder.error = None;
        }
        cx.notify();
        let work = async move { changes.run(driver.as_ref()).await };
        let done = move |this: &mut Self,
                         result: selisik_db::Result<()>,
                         window: &mut Window,
                         cx: &mut Context<Self>| {
            let Some(builder) = this.builder_mut(id) else {
                return;
            };
            builder.creating = false;
            if let Err(error) = result {
                builder.error = Some(error.to_string());
                if let selisik_db::Error::Connect(_) = error {
                    this.check_driver::<()>(Err(error), window, cx);
                }
                return;
            }
            let schema = table
                .schema
                .as_ref()
                .filter(|s| Some(*s) != default.as_ref());
            let name = match schema {
                Some(schema) => format!("{schema}.{}", table.name),
                None => table.name.clone(),
            };
            this.toast(Tone::Success, format!("{name} created"), window, cx);
            let table = Table {
                schema: table.schema,
                name: table.name,
                kind: TableKind::Table,
                partitioned: false,
                is_partition: false,
            };
            this.load_entities(window, cx);
            this.open_table(&table, true, false, window, cx);
            this.close_tabs(vec![id], true, window, cx);
        };
        self.run_in_session(work, done, window, cx);
    }

    pub(crate) fn new_table_to_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, changes)) = self.new_table(window, cx) else {
            return;
        };
        if let (Alter::Create(table, _), Some(session)) = (&changes, &self.session) {
            let title = format!("SQL: {}", table.name);
            self.alter_to_sql(session.driver.clone(), changes, title, window, cx);
        }
    }

    /// Whether the connection went away while a table was being made.
    pub(crate) fn resume_builders(&mut self) {
        let builders = self
            .session
            .iter_mut()
            .flat_map(|s| s.builders.values_mut());
        for builder in builders.filter(|builder| builder.creating) {
            builder.creating = false;
            builder.error = Some("The connection was lost while creating the table".into());
        }
    }

    pub(crate) fn render_builder(
        &self,
        builder: &BuilderTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme(cx);
        let muted = Hsla::from(theme.palette.gray.solid(10));
        let label = if builder.creating {
            "Creating"
        } else {
            "Create Table"
        };
        let create = small(button("create-table", label, ButtonKind::Primary, cx))
            .rounded_r_none()
            .when(builder.error.is_some(), |this| {
                this.child(icon(icons::ERROR).text_size(z(14.)))
            })
            .on_click(cx.listener(|this, _, window, cx| this.create_table(window, cx)))
            .seen();
        let more = small(button("create-table-menu", "", ButtonKind::Primary, cx))
            .rounded_l_none()
            .px(z(2.))
            .border_l_1()
            .child(icon(icons::ARROW_DROP_DOWN).text_size(z(16.)));
        let items = |_: &Self, _: &mut Window, cx: &mut Context<Self>| {
            vec![
                Item::new("Create Table", |this, window, cx| {
                    this.create_table(window, cx)
                })
                .shortcut(keys("general.save", cx)),
                Item::new("Copy to SQL", |this, window, cx| {
                    this.new_table_to_sql(window, cx);
                })
                .shortcut(keys("general.openInSqlEditor", cx)),
            ]
        };
        let toolbar = div()
            .flex()
            .flex_none()
            .items_center()
            .h(z(38.))
            .px(r(0.8))
            .gap(r(0.4))
            .text_size(r(0.85))
            .border_b_1()
            .border_color(Hsla::from(theme.palette.gray.alpha(4)))
            .child(icon(icons::ADD_BOX).text_size(z(16.)))
            .child("New Table")
            .child(div().flex_1())
            .child(div().flex().child(create).child(self.with_menu(
                "create-table-menu",
                more,
                items,
                cx,
            )));
        let line = |name: &'static str, field: AnyElement| {
            div()
                .flex()
                .items_center()
                .mb(r(0.25))
                .child(
                    div()
                        .flex_none()
                        .w(z(95.))
                        .text_size(r(0.8))
                        .text_color(muted)
                        .child(name),
                )
                .child(div().flex_1().child(field))
        };
        let schema = builder.schema.as_ref().map(|schema| {
            line(
                "Schema",
                text_field("new-table-schema", schema, None, window, cx),
            )
        });
        let name = line(
            "Table Name",
            text_field("new-table-name", &builder.name, None, window, cx),
        );
        let add = small(icon_text_button(
            "builder-add",
            icons::ADD,
            "Column",
            ButtonKind::Primary,
            cx,
        ))
        .on_click(cx.listener(|this, _, window, cx| this.add_builder_row(window, cx)))
        .seen();
        let error = builder
            .error
            .clone()
            .map(|error| div().px(r(1.)).child(error_box("builder-error", error, cx)));
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(Hsla::from(theme.background))
            .child(toolbar)
            .when(builder.creating, |this| {
                this.child(progress_bar("builder-working", None, cx))
            })
            .children(error)
            .child(
                div().flex_1().min_h(px(0.)).flex().justify_center().child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .max_w(z(992.))
                        .h_full()
                        .p(r(1.5))
                        .children(schema)
                        .child(name)
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_between()
                                .mt(r(1.2))
                                .mb(r(0.4))
                                .child(
                                    div()
                                        .text_size(r(1.1))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child("Columns"),
                                )
                                .child(add),
                        )
                        .child(div().flex_1().min_h(px(0.)).child(builder.fields.clone())),
                ),
            )
            .into_any_element()
    }
}
