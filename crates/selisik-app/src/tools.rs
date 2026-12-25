//! What the tabs for exports, imports and backups have in common: steps with
//! buttons in the status bar, and fields for files.

use crate::batch::BatchTab;
use crate::export::{FileFormat, Options, Progress};
use crate::importing::ImportTab;
use crate::saving::BackupTab;
use crate::{State, Workspace};
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::ConnectionKind;
use selisik_core::tab::TabKind;
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The tools that were shown, by the id of their tab.
pub(crate) enum Tool {
    Batch(BatchTab),
    Import(Box<ImportTab>),
    Backup(BackupTab),
}

/// Where background work is.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Job {
    #[default]
    Waiting,
    Running,
    /// With what to tell about it.
    Done(String),
    Failed(String),
    Stopped,
}

/// The main button of a step, and why it is off.
pub(crate) struct Next {
    pub label: &'static str,
    pub problem: Option<String>,
}

/// How rows are written, in the dialog for one table and the tab for many.
pub(crate) struct OptionsForm {
    format: FileFormat,
    delimiter: Entity<InputState>,
    header: bool,
    pretty: bool,
    schema: bool,
    create_table: bool,
    keep_order: bool,
    chunk: Entity<InputState>,
    delete_on_abort: bool,
}

impl OptionsForm {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let Options {
            format,
            delimiter,
            header,
            pretty,
            schema,
            create_table,
            keep_order,
            chunk,
            delete_on_abort,
        } = Options::default();
        Self {
            format,
            delimiter: cx.new(|cx| InputState::new(window, cx).default_value(delimiter)),
            header,
            pretty,
            schema,
            create_table,
            keep_order,
            chunk: cx.new(|cx| InputState::new(window, cx).default_value(chunk.to_string())),
            delete_on_abort,
        }
    }

    pub fn format(&self) -> FileFormat {
        self.format
    }

    pub fn set_format(&mut self, format: FileFormat, cx: &mut Context<Self>) {
        self.format = format;
        cx.notify();
    }

    /// The options, or what is wrong with them.
    pub fn read(&self, cx: &App) -> Result<Options, String> {
        let chunk = self.chunk.read(cx).value().trim().parse();
        let chunk = chunk.ok().filter(|chunk| (1..=100_000).contains(chunk));
        let delimiter = tab_letter(&self.delimiter.read(cx).value());
        if delimiter.is_empty() && self.format == FileFormat::Csv {
            return Err("Field Delimitor cannot be empty".into());
        }
        Ok(Options {
            format: self.format,
            delimiter,
            header: self.header,
            pretty: self.pretty,
            schema: self.schema,
            create_table: self.create_table,
            keep_order: self.keep_order,
            chunk: chunk.ok_or("Chunk size has to be a number from 1 to 100,000")?,
            delete_on_abort: self.delete_on_abort,
        })
    }
}

/// A tab cannot be typed into a field, so it can be written as `\t`.
pub(crate) fn tab_letter(text: &str) -> String {
    text.replace("\\t", "\t")
}

type Flag = fn(&mut OptionsForm) -> &mut bool;

impl Render for OptionsForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let flag = |id: &'static str,
                    label: &'static str,
                    on: bool,
                    flag: Flag,
                    cx: &mut Context<Self>| {
            checkbox(id, label, on, cx)
                .py(r(0.25))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let on = flag(this);
                    *on = !*on;
                    cx.notify();
                }))
                .seen()
        };
        let mut rows = Vec::new();
        match self.format {
            FileFormat::Csv => {
                let field = text_field("export-delimiter", &self.delimiter, None, window, cx);
                rows.push(line(labeled("Field Delimitor", field)));
                rows.push(flag(
                    "export-header",
                    "Include Header",
                    self.header,
                    |form| &mut form.header,
                    cx,
                ));
            }
            FileFormat::Json => {
                rows.push(flag(
                    "export-pretty",
                    "Pretty-print",
                    self.pretty,
                    |form| &mut form.pretty,
                    cx,
                ));
            }
            FileFormat::JsonLines => {}
            FileFormat::Sql => {
                rows.push(flag(
                    "export-schema",
                    "Include Table Schema (If Applicable)",
                    self.schema,
                    |form| &mut form.schema,
                    cx,
                ));
                rows.push(flag(
                    "export-create",
                    "Create Table Before Inserting",
                    self.create_table,
                    |form| &mut form.create_table,
                    cx,
                ));
                rows.push(flag(
                    "export-order",
                    "Preserve Column Order",
                    self.keep_order,
                    |form| &mut form.keep_order,
                    cx,
                ));
            }
        }
        let chunk = text_field("export-chunk", &self.chunk, None, window, cx);
        rows.push(line(labeled("Chunk size", chunk)));
        rows.push(flag(
            "export-delete",
            "Delete file on abort/error",
            self.delete_on_abort,
            |form| &mut form.delete_on_abort,
            cx,
        ));
        div().flex().flex_col().children(rows)
    }
}

/// Keeps a field at its own height in a column.
pub(crate) fn line(field: impl IntoElement) -> AnyElement {
    div().flex().flex_none().child(field).into_any_element()
}

pub(crate) fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    let muted = Hsla::from(theme(cx).palette.gray.solid(10));
    div()
        .text_size(r(0.85))
        .text_color(muted)
        .child(text.into())
}

/// A name and its value, in a list.
pub(crate) fn fact(name: &'static str, value: impl Into<SharedString>, cx: &App) -> AnyElement {
    let value = value.into();
    div()
        .id(name)
        .aria_label(format!("{name}: {value}"))
        .flex()
        .flex_none()
        .py(r(0.2))
        .text_size(r(0.85))
        .child(note(name, cx).flex_none().w(z(140.)))
        .child(div().flex_1().min_w(px(0.)).child(value))
        .seen()
}

/// The path as the user typed it, with `~` for their folder.
pub(crate) fn typed_path(input: &Entity<InputState>, cx: &App) -> Option<PathBuf> {
    let text = input.read(cx).value().trim().to_string();
    if text.is_empty() {
        return None;
    }
    let rest = text.strip_prefix("~/").or(text.strip_prefix("~\\"));
    match rest.and_then(|rest| Some(std::env::home_dir()?.join(rest))) {
        Some(path) => Some(path),
        None => Some(text.into()),
    }
}

/// The folder for new files: the last one, or the one for downloads.
pub(crate) fn output_folder(cx: &App) -> String {
    let last = &State::get(cx).settings().last_export_path;
    if !last.is_empty() && Path::new(last).is_dir() {
        return last.clone();
    }
    let home = std::env::home_dir().unwrap_or_default();
    let downloads = home.join("Downloads");
    let folder = if downloads.is_dir() { downloads } else { home };
    folder.to_string_lossy().into_owned()
}

pub(crate) fn remember_folder(folder: &Path, cx: &mut App) {
    let folder = folder.to_string_lossy().into_owned();
    if State::get(cx).settings().last_export_path != folder {
        State::update_settings(cx, |settings| settings.last_export_path = folder);
    }
}

/// The time for the name of a file.
pub(crate) fn file_time(cx: &App) -> String {
    let time = State::get(cx).database.local_time();
    time.unwrap_or_else(|error| {
        tracing::warn!("The local time is not known: {error}");
        String::new()
    })
}

/// Which file or folder a button asks for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pick {
    File,
    Folder,
}

impl Workspace {
    pub(crate) fn tool(&self, id: i64) -> Option<&Tool> {
        self.session.as_ref()?.tools.get(&id)
    }

    pub(crate) fn tool_mut(&mut self, id: i64) -> Option<&mut Tool> {
        self.session.as_mut()?.tools.get_mut(&id)
    }

    pub(crate) fn active_tool(&self) -> Option<(i64, &Tool)> {
        let id = self.tabs()?.current()?.id;
        Some((id, self.tool(id)?))
    }

    /// Fills the active tab when it is shown first.
    pub(crate) fn prepare_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        let Some(tab) = session.tabs.current() else {
            return;
        };
        if session.tools.contains_key(&tab.id) || session.connection.kind == ConnectionKind::Redis {
            return;
        }
        let (id, tab) = (tab.id, tab.clone());
        let tool = match tab.kind {
            TabKind::ImportExport => Tool::Batch(BatchTab::new(window, cx)),
            TabKind::ImportTable => Tool::Import(Box::new(self.new_import(&tab, window, cx))),
            TabKind::Backup => Tool::Backup(self.new_backup(false, window, cx)),
            TabKind::Restore => Tool::Backup(self.new_backup(true, window, cx)),
            _ => return,
        };
        if let Some(session) = &mut self.session {
            session.tools.insert(id, tool);
        }
        cx.notify();
    }

    /// A field for a path, with a button that opens the system's dialog.
    pub(crate) fn path_field(
        &self,
        id: &'static str,
        input: &Entity<InputState>,
        pick: Pick,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let target = input.clone();
        let choose = button(
            SharedString::from(format!("{id}-choose")),
            "Choose",
            ButtonKind::Flat,
            cx,
        )
        .on_click(cx.listener(move |_, _, window, cx| {
            let target = target.clone();
            let paths = cx.prompt_for_paths(PathPromptOptions {
                files: pick == Pick::File,
                directories: pick == Pick::Folder,
                multiple: false,
                prompt: Some("Choose".into()),
            });
            cx.spawn_in(window, async move |_, cx| {
                if let Ok(Ok(Some(paths))) = paths.await
                    && let Some(path) = paths.into_iter().next()
                {
                    let text = path.to_string_lossy().into_owned();
                    let set = target.update_in(cx, |input, window, cx| {
                        input.set_value(text, window, cx);
                    });
                    set.ok();
                }
            })
            .detach();
        }));
        field_with_buttons(id, input, vec![choose], window, cx)
    }

    /// Draws again while work goes on, so that its progress is seen.
    pub(crate) fn watch(
        &self,
        goes_on: impl Fn(&Self) -> bool + 'static,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let more = this.update(cx, |this, cx| {
                    cx.notify();
                    goes_on(this)
                });
                if !matches!(more, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn render_tool(
        &self,
        id: i64,
        tool: &Tool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (titles, step, body) = match tool {
            Tool::Batch(tab) => (
                &BatchTab::STEPS[..],
                tab.step,
                self.render_batch(id, tab, window, cx),
            ),
            Tool::Import(tab) => (
                &ImportTab::STEPS[..],
                tab.step,
                self.render_import(id, tab, window, cx),
            ),
            Tool::Backup(tab) => (
                &BackupTab::STEPS[..],
                tab.step,
                self.render_backup(id, tab, window, cx),
            ),
        };
        let theme = theme(cx);
        let primary = Hsla::from(theme.palette.primary.solid(9));
        let quiet = Hsla::from(theme.palette.gray.alpha(4));
        let muted = Hsla::from(theme.palette.gray.solid(10));
        let steps = titles.iter().enumerate().map(|(index, title)| {
            let reached = index <= step;
            div()
                .id(("step", index))
                .role(Role::Tab)
                .aria_label(*title)
                .aria_selected(index == step)
                .flex_1()
                .max_w(z(220.))
                .text_center()
                .text_size(r(0.85))
                .when(index != step, |this| this.text_color(muted))
                .when(index == step, |this| this.font_weight(FontWeight::MEDIUM))
                .child(*title)
                .child(div().mt(r(0.4)).h(z(4.)).rounded(z(2.)).bg(if reached {
                    primary
                } else {
                    quiet
                }))
                .seen()
        });
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(Hsla::from(theme.background))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_center()
                    .gap(r(1.))
                    .px(r(1.5))
                    .py(r(1.))
                    .children(steps),
            )
            .child(
                div().flex().flex_1().min_h(px(0.)).justify_center().child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .max_w(z(992.))
                        .h_full()
                        .min_h(px(0.))
                        .px(r(1.5))
                        .child(body),
                ),
            )
            .into_any_element()
    }

    /// The buttons that go through the steps.
    pub(crate) fn render_tool_status(
        &self,
        id: i64,
        tool: &Tool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (info, back, next) = match tool {
            Tool::Batch(tab) => tab.status(cx),
            Tool::Import(tab) => tab.status(cx),
            Tool::Backup(tab) => tab.status(cx),
        };
        let info = info.map(|(glyph, text)| {
            div()
                .id("tool-info")
                .aria_label(text.clone())
                .flex()
                .items_center()
                .gap(r(0.3))
                .child(icon(glyph).text_size(z(16.)))
                .child(text)
                .seen()
        });
        let back = back.then(|| {
            small(button("tool-back", "Back", ButtonKind::Flat, cx))
                .on_click(cx.listener(move |this, _, window, cx| this.tool_back(id, window, cx)))
                .seen()
        });
        let next = next.map(|next| {
            let off = next.problem.is_some();
            small(button("tool-next", next.label, ButtonKind::Primary, cx))
                .when_some(next.problem, |this, problem| {
                    this.opacity(0.5).tooltip(tooltip(problem))
                })
                .when(!off, |this| {
                    this.on_click(cx.listener(move |this, _, window, cx| {
                        this.tool_next(id, window, cx);
                    }))
                })
                .seen()
        });
        let buttons = div()
            .flex()
            .items_center()
            .gap(r(0.4))
            .children(back)
            .children(next);
        let mut items: Vec<_> = info.into_iter().collect();
        items.push(div().flex_1().into_any_element());
        items.push(buttons.into_any_element());
        items
    }

    fn tool_next(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        match self.tool(id) {
            Some(Tool::Batch(_)) => self.batch_next(id, window, cx),
            Some(Tool::Import(_)) => self.import_next(id, window, cx),
            Some(Tool::Backup(_)) => self.backup_next(id, window, cx),
            None => {}
        }
        cx.notify();
    }

    fn tool_back(&mut self, id: i64, _: &mut Window, cx: &mut Context<Self>) {
        let step = match self.tool_mut(id) {
            Some(Tool::Batch(tab)) => tab.back(),
            Some(Tool::Import(tab)) => tab.back(),
            Some(Tool::Backup(tab)) => tab.back(),
            None => return,
        };
        *step = step.saturating_sub(1);
        cx.notify();
    }

    /// What is shown for a tool the database does not have.
    pub(crate) fn render_unsupported(&self, kind: TabKind, cx: &App) -> AnyElement {
        let what = match kind {
            TabKind::Backup => "Backup is",
            TabKind::Restore => "Restore is",
            TabKind::ImportTable => "Data import is",
            TabKind::ErDiagram => "ER Diagram is",
            _ => "Data export is",
        };
        let title = format!("{what} not supported for Redis");
        div()
            .flex()
            .size_full()
            .items_start()
            .justify_center()
            .p(r(2.))
            .bg(Hsla::from(theme(cx).background))
            .child(card(title, cx).max_w(z(550.)))
            .into_any_element()
    }

    pub(crate) fn open_tool(&mut self, kind: TabKind, window: &mut Window, cx: &mut Context<Self>) {
        let title = match kind {
            TabKind::Backup => "Backup",
            TabKind::Restore => "Restore",
            TabKind::ImportTable => "Import Data",
            _ => "Data Export",
        };
        let tab = selisik_core::tab::Tab::new(kind, title);
        self.open_tab(tab, false, window, cx);
    }

    /// The results of work with the connection that is gone do not come.
    pub(crate) fn resume_tools(&mut self) {
        let tools = self
            .session
            .iter_mut()
            .flat_map(|session| session.tools.values_mut());
        for tool in tools {
            let job = match tool {
                // Its results come in any case.
                Tool::Batch(_) => continue,
                Tool::Import(tab) => tab.connection_lost(),
                Tool::Backup(tab) => &mut tab.job,
            };
            if *job == Job::Running {
                *job = Job::Failed("The connection was lost".into());
            }
        }
    }

    /// Whether a tab still works in the background.
    pub(crate) fn is_working(&self, tabs: &[i64]) -> bool {
        tabs.iter().any(|id| match self.tool(*id) {
            Some(Tool::Batch(tab)) => tab.is_running(),
            Some(Tool::Import(tab)) => tab.job == Job::Running,
            Some(Tool::Backup(tab)) => tab.job == Job::Running,
            None => false,
        })
    }
}

/// How work went, with a bar while it goes on.
pub(crate) fn render_job(
    job: &Job,
    progress: &Arc<Progress>,
    what: &'static str,
    cx: &App,
) -> Option<AnyElement> {
    let result = |tone, glyph, text: String| {
        div()
            .id("tool-result")
            .aria_label(text.clone())
            .flex_none()
            .child(alert(tone, Some(glyph), text, cx))
            .seen()
    };
    Some(match job {
        Job::Waiting => return None,
        Job::Running => {
            let text = format!("{what} ({})", progress.text());
            div()
                .flex()
                .flex_none()
                .flex_col()
                .gap(r(0.4))
                .py(r(0.8))
                .child(note(text, cx))
                .child(progress_bar("tool-progress", progress.part(), cx))
                .into_any_element()
        }
        Job::Done(text) => result(Tone::Success, icons::CHECK_CIRCLE, text.clone()),
        Job::Failed(text) => result(Tone::Danger, icons::ERROR_OUTLINE, text.clone()),
        Job::Stopped => result(Tone::Warning, icons::WARNING, format!("{what} was stopped")),
    })
}
