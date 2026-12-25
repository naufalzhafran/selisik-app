//! A tab that exports many tables, each to its own file.

use crate::Workspace;
use crate::export::{self, Export, FileFormat, Options, Outcome, Progress, Source};
use crate::table::plural;
use crate::tools::{
    Job, Next, OptionsForm, Pick, Tool, file_time, line, note, output_folder, remember_folder,
    typed_path,
};
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_db::{Filter, Table, TableKind, TableRef};
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

pub(crate) struct BatchTab {
    pub step: usize,
    selected: HashSet<TableRef>,
    schema_filter: Entity<InputState>,
    name_filter: Entity<InputState>,
    /// The end of the names of the files.
    name: Entity<InputState>,
    folder: Entity<InputState>,
    options: Entity<OptionsForm>,
    files: Vec<BatchFile>,
}

struct BatchFile {
    source: Source,
    path: PathBuf,
    job: Job,
    progress: Arc<Progress>,
}

impl Drop for BatchTab {
    fn drop(&mut self) {
        for file in &self.files {
            file.progress.cancel.cancel();
        }
    }
}

impl BatchTab {
    pub const STEPS: [&'static str; 3] = ["Select Tables", "Configure Export", "Review & Execute"];

    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let input = |text: String, window: &mut Window, cx: &mut Context<Workspace>| {
            let input = cx.new(|cx| InputState::new(window, cx).default_value(text));
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            input
        };
        let filter = |text: &'static str, window: &mut Window, cx: &mut Context<Workspace>| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(text));
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            input
        };
        Self {
            step: 0,
            selected: HashSet::new(),
            schema_filter: filter("Filter schemas", window, cx),
            name_filter: filter("Filter tables", window, cx),
            name: input(file_time(cx), window, cx),
            folder: input(output_folder(cx), window, cx),
            options: cx.new(|cx| OptionsForm::new(window, cx)),
            files: vec![],
        }
    }

    pub fn is_running(&self) -> bool {
        self.files.iter().any(|file| file.job == Job::Running)
    }

    fn is_done(&self) -> bool {
        let mut files = self.files.iter();
        !self.files.is_empty() && files.all(|file| matches!(file.job, Job::Done(_)))
    }

    /// Whether it ended with something left to do again.
    fn has_failed(&self) -> bool {
        let mut files = self.files.iter();
        let left = files.any(|file| matches!(file.job, Job::Failed(_) | Job::Stopped));
        left && !self.is_running()
    }

    pub fn back(&mut self) -> &mut usize {
        self.files.clear();
        &mut self.step
    }

    pub fn status(&self, cx: &App) -> (Option<(char, String)>, bool, Option<Next>) {
        let count = self.selected.len();
        let info = (
            icons::BACKUP_TABLE,
            format!("{} selected", plural(count, "table")),
        );
        let next = match self.step {
            0 => Some(Next {
                label: "Configure Export",
                problem: (count == 0)
                    .then(|| "You must select at least 1 table to continue.".to_string()),
            }),
            1 => Some(Next {
                label: "Review & Execute",
                problem: self.problem(cx),
            }),
            _ if self.is_running() => Some(Next {
                label: "Cancel",
                problem: None,
            }),
            _ if self.has_failed() => Some(Next {
                label: "Retry Failed Exports",
                problem: None,
            }),
            _ if self.is_done() => Some(Next {
                label: "Show Files",
                problem: None,
            }),
            _ => Some(Next {
                label: "Run Export",
                problem: None,
            }),
        };
        (Some(info), self.step > 0 && !self.is_running(), next)
    }

    fn problem(&self, cx: &App) -> Option<String> {
        let name = self.name.read(cx).value();
        if name.trim().is_empty() || typed_path(&self.folder, cx).is_none() {
            return Some("Please ensure that all required fields are filled out.".into());
        }
        if name.trim() != export::safe_name(name.trim()) {
            return Some("File name format has letters that files cannot have.".into());
        }
        if !typed_path(&self.folder, cx).is_some_and(|folder| folder.is_dir()) {
            return Some("Output Directory was not found.".into());
        }
        self.options.read(cx).read(cx).err()
    }

    /// The files that will be written. Tables that had the same file name get
    /// a number.
    fn plan(&self, tables: &[Table], cx: &App) -> Vec<BatchFile> {
        let folder = typed_path(&self.folder, cx).unwrap_or_default();
        let ending = self.name.read(cx).value().trim().to_string();
        let extension = self.options.read(cx).format().extension();
        let mut taken = HashSet::new();
        let chosen = tables.iter();
        let chosen = chosen.filter(|table| self.selected.contains(&table.table_ref()));
        let files = chosen.map(|table| {
            let schema = table.schema.as_ref().map(|schema| format!("{schema}_"));
            let name = format!("{}{}", schema.unwrap_or_default(), table.name);
            let name = format!("{}_{ending}", export::safe_name(&name));
            let mut free = name.clone();
            let mut number = 1;
            // Some systems do not tell upper and lower case apart.
            while !taken.insert(free.to_lowercase()) {
                number += 1;
                free = format!("{name}_{number}");
            }
            BatchFile {
                source: Source::Table {
                    table: table.table_ref(),
                    kind: table.kind,
                    filter: Filter::default(),
                },
                path: folder.join(format!("{free}.{extension}")),
                job: Job::Waiting,
                progress: Arc::default(),
            }
        });
        files.collect()
    }
}

impl Workspace {
    fn batch_mut(&mut self, id: i64) -> Option<&mut BatchTab> {
        match self.tool_mut(id)? {
            Tool::Batch(tab) => Some(tab),
            _ => None,
        }
    }

    /// The tables that fit the filters.
    fn batch_tables(&self, tab: &BatchTab, cx: &App) -> Vec<Table> {
        let filter = |input: &Entity<InputState>| input.read(cx).value().trim().to_lowercase();
        let (schema, name) = (filter(&tab.schema_filter), filter(&tab.name_filter));
        let tables = self.session.iter().flat_map(|session| &session.tree.tables);
        let tables = tables.filter(|table| {
            let own = table.schema.as_deref().unwrap_or_default().to_lowercase();
            table.kind == TableKind::Table
                && own.contains(&schema)
                && table.name.to_lowercase().contains(&name)
        });
        tables.map(|table| (**table).clone()).collect()
    }

    pub(crate) fn batch_next(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let tables: Vec<_> = self
            .session
            .iter()
            .flat_map(|session| &session.tree.tables)
            .map(|table| (**table).clone())
            .collect();
        let Some(tab) = self.batch_mut(id) else {
            return;
        };
        match tab.step {
            0 => {
                // Some may be gone since they were chosen.
                let known: HashSet<_> = tables.iter().map(Table::table_ref).collect();
                tab.selected.retain(|table| known.contains(table));
                tab.step = usize::from(!tab.selected.is_empty());
            }
            1 => {
                tab.files = tab.plan(&tables, cx);
                tab.step = 2;
            }
            _ if tab.is_running() => {
                for file in &mut tab.files {
                    file.progress.cancel.cancel();
                    if file.job == Job::Waiting {
                        file.job = Job::Stopped;
                    }
                }
            }
            _ if tab.is_done() => {
                if let Some(file) = tab.files.first() {
                    cx.reveal_path(&file.path);
                }
            }
            _ => {
                let options = tab.options.read(cx).read(cx);
                let folder = typed_path(&tab.folder, cx).unwrap_or_default();
                let Ok(options) = options else {
                    return;
                };
                let left = tab.files.iter_mut();
                for file in left.filter(|file| !matches!(file.job, Job::Done(_))) {
                    file.job = Job::Waiting;
                    file.progress = Arc::default();
                }
                remember_folder(&folder, cx);
                self.next_file(id, options, window, cx);
                self.watch(
                    move |this| match this.tool(id) {
                        Some(Tool::Batch(tab)) => tab.is_running(),
                        _ => false,
                    },
                    window,
                    cx,
                );
            }
        }
    }

    /// Writes one file after the other.
    fn next_file(
        &mut self,
        id: i64,
        options: Options,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(driver) = self.session.as_ref().map(|session| session.driver.clone()) else {
            return;
        };
        let Some(tab) = self.batch_mut(id) else {
            return;
        };
        let Some(index) = tab.files.iter().position(|file| file.job == Job::Waiting) else {
            let (done, failed) = (tab.is_done(), tab.has_failed());
            if done {
                let text = "All Tables Have Been Successfully Exported";
                self.toast(Tone::Success, text, window, cx);
            } else if failed {
                self.toast(Tone::Danger, "Batch Export Failed.", window, cx);
            }
            return;
        };
        let file = &mut tab.files[index];
        file.job = Job::Running;
        let export = Export {
            source: file.source.clone(),
            options: options.clone(),
            path: file.path.clone(),
        };
        let work = export::run(driver, export, file.progress.clone());
        let done = move |this: &mut Self, result, window: &mut Window, cx: &mut Context<Self>| {
            let Some(file) = this.batch_mut(id).and_then(|tab| tab.files.get_mut(index)) else {
                return;
            };
            file.job = match result {
                Ok(Outcome::Done(rows)) => Job::Done(plural(rows as usize, "row")),
                Ok(Outcome::Aborted) => Job::Stopped,
                Err(error) => Job::Failed(error),
            };
            this.next_file(id, options, window, cx);
        };
        self.run(work, done, window, cx);
    }

    pub(crate) fn render_batch(
        &self,
        id: i64,
        tab: &BatchTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match tab.step {
            0 => self.render_batch_tables(id, tab, window, cx),
            1 => self.render_batch_options(id, tab, window, cx),
            _ => self.render_batch_files(tab, cx),
        }
    }

    fn render_batch_tables(
        &self,
        id: i64,
        tab: &BatchTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tables = self.batch_tables(tab, cx);
        let has_schemas = tables.iter().any(|table| table.schema.is_some())
            || !tab.schema_filter.read(cx).value().is_empty();
        let all = !tables.is_empty()
            && tables
                .iter()
                .all(|table| tab.selected.contains(&table.table_ref()));
        let shown: Vec<_> = tables.iter().map(Table::table_ref).collect();
        let toggle_all = checkbox("batch-all", "Select all", all, cx)
            .flex_none()
            .w(z(110.))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(tab) = this.batch_mut(id) {
                    for table in &shown {
                        match all {
                            true => tab.selected.remove(table),
                            false => tab.selected.insert(table.clone()),
                        };
                    }
                }
                cx.notify();
            }))
            .seen();
        let schema = has_schemas.then(|| {
            let field = text_field("batch-schema", &tab.schema_filter, None, window, cx);
            div().flex_none().w(relative(0.3)).child(field)
        });
        let name = text_field("batch-name", &tab.name_filter, None, window, cx);
        let count = tables.len();
        let line_color = Hsla::from(theme(cx).palette.gray.alpha(3));
        let rows = uniform_list(
            "batch-tables",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let Some(Tool::Batch(tab)) = this.tool(id) else {
                    return vec![];
                };
                let rows = range.filter_map(|index| {
                    let table = tables.get(index)?;
                    let key = table.table_ref();
                    let on = tab.selected.contains(&key);
                    let label = SharedString::from(table.name.clone());
                    let row = div()
                        .flex()
                        .w_full()
                        .items_center()
                        .h(z(34.))
                        .gap(r(0.6))
                        .border_b_1()
                        .border_color(line_color)
                        .child(
                            checkbox(("batch-table", index), label, on, cx)
                                .flex_1()
                                .h_full()
                                .min_w(px(0.))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(tab) = this.batch_mut(id)
                                        && !tab.selected.remove(&key)
                                    {
                                        tab.selected.insert(key.clone());
                                    }
                                    cx.notify();
                                }))
                                .seen(),
                        )
                        .children(
                            table
                                .schema
                                .clone()
                                .map(|schema| note(schema, cx).flex_none()),
                        );
                    Some(row.into_any_element())
                });
                rows.collect()
            }),
        )
        .flex_1()
        .min_h(px(0.));
        let empty = (count == 0).then(|| note("No tables", cx).py(r(1.)));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(r(0.6))
                    .pb(r(0.6))
                    .child(toggle_all)
                    .children(schema)
                    .child(div().flex_1().child(name)),
            )
            .children(empty)
            .child(rows)
            .into_any_element()
    }

    fn render_batch_options(
        &self,
        id: i64,
        tab: &BatchTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = tab.selected.len();
        let info = match count {
            1 => "1 file will be created, one for each table exported".to_string(),
            _ => format!("{count} files will be created, one for each table exported"),
        };
        let format = tab.options.read(cx).format();
        let ending = tab.name.read(cx).value().trim().to_string();
        let example = format!("{{table name}}_{ending}.{}", format.extension());
        let name = text_field("batch-file-name", &tab.name, None, window, cx);
        let choose = move |this: &mut Self, format, _: &mut Window, cx: &mut Context<Self>| {
            if let Some(tab) = this.batch_mut(id) {
                tab.options
                    .update(cx, |options, cx| options.set_format(format, cx));
            }
        };
        let format = self.format_select("batch-format", format, &FileFormat::ALL, choose, cx);
        let folder = self.path_field("batch-folder", &tab.folder, Pick::Folder, window, cx);
        let files = card("File Options", cx)
            .child(alert(Tone::Info, Some(icons::INFO_OUTLINE), info, cx))
            .child(line(labeled("File name format", name)))
            .child(note(format!("Files are named {example}"), cx))
            .child(line(labeled("Format", format)))
            .child(line(labeled("Output Directory", folder)));
        let advanced = card("Advanced Export Options", cx).child(tab.options.clone());
        scroll("batch-options", [files, advanced])
    }

    fn render_batch_files(&self, tab: &BatchTab, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme(cx);
        let palette = &theme.palette;
        let heading = if tab.is_running() {
            "Running exports...".to_string()
        } else if tab.is_done() {
            "All Export processes completed".into()
        } else if tab.has_failed() {
            "Batch Export Failed.".into()
        } else {
            format!("Ready to export {}", plural(tab.files.len(), "table"))
        };
        let rows = tab.files.iter().enumerate().map(|(index, file)| {
            let (text, color) = match &file.job {
                Job::Waiting => ("Pending".to_string(), palette.gray.solid(10)),
                Job::Running => (file.progress.text(), palette.gray.solid(11)),
                Job::Done(rows) => (format!("Completed ({rows})"), palette.green.solid(11)),
                Job::Failed(_) => ("Failed".into(), palette.red.solid(11)),
                Job::Stopped => ("Canceled".into(), palette.orange.solid(11)),
            };
            let error = match &file.job {
                Job::Failed(error) => Some(error_box(("batch-error", index), error.clone(), cx)),
                _ => None,
            };
            let running = file.job == Job::Running;
            let path = file
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            div()
                .flex()
                .flex_none()
                .flex_col()
                .py(r(0.5))
                .border_b_1()
                .border_color(Hsla::from(palette.gray.alpha(3)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(r(0.8))
                        .child(div().child(file.source.name().to_string()))
                        .child(note(path, cx).flex_1().min_w(px(0.)).truncate())
                        .child(
                            div()
                                .id(("batch-state", index))
                                .aria_label(text.clone())
                                .text_color(Hsla::from(color))
                                .child(text)
                                .seen(),
                        ),
                )
                .when(running, |this| {
                    this.child(div().mt(r(0.4)).child(progress_bar(
                        ("batch-progress", index),
                        file.progress.part(),
                        cx,
                    )))
                })
                .children(error)
        });
        let heading = div()
            .id("batch-heading")
            .aria_label(heading.clone())
            .flex_none()
            .text_size(r(1.05))
            .font_weight(FontWeight::MEDIUM)
            .child(heading)
            .seen();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .child(heading)
            .child(
                div()
                    .id("batch-files")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }
}

/// Boxes below each other that scroll together.
pub(crate) fn scroll(
    id: &'static str,
    children: impl IntoIterator<Item = impl IntoElement>,
) -> AnyElement {
    div()
        .id(id)
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .gap(r(1.))
        .pb(r(1.5))
        .overflow_y_scroll()
        .children(
            children
                .into_iter()
                .map(|child| div().flex_none().child(child)),
        )
        .into_any_element()
}
