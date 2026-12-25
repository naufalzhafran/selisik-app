//! The tab that adds the rows of a file to a table, or makes a table of them.

use crate::alter;
use crate::export::{FileFormat, Progress};
use crate::fields::{FieldColumn, Fields, Kind};
use crate::import::{self, Analysis, Guess, Import, ReadOptions};
use crate::table::{grouped, plural};
use crate::tools::{Job, Next, Pick, Tool, fact, line, note, render_job, tab_letter, typed_path};
use crate::{Workspace, cell};
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::tab::{Tab, TabKind};
use selisik_db::sql::Dialect;
use selisik_db::{Column, Table, TableKind, TableRef, Value};
use selisik_ui::controls::*;
use selisik_ui::icons;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// What a column of the file goes to if it is left out.
const SKIP: &str = "Do not import";

/// The formats that can be read.
const FORMATS: [FileFormat; 3] = [FileFormat::Csv, FileFormat::Json, FileFormat::JsonLines];

pub(crate) struct ImportTab {
    pub step: usize,
    pub job: Job,
    /// `None` makes a new table.
    table: Option<TableRef>,
    file: Entity<InputState>,
    /// The file the format and the separator were guessed for.
    guessed: Option<PathBuf>,
    format: FileFormat,
    delimiter: Entity<InputState>,
    header: bool,
    empty_is_null: bool,
    replace: bool,
    reading: bool,
    error: Option<String>,
    /// The file as it was read, and how.
    read: Option<(PathBuf, ReadOptions, Analysis)>,
    /// The columns of a table that exists.
    columns: Vec<Column>,
    schema: Option<Entity<InputState>>,
    name: Entity<InputState>,
    fields: Entity<Fields>,
    /// What the last step runs.
    import: Option<Import>,
    progress: Arc<Progress>,
    read_only: bool,
    _events: Vec<Subscription>,
}

impl Drop for ImportTab {
    fn drop(&mut self) {
        self.progress.cancel.cancel();
    }
}

impl ImportTab {
    pub const STEPS: [&'static str; 3] = ["Choose File", "Map Columns", "Review & Execute"];

    pub fn back(&mut self) -> &mut usize {
        self.job = Job::Waiting;
        self.error = None;
        &mut self.step
    }

    pub fn status(&self, cx: &App) -> (Option<(char, String)>, bool, Option<Next>) {
        let info = match (&self.read, self.step) {
            (Some((_, _, analysis)), 1..) => {
                let rows = grouped(analysis.rows);
                Some((icons::TABLE_ROWS, format!("{rows} rows in the file")))
            }
            _ => None,
        };
        let (label, problem) = match self.step {
            _ if self.read_only => (
                "Map Columns",
                Some("The connection is read-only".to_string()),
            ),
            0 if self.reading => ("Map Columns", Some("The file is being read".into())),
            0 => {
                let empty = self.file.read(cx).value().trim().is_empty();
                ("Map Columns", empty.then(|| "No file is chosen".into()))
            }
            1 => ("Review & Execute", None),
            _ => match self.job {
                Job::Running => ("Cancel", None),
                Job::Done(_) => ("View Data", None),
                Job::Waiting => ("Run Import", None),
                Job::Failed(_) | Job::Stopped => ("Try Again", None),
            },
        };
        let back = self.step > 0 && self.job != Job::Running;
        (info, back, Some(Next { label, problem }))
    }

    pub fn connection_lost(&mut self) -> &mut Job {
        self.reading = false;
        &mut self.job
    }

    fn options(&self, cx: &App) -> Result<ReadOptions, String> {
        let delimiter = tab_letter(&self.delimiter.read(cx).value());
        let delimiter = match (delimiter.as_bytes(), self.format) {
            ([letter], _) => *letter,
            (_, FileFormat::Csv) => return Err("Field Delimitor has to be one letter".into()),
            _ => b',',
        };
        Ok(ReadOptions {
            format: self.format,
            delimiter,
            header: self.header,
        })
    }

    /// The import as it was filled in, or what is wrong with it.
    fn plan(&self, default_schema: Option<&str>, cx: &App) -> Result<Import, String> {
        let (path, options, analysis) = self.read.as_ref().ok_or("No file was read")?;
        let fields = self.fields.read(cx);
        let title = if self.table.is_some() {
            "Table Column"
        } else {
            "Name"
        };
        let at = fields
            .columns
            .iter()
            .position(|column| column.title == title);
        let at = at.unwrap_or_default();
        let targets = fields.sheet.rows.iter().map(|row| {
            let name = cell::text(&row.values[at]).trim().to_string();
            (!row.deleted && name != SKIP).then_some(name)
        });
        let targets: Vec<_> = targets.collect();
        let mut taken = HashSet::new();
        for name in targets.iter().flatten() {
            if !taken.insert(name) {
                return Err(format!("More than one column goes to {name}"));
            }
        }
        if taken.is_empty() {
            return Err("No columns are chosen".into());
        }
        let (table, create) = match &self.table {
            Some(table) => (table.clone(), None),
            None => {
                let name = self.name.read(cx).value().trim().to_string();
                if name.is_empty() {
                    return Err("Table Name cannot be empty".into());
                }
                let schema = self.schema.as_ref().map(|schema| schema.read(cx).value());
                let schema = schema.map(|schema| schema.trim().to_string());
                let schema = schema.filter(|schema| !schema.is_empty());
                let schema = schema.or(default_schema.map(String::from));
                // The rows that are left out are marked as deleted.
                (TableRef { schema, name }, Some(alter::new_columns(fields)?))
            }
        };
        Ok(Import {
            path: path.clone(),
            options: options.clone(),
            table,
            create,
            replace: self.replace && self.table.is_some(),
            empty_is_null: self.empty_is_null,
            names: analysis
                .columns
                .iter()
                .map(|column| column.name.clone())
                .collect(),
            targets,
        })
    }

    /// The columns that need a value and get none.
    fn missing(&self, import: &Import) -> Vec<&str> {
        let given: HashSet<_> = import.targets.iter().flatten().collect();
        let needed = self.columns.iter().filter(|column| {
            !column.nullable
                && !column.has_default
                && !column.generated
                && column
                    .extra
                    .as_deref()
                    .is_none_or(|extra| !extra.contains("auto_increment"))
                && !given.contains(&column.name)
        });
        needed.map(|column| &*column.name).collect()
    }
}

/// An example of what a column of the file has.
fn example(analysis: &Analysis, index: usize) -> Value {
    let values = analysis.preview.iter().map(|row| cell::text(&row[index]));
    let texts = values.filter(|text| !text.is_empty()).take(3);
    let text = texts.collect::<Vec<_>>().join(", ");
    match text.char_indices().nth(80) {
        Some((end, _)) => Value::Text(format!("{}…", &text[..end])),
        None => Value::Text(text),
    }
}

/// Names are the same without upper case and separators.
fn plain(name: &str) -> String {
    let letters = name.chars().filter(|letter| letter.is_alphanumeric());
    letters.flat_map(char::to_lowercase).collect()
}

/// The column of the table with the name of each column of the file.
fn match_columns(analysis: &Analysis, columns: &[Column]) -> Vec<Option<String>> {
    let mut taken = HashSet::new();
    let usable = |column: &&Column| !column.generated;
    let mut targets: Vec<Option<String>> = vec![None; analysis.columns.len()];
    // The same name goes before a similar one.
    for exact in [true, false] {
        for (target, column) in targets.iter_mut().zip(&analysis.columns) {
            let same = |other: &&Column| match exact {
                true => other.name == column.name,
                false => plain(&other.name) == plain(&column.name),
            };
            let mut free = columns.iter().filter(usable).filter(same);
            if target.is_none()
                && let Some(found) = free.find(|other| !taken.contains(&other.name))
            {
                taken.insert(found.name.clone());
                *target = Some(found.name.clone());
            }
        }
    }
    targets
}

impl Workspace {
    pub(crate) fn new_import(
        &self,
        tab: &Tab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ImportTab {
        let driver = self.session.as_ref().map(|session| session.driver.clone());
        let postgres =
            driver.as_ref().and_then(|driver| driver.dialect()) == Some(Dialect::Postgres);
        let default = driver
            .as_ref()
            .and_then(|driver| driver.default_schema().map(String::from));
        let schema = default
            .filter(|_| postgres)
            .map(|default| cx.new(|cx| InputState::new(window, cx).placeholder(default)));
        let file = cx.new(|cx| InputState::new(window, cx).placeholder("CSV, JSON or JSON Lines"));
        let id = tab.id;
        let events = vec![cx.observe_in(&file, window, move |this, _, window, cx| {
            this.import_file_changed(id, window, cx);
            cx.notify();
        })];
        ImportTab {
            step: 0,
            job: Job::Waiting,
            table: tab.entity.clone().map(|name| TableRef {
                schema: tab.schema.clone(),
                name,
            }),
            file,
            guessed: None,
            format: FileFormat::Csv,
            delimiter: cx.new(|cx| InputState::new(window, cx).default_value(",")),
            header: true,
            empty_is_null: true,
            replace: false,
            reading: false,
            error: None,
            read: None,
            columns: vec![],
            schema,
            name: cx.new(|cx| InputState::new(window, cx)),
            fields: cx.new(|cx| Fields::new(vec![], "No Columns", cx)),
            import: None,
            progress: Arc::default(),
            read_only: driver.is_some_and(|driver| driver.read_only()),
            _events: events,
        }
    }

    fn import_mut(&mut self, id: i64) -> Option<&mut ImportTab> {
        match self.tool_mut(id)? {
            Tool::Import(tab) => Some(tab),
            _ => None,
        }
    }

    pub(crate) fn open_import(
        &mut self,
        table: &Table,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = Tab {
            schema: table.schema.clone(),
            entity: Some(table.name.clone()),
            ..Tab::new(TabKind::ImportTable, format!("Import: {}", table.name))
        };
        self.open_tab(tab, false, window, cx);
    }

    /// Guesses the format of a file once it is there.
    fn import_file_changed(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.import_mut(id) else {
            return;
        };
        let path = typed_path(&tab.file, cx).filter(|path| path.is_file());
        let Some(path) = path.filter(|path| tab.guessed.as_ref() != Some(path)) else {
            return;
        };
        tab.format = import::guess_format(&path);
        if tab.format == FileFormat::Csv {
            let delimiter = match import::guess_delimiter(&path) {
                b'\t' => "\\t".to_string(),
                letter => char::from(letter).to_string(),
            };
            tab.delimiter
                .update(cx, |input, cx| input.set_value(delimiter, window, cx));
        }
        if tab.table.is_none() {
            let name = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            tab.name
                .update(cx, |input, cx| input.set_value(name, window, cx));
        }
        tab.guessed = Some(path);
    }

    pub(crate) fn import_next(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let default = self.session.as_ref();
        let default = default.and_then(|session| session.driver.default_schema().map(String::from));
        let Some(tab) = self.import_mut(id) else {
            return;
        };
        match (tab.step, &tab.job) {
            (0, _) => self.read_import(id, window, cx),
            (1, _) => {
                let fields = tab.fields.clone();
                fields.update(cx, |fields, cx| fields.finish(window, cx));
                match tab.plan(default.as_deref(), cx) {
                    Ok(import) => {
                        (tab.import, tab.error) = (Some(import), None);
                        (tab.step, tab.job) = (2, Job::Waiting);
                    }
                    Err(error) => tab.error = Some(error),
                }
            }
            (_, Job::Running) => tab.progress.cancel.cancel(),
            (_, Job::Done(_)) => {
                if let Some(import) = &tab.import {
                    let table = Table {
                        schema: import.table.schema.clone(),
                        name: import.table.name.clone(),
                        kind: TableKind::Table,
                        partitioned: false,
                        is_partition: false,
                    };
                    self.open_table(&table, false, false, window, cx);
                }
            }
            _ => match &tab.import {
                Some(import) if import.replace => {
                    let text = format!(
                        "All rows of {} are deleted before the new ones are added.",
                        import.table.name
                    );
                    let run =
                        move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                            this.run_import(id, window, cx);
                        };
                    self.confirm("Replace all rows?", text, "Replace", run, window, cx);
                }
                _ => self.run_import(id, window, cx),
            },
        }
    }

    /// Reads the whole file, and the columns of the table.
    fn read_import(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(driver) = self.session.as_ref().map(|session| session.driver.clone()) else {
            return;
        };
        let Some(tab) = self.import_mut(id).filter(|tab| !tab.reading) else {
            return;
        };
        let Some(path) = typed_path(&tab.file, cx).filter(|path| path.is_file()) else {
            tab.error = Some("The file was not found".into());
            return;
        };
        let options = match tab.options(cx) {
            Ok(options) => options,
            Err(error) => {
                tab.error = Some(error);
                return;
            }
        };
        (tab.reading, tab.error) = (true, None);
        let table = tab.table.clone();
        let work = {
            let (path, options) = (path.clone(), options.clone());
            async move {
                let read = tokio::task::spawn_blocking(move || import::analyze(&path, &options));
                let analysis = read.await.map_err(|error| error.to_string())??;
                let columns = match &table {
                    Some(table) => driver.list_columns(Some(table)).await,
                    None => Ok(vec![]),
                };
                Ok::<_, String>((analysis, columns.map_err(|error| error.to_string())?))
            }
        };
        let dialect = self
            .session
            .as_ref()
            .and_then(|session| session.driver.dialect());
        let done = move |this: &mut Self,
                         result: Result<(Analysis, Vec<Column>), String>,
                         _: &mut Window,
                         cx: &mut Context<Self>| {
            let Some(tab) = this.import_mut(id) else {
                return;
            };
            tab.reading = false;
            match result {
                Ok((analysis, columns)) => {
                    tab.columns = columns;
                    // What was mapped stays if the file has the same columns.
                    let names = |analysis: &Analysis| {
                        let columns = analysis.columns.iter();
                        columns
                            .map(|column| column.name.clone())
                            .collect::<Vec<_>>()
                    };
                    let same = tab.read.as_ref().is_some_and(|(old, _, before)| {
                        *old == path && names(before) == names(&analysis)
                    });
                    if !same {
                        tab.fields = map_fields(&analysis, tab, dialect, cx);
                    }
                    tab.read = Some((path, options, analysis));
                    tab.step = 1;
                }
                Err(error) => tab.error = Some(error),
            }
        };
        self.run_in_session(work, done, window, cx);
    }

    fn run_import(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(driver) = self.session.as_ref().map(|session| session.driver.clone()) else {
            return;
        };
        let Some(tab) = self.import_mut(id) else {
            return;
        };
        let Some(import) = tab.import.clone() else {
            return;
        };
        tab.progress = Arc::default();
        if let Some((_, _, analysis)) = &tab.read {
            tab.progress.set_total(analysis.rows);
        }
        tab.job = Job::Running;
        let name = import.table.name.clone();
        let created = import.create.is_some();
        let work = import::run(driver, import, tab.progress.clone());
        let done = move |this: &mut Self,
                         result: Result<Option<u64>, String>,
                         window: &mut Window,
                         cx: &mut Context<Self>| {
            let finished = matches!(result, Ok(Some(_)));
            if let Some(tab) = this.import_mut(id) {
                tab.job = match result {
                    Ok(Some(rows)) => {
                        Job::Done(format!("{} added to {name}", plural(rows as usize, "row")))
                    }
                    Ok(None) => Job::Stopped,
                    Err(error) => Job::Failed(format!("Nothing was imported. {error}")),
                };
            }
            if finished {
                if created {
                    this.load_entities(window, cx);
                }
                this.toast(
                    Tone::Success,
                    format!("Import into {name} complete"),
                    window,
                    cx,
                );
            }
        };
        self.run_in_session(work, done, window, cx);
        self.watch(move |this| this.is_working(&[id]), window, cx);
    }

    pub(crate) fn render_import(
        &self,
        id: i64,
        tab: &ImportTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let error = tab
            .error
            .clone()
            .map(|error| error_box("import-error", error, cx));
        let body = match tab.step {
            0 => self.render_import_file(id, tab, window, cx),
            1 => self.render_import_columns(tab, window, cx),
            _ => self.render_import_review(tab, cx),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .gap(r(0.8))
            .children(error)
            .child(body)
            .into_any_element()
    }

    fn render_import_file(
        &self,
        id: i64,
        tab: &ImportTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        type Flag = fn(&mut ImportTab) -> &mut bool;
        let flag = |name: &'static str,
                    label: &'static str,
                    on: bool,
                    flag: Flag,
                    cx: &mut Context<Self>| {
            checkbox(name, label, on, cx)
                .py(r(0.25))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(tab) = this.import_mut(id) {
                        let on = flag(tab);
                        *on = !*on;
                    }
                    cx.notify();
                }))
                .seen()
        };
        let title = match &tab.table {
            Some(table) => format!("Import into {}", table.name),
            None => "Import into a new table".into(),
        };
        let file = self.path_field("import-file", &tab.file, Pick::File, window, cx);
        let choose = move |this: &mut Self, format, _: &mut Window, _: &mut Context<Self>| {
            if let Some(tab) = this.import_mut(id) {
                tab.format = format;
            }
        };
        let format = self.format_select("import-format", tab.format, &FORMATS, choose, cx);
        let mut form = card(title, cx)
            .w_full()
            .max_w(z(550.))
            .child(line(labeled("File", file)))
            .child(line(labeled("Format", format)));
        if tab.format == FileFormat::Csv {
            let field = text_field("import-delimiter", &tab.delimiter, None, window, cx);
            form = form
                .child(line(labeled("Field Delimitor", field)))
                .child(flag(
                    "import-header",
                    "First line has the column names",
                    tab.header,
                    |tab| &mut tab.header,
                    cx,
                ));
        }
        form = form.child(flag(
            "import-null",
            "Import empty text as NULL",
            tab.empty_is_null,
            |tab| &mut tab.empty_is_null,
            cx,
        ));
        if tab.table.is_some() {
            form = form.child(flag(
                "import-replace",
                "Delete all rows of the table first",
                tab.replace,
                |tab| &mut tab.replace,
                cx,
            ));
        }
        if tab.reading {
            form = form.child(progress_bar("import-reading", None, cx));
        }
        div()
            .id("import-form")
            .flex()
            .flex_1()
            .min_h(px(0.))
            .justify_center()
            .items_start()
            .overflow_y_scroll()
            .child(form)
            .into_any_element()
    }

    fn render_import_columns(
        &self,
        tab: &ImportTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let names = tab.table.is_none().then(|| {
            let schema = tab.schema.as_ref().map(|schema| {
                let field = text_field("import-schema", schema, None, window, cx);
                div().flex().flex_1().child(labeled("Schema", field))
            });
            let field = text_field("import-table", &tab.name, None, window, cx);
            div()
                .flex()
                .flex_none()
                .gap(r(0.8))
                .children(schema)
                .child(div().flex().flex_1().child(labeled("Table Name", field)))
        });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .gap(r(0.8))
            .children(names)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .child(tab.fields.clone()),
            )
            .into_any_element()
    }

    fn render_import_review(&self, tab: &ImportTab, cx: &mut Context<Self>) -> AnyElement {
        let (Some(import), Some((path, _, analysis))) = (&tab.import, &tab.read) else {
            return div().into_any_element();
        };
        let table = match &import.table.schema {
            Some(schema) => format!("{schema}.{}", import.table.name),
            None => import.table.name.clone(),
        };
        let used = import.targets.iter().flatten().count();
        let rows = match import.replace {
            true => "All rows of the table are deleted first",
            false => "Rows that are there stay",
        };
        let mut review = card("Ready to import", cx)
            .w_full()
            .max_w(z(550.))
            .child(fact("File", path.to_string_lossy().into_owned(), cx))
            .child(fact("Format", import.options.format.name(), cx))
            .child(fact("Rows", grouped(analysis.rows), cx))
            .child(fact(
                "Columns",
                format!("{used} of {}", analysis.columns.len()),
                cx,
            ))
            .child(fact(
                "Table",
                match import.create {
                    Some(_) => format!("{table} (new)"),
                    None => table,
                },
                cx,
            ));
        if import.create.is_none() {
            review = review.child(fact("Existing rows", rows, cx));
        }
        let missing = tab.missing(import);
        if !missing.is_empty() {
            let text = format!(
                "These columns need a value and get none: {}",
                missing.join(", ")
            );
            review = review.child(alert(Tone::Warning, Some(icons::WARNING), text, cx));
        }
        review = review.child(note(
            "All rows are imported, or none if there is an error.",
            cx,
        ));
        let job = render_job(&tab.job, &tab.progress, "Import", cx);
        div()
            .id("import-review")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .items_center()
            .overflow_y_scroll()
            .child(review.children(job))
            .into_any_element()
    }
}

/// The list where each column of the file gets its place.
fn map_fields(
    analysis: &Analysis,
    tab: &ImportTab,
    dialect: Option<Dialect>,
    cx: &mut Context<Workspace>,
) -> Entity<Fields> {
    let from = || {
        vec![
            FieldColumn::new("File Column", Kind::Text).read_only(),
            FieldColumn::new("Example", Kind::Text).wide().read_only(),
        ]
    };
    let start = |index: usize| {
        let name = Value::Text(analysis.columns[index].name.clone());
        vec![name, example(analysis, index)]
    };
    let count = analysis.columns.len();
    if tab.table.is_some() {
        let targets = match_columns(analysis, &tab.columns);
        let usable = tab.columns.iter().filter(|column| !column.generated);
        let mut choices = vec![SKIP.to_string()];
        choices.extend(usable.map(|column| column.name.clone()));
        let mut columns = from();
        columns.push(FieldColumn::new(
            "Table Column",
            Kind::Choice(Rc::new(move |_| choices.clone())),
        ));
        let rows = (0..count).zip(targets).map(|(index, target)| {
            let mut row = start(index);
            row.push(Value::Text(target.unwrap_or(SKIP.into())));
            row
        });
        let rows = rows.collect();
        return cx.new(|cx| {
            let mut fields = Fields::new(columns, "No Columns", cx);
            fields.editable = true;
            fields.set_rows(rows, cx);
            fields
        });
    }
    let dialect = dialect.unwrap_or(Dialect::Sqlite);
    let types = alter::data_types(dialect, true);
    let types: Vec<String> = types.iter().map(ToString::to_string).collect();
    let mut columns = from();
    columns.extend([
        FieldColumn::new("Name", Kind::Text),
        FieldColumn::new("Type", Kind::Suggest(Rc::new(move |_| types.clone()))),
        FieldColumn::new("Nullable", Kind::Check),
        FieldColumn::new("Primary", Kind::Check),
    ]);
    let rows = analysis.columns.iter().enumerate().map(|(index, column)| {
        let number = matches!(column.guess, Guess::Int | Guess::BigInt);
        let key = column.name.eq_ignore_ascii_case("id") && number && !column.gaps;
        let mut row = start(index);
        row.extend([
            Value::Text(column.name.clone()),
            Value::Text(column.guess.data_type(column.longest, dialect)),
            Value::Bool(!key),
            Value::Bool(key),
        ]);
        row
    });
    let rows = rows.collect();
    cx.new(|cx| {
        let mut fields = Fields::new(columns, "No Columns", cx);
        (fields.editable, fields.removable, fields.remove) = (true, true, SKIP);
        fields.set_rows(rows, cx);
        fields
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::FileColumn;
    use core::prelude::v1::test;

    #[test]
    fn matches_columns() {
        let file = |name: &str| FileColumn {
            name: name.into(),
            ..FileColumn::default()
        };
        let analysis = Analysis {
            columns: ["User ID", "userId", "total", "x"].map(file).into(),
            ..Analysis::default()
        };
        let column = |name: &str, generated| Column {
            name: name.into(),
            generated,
            ..Column::default()
        };
        let columns = [
            column("userId", false),
            column("user_id", false),
            column("total", true),
        ];
        let targets = match_columns(&analysis, &columns);
        let targets: Vec<_> = targets.iter().map(Option::as_deref).collect();
        assert_eq!(targets, [Some("user_id"), Some("userId"), None, None]);
    }
}
