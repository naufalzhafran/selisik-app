//! Exports of one table or query: the dialog, their progress, and downloads
//! of results.

use crate::copy::{Cells, Format, copy};
use crate::export::{self, Export, FileFormat, Outcome, Progress, Source};
use crate::overlay::{Dialog, Item, Run};
use crate::tools::{
    OptionsForm, Pick, file_time, line, output_folder, remember_folder, typed_path,
};
use crate::{State, Workspace};
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::ConnectionKind;
use selisik_core::tab::TabKind;
use selisik_db::{Filter, Table};
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

pub(crate) struct ExportForm {
    source: Source,
    name: Entity<InputState>,
    folder: Entity<InputState>,
    options: Entity<OptionsForm>,
    advanced: bool,
    error: Option<String>,
    /// The file the user was told about, because it is there already.
    replaces: Option<PathBuf>,
}

/// An export that goes on in the background.
pub(crate) struct Running {
    id: u64,
    title: String,
    pub progress: Arc<Progress>,
    hidden: bool,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.progress.cancel.cancel();
    }
}

impl Workspace {
    pub(crate) fn export_table(
        &mut self,
        table: &Table,
        filter: Filter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = Source::Table {
            table: table.table_ref(),
            kind: table.kind,
            filter,
        };
        self.ask_export(source, window, cx);
    }

    /// Exports what a query of the active tab returns.
    pub(crate) fn export_query(
        &mut self,
        sql: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.tabs().and_then(|tabs| tabs.current());
        let name = tab.map_or_else(|| "Query".to_string(), |tab| tab.title.clone());
        self.ask_export(Source::Query { name, sql }, window, cx);
    }

    /// Opens the dialog for an export.
    pub(crate) fn ask_export(
        &mut self,
        source: Source,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let redis = self
            .session
            .as_ref()
            .is_none_or(|session| session.connection.kind == ConnectionKind::Redis);
        if redis {
            let text = "Data export is not supported for Redis";
            return self.toast(Tone::Warning, text, window, cx);
        }
        let name = export::default_name(&source, &file_time(cx));
        let name = format!("{name}.{}", FileFormat::default().extension());
        let folder = output_folder(cx);
        let form = ExportForm {
            source,
            name: cx.new(|cx| InputState::new(window, cx).default_value(name)),
            folder: cx.new(|cx| InputState::new(window, cx).default_value(folder)),
            options: cx.new(|cx| OptionsForm::new(window, cx)),
            advanced: false,
            error: None,
            replaces: None,
        };
        self.open_dialog(Dialog::Export(form), window, cx);
    }

    fn set_export_format(
        &mut self,
        format: FileFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Dialog::Export(form)) = &self.dialog else {
            return;
        };
        let before = form.options.read(cx).format();
        form.options
            .update(cx, |options, cx| options.set_format(format, cx));
        let name = form.name.read(cx).value().to_string();
        if let Some(name) = name.strip_suffix(&format!(".{}", before.extension())) {
            let name = format!("{name}.{}", format.extension());
            form.name
                .update(cx, |input, cx| input.set_value(name, window, cx));
        }
    }

    pub(crate) fn submit_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Export(form)) = &mut self.dialog else {
            return;
        };
        let name = form.name.read(cx).value().trim().to_string();
        let folder = typed_path(&form.folder, cx);
        let options = form.options.read(cx).read(cx);
        let checked = match (options, folder) {
            (Err(error), _) => Err(error),
            _ if name.is_empty() || name != export::safe_name(&name) => {
                Err("File Name is empty or has letters that files cannot have".into())
            }
            (Ok(options), Some(folder)) if folder.is_dir() => Ok((options, folder)),
            _ => Err("Output Directory was not found".to_string()),
        };
        let (options, folder) = match checked {
            Ok(checked) => checked,
            Err(error) => {
                form.error = Some(error);
                return cx.notify();
            }
        };
        let path = folder.join(&name);
        if path.exists() && form.replaces.as_ref() != Some(&path) {
            form.replaces = Some(path);
            form.error = Some(format!("{name} already exists. Run again to replace it."));
            return cx.notify();
        }
        let export = Export {
            source: form.source.clone(),
            options,
            path,
        };
        self.close_dialog(window, cx);
        remember_folder(&folder, cx);
        self.start_export(export, window, cx);
    }

    fn start_export(&mut self, export: Export, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        let driver = session.driver.clone();
        self.next_toast += 1;
        let id = self.next_toast;
        let name = export.source.name().to_string();
        let kind = match export.source {
            Source::Table { .. } => "table",
            Source::Query { .. } => "query",
        };
        let progress = Arc::new(Progress::default());
        self.exports.push(Running {
            id,
            title: format!("Exporting {kind} '{name}'"),
            progress: progress.clone(),
            hidden: false,
        });
        self.watch(
            move |this| this.exports.iter().any(|export| export.id == id),
            window,
            cx,
        );
        let path = export.path.clone();
        let done = move |this: &mut Self, result, window: &mut Window, cx: &mut Context<Self>| {
            this.exports.retain(|export| export.id != id);
            match result {
                Ok(Outcome::Done(_)) => {
                    let show: Run = Rc::new(move |_, _, cx| cx.reveal_path(&path));
                    let text = format!("Export of {name} complete");
                    this.toast_with(Tone::Success, text, vec![("Show", show)], window, cx);
                }
                Ok(Outcome::Aborted) => {
                    this.toast(Tone::Warning, format!("{name} export aborted"), window, cx);
                }
                Err(error) => {
                    let close: Run = Rc::new(|_, _, _| {});
                    let text = format!("Export of {name} failed: {error}");
                    this.toast_with(Tone::Danger, text, vec![("Close", close)], window, cx);
                }
            }
        };
        self.run(export::run(driver, export, progress), done, window, cx);
        cx.notify();
    }

    /// The exports that go on, above the notifications.
    pub(crate) fn render_exports(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = theme(cx);
        let shown = self.exports.iter().filter(|export| !export.hidden);
        let cards = shown.map(|export| {
            let id = export.id;
            let text = format!("({}) {}", export.progress.text(), export.title);
            let cancel = small(button(
                ("export-cancel", id),
                "Cancel",
                ButtonKind::Flat,
                cx,
            ))
            .on_click(cx.listener(move |this, _, _, _| {
                if let Some(export) = this.exports.iter().find(|export| export.id == id) {
                    export.progress.cancel.cancel();
                }
            }))
            .seen();
            let hide = small(button(("export-hide", id), "Hide", ButtonKind::Flat, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(export) = this.exports.iter_mut().find(|export| export.id == id) {
                        export.hidden = true;
                    }
                    cx.notify();
                }))
                .seen();
            div()
                .id(("export", id))
                .aria_label(text.clone())
                .occlude()
                .w(z(320.))
                .p(r(1.))
                .rounded(z(4.))
                .bg(Hsla::from(theme.notif_bg))
                .text_color(Hsla::from(theme.notif_fg))
                .shadow_lg()
                .child(text)
                .child(div().my(r(0.6)).child(progress_bar(
                    ("export-progress", id),
                    export.progress.part(),
                    cx,
                )))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(r(0.4))
                        .child(cancel)
                        .child(hide),
                )
                .seen()
        });
        cards.collect()
    }

    /// A list of the formats to choose from.
    pub(crate) fn format_select(
        &self,
        id: &'static str,
        format: FileFormat,
        formats: &'static [FileFormat],
        choose: impl Fn(&mut Self, FileFormat, &mut Window, &mut Context<Self>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let items = move |_: &Self, _: &mut Window, _: &mut Context<Self>| {
            let item = |other: &FileFormat| {
                let (other, choose) = (*other, choose.clone());
                Item::new(
                    other.name(),
                    move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        choose(this, other, window, cx);
                        cx.notify();
                    },
                )
                .checked(other == format)
            };
            formats.iter().map(item).collect()
        };
        self.select(id, format.name(), items, cx)
    }

    /// The title and the body of the dialog.
    pub(crate) fn render_export_form(
        &self,
        form: &ExportForm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (SharedString, Vec<AnyElement>) {
        let name = form.source.name();
        let (title, intro, many, formats): (_, _, _, &'static [FileFormat]) = match &form.source {
            Source::Table { filter, .. } => (
                match crate::filter::is_empty(filter) {
                    true => format!("Export {name}"),
                    false => format!("Export {name} (Filtered)"),
                },
                "This will export table rows directly to a file.",
                "For tables with many rows, this will run in the background, allowing you to \
                 continue to do other work.",
                &FileFormat::ALL,
            ),
            Source::Query { .. } => (
                format!("Export {name}"),
                "This will run your query and save the results directly to a file.",
                "For queries with many results, this will run in the background, allowing you to \
                 continue to do other work.",
                &FileFormat::ALL[..3],
            ),
        };
        let texts = [intro, "You can choose the format and file name.", many];
        let texts = texts.map(|text| div().mb(r(0.5)).child(text).into_any_element());
        let mut body = Vec::from(texts);
        if let Some(error) = &form.error {
            body.push(error_box("export-error", error.clone(), cx));
        }
        let field = text_field("export-name", &form.name, None, window, cx);
        let name = labeled("File Name", field);
        let format = form.options.read(cx).format();
        let choose = |this: &mut Self, format, window: &mut Window, cx: &mut Context<Self>| {
            this.set_export_format(format, window, cx);
        };
        let field = self.format_select("export-format", format, formats, choose, cx);
        let format = labeled("Format", field).flex_none().w(z(120.));
        let both = div().flex().gap(z(12.)).child(name).child(format);
        body.push(both.into_any_element());
        let field = self.path_field("export-folder", &form.folder, Pick::Folder, window, cx);
        body.push(line(labeled("Output Directory", field)));
        let glyph = match form.advanced {
            true => icons::KEYBOARD_ARROW_DOWN,
            false => icons::KEYBOARD_ARROW_RIGHT,
        };
        body.push(
            div()
                .id("export-advanced")
                .role(Role::Button)
                .aria_label("Advanced Options")
                .aria_expanded(form.advanced)
                .flex()
                .items_center()
                .gap(r(0.2))
                .py(r(0.4))
                .cursor_pointer()
                .text_size(r(0.85))
                .child(icon(glyph).text_size(z(16.)))
                .child("Advanced Options")
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(Dialog::Export(form)) = &mut this.dialog {
                        form.advanced = !form.advanced;
                    }
                    cx.notify();
                }))
                .seen(),
        );
        if form.advanced {
            body.push(form.options.clone().into_any_element());
        }
        (title.into(), body)
    }

    /// The name stands out, and says if only some rows are exported.
    pub(crate) fn export_title(&self, form: &ExportForm, cx: &App) -> AnyElement {
        let theme = theme(cx);
        let filtered = match &form.source {
            Source::Table { filter, .. } => !crate::filter::is_empty(filter),
            Source::Query { .. } => false,
        };
        let beta = badge("beta", cx)
            .bg(Hsla::from(theme.palette.blue.solid(9)))
            .text_color(white());
        div()
            .flex()
            .items_center()
            .gap(r(0.3))
            .child("Export")
            .child(
                div()
                    .min_w(px(0.))
                    .truncate()
                    .text_color(Hsla::from(theme.palette.primary.solid(9)))
                    .child(form.source.name().to_string()),
            )
            .when(filtered, |this| {
                let muted = Hsla::from(theme.palette.gray.solid(10));
                this.child(div().text_color(muted).child("(Filtered)"))
            })
            .child(beta)
            .into_any_element()
    }

    pub(crate) fn many_tables(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dialog(window, cx);
        self.open_tool(TabKind::ImportExport, window, cx);
    }

    /// Asks where to save the rows of a result that were loaded.
    pub(crate) fn download_result(
        &mut self,
        format: Format,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self.active_query();
        let Some(result) = query.and_then(|query| query.results.get(query.selected)) else {
            return;
        };
        let cells = Cells {
            names: result
                .data
                .fields
                .iter()
                .map(|field| field.name.clone())
                .collect(),
            numeric: false,
            rows: result.data.rows.clone(),
        };
        let extension = match format {
            Format::Csv => "csv",
            Format::Excel => "xlsx",
            Format::Json => "json",
            _ => "md",
        };
        let title = self.tabs().and_then(|tabs| tabs.current());
        let title = title.map_or("query_results".into(), |tab| export::file_name(&tab.title));
        let name = format!("{title}-{}.{extension}", file_time(cx));
        let folder = PathBuf::from(output_folder(cx));
        let path = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = path.await {
                this.update_in(cx, |this, window, cx| {
                    this.save_cells(cells, format, path, window, cx);
                })
                .ok();
            }
        })
        .detach();
    }

    fn save_cells(
        &mut self,
        cells: Cells,
        format: Format,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(folder) = path.parent() {
            remember_folder(folder, cx);
        }
        let file = path.clone();
        let work = async move {
            let content = match format {
                Format::Excel => crate::copy::excel(&cells).map_err(std::io::Error::other)?,
                _ => (copy(&cells, format) + "\n").into_bytes(),
            };
            std::fs::write(&file, content)
        };
        let done = move |this: &mut Self, result, window: &mut Window, cx: &mut Context<Self>| {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            match result {
                Ok(()) => {
                    let path = path.clone();
                    let show: Run = Rc::new(move |_, _, cx| cx.reveal_path(&path));
                    let buttons = vec![("Show", show)];
                    this.toast_with(Tone::Success, format!("{name} saved"), buttons, window, cx);
                }
                Err(error) => {
                    let error: std::io::Error = error;
                    let text = format!("{name} could not be saved: {error}");
                    this.toast(Tone::Danger, text, window, cx);
                }
            }
        };
        self.run(work, done, window, cx);
    }

    /// Saves the text of a saved query to a file.
    pub(crate) fn export_saved_query(
        &mut self,
        id: i64,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = State::get(cx).database.saved_query_text(id);
        let Some(text) = self.check(text, window, cx) else {
            return;
        };
        let name = format!("{}.sql", export::safe_name(title));
        let path = cx.prompt_for_new_path(&PathBuf::from(output_folder(cx)), Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = path.await {
                let result = std::fs::write(&path, text);
                this.update_in(cx, |this, window, cx| match result {
                    Ok(()) => this.toast(Tone::Success, "Query exported", window, cx),
                    Err(error) => {
                        let text = format!("The query could not be exported: {error}");
                        this.toast(Tone::Danger, text, window, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }
}
