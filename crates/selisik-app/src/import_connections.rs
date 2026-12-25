//! The dialog that imports saved connections from files.

use crate::overlay::{Dialog, Item};
use crate::table::plural;
use crate::{State, Workspace};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection_files::{
    ConnectionFolder, ImportStats, read_connection_directory, read_connection_files,
};
use selisik_core::library::FolderKind;
use selisik_ui::controls::*;
use selisik_ui::icons;
use std::path::PathBuf;

enum Progress {
    Asking,
    Reading,
    Done(ImportStats, Vec<String>),
}

pub(crate) struct ConnectionImport {
    /// Everything in a directory, instead of chosen files.
    directory: bool,
    paths: Vec<PathBuf>,
    parent: Option<i64>,
    preserve_root: bool,
    progress: Progress,
    /// Shows the warnings, not only how many there are.
    expanded: bool,
}

impl ConnectionImport {
    fn new() -> Self {
        Self {
            directory: false,
            paths: vec![],
            parent: None,
            preserve_root: true,
            progress: Progress::Asking,
            expanded: false,
        }
    }
}

impl Workspace {
    pub(crate) fn open_connection_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_dialog(Dialog::Connections(ConnectionImport::new()), window, cx);
    }

    fn connection_import(&mut self) -> Option<&mut ConnectionImport> {
        match &mut self.dialog {
            Some(Dialog::Connections(form)) => Some(form),
            _ => None,
        }
    }

    fn ask_connection_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(directory) = self.connection_import().map(|form| form.directory) else {
            return;
        };
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: !directory,
            directories: directory,
            multiple: !directory,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                this.update(cx, |this, cx| this.set_connection_files(paths, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Chooses what the open dialog imports.
    pub fn set_connection_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if let Some(form) = self.connection_import() {
            form.paths = paths;
        }
        cx.notify();
    }

    pub(crate) fn submit_connection_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.connection_import() else {
            return;
        };
        match form.progress {
            Progress::Asking if !form.paths.is_empty() => {}
            Progress::Done(..) => return self.close_dialog(window, cx),
            _ => return,
        }
        form.progress = Progress::Reading;
        let (paths, directory, parent) = (form.paths.clone(), form.directory, form.parent);
        let keep = directory && form.preserve_root;
        type Read = Result<(ConnectionFolder, Vec<String>), String>;
        let work = async move {
            let read = tokio::task::spawn_blocking(move || {
                let mut warnings = Vec::new();
                let folder = match (directory, paths.first()) {
                    (true, Some(path)) => read_connection_directory(path, &mut warnings)?,
                    _ => read_connection_files(&paths, &mut warnings),
                };
                std::io::Result::Ok((folder, warnings))
            });
            match read.await {
                Ok(read) => read.map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            }
        };
        let done =
            move |this: &mut Self, read: Read, window: &mut Window, cx: &mut Context<Self>| {
                // Closing the dialog cancels.
                if this.connection_import().is_none() {
                    return;
                }
                let saved = read.and_then(|(folder, warnings)| {
                    let database = &State::get(cx).database;
                    let stats = database.import_connections(&folder, parent, keep);
                    Ok((stats.map_err(|error| error.to_string())?, warnings))
                });
                match saved {
                    Ok((stats, warnings)) => {
                        if let Some(form) = this.connection_import() {
                            form.progress = Progress::Done(stats, warnings);
                        }
                        State::library_changed(cx);
                    }
                    Err(error) => {
                        this.close_dialog(window, cx);
                        let text = format!("Error importing connections: {error}");
                        this.toast(Tone::Danger, text, window, cx);
                    }
                }
                cx.notify();
            };
        self.run(work, done, window, cx);
        cx.notify();
    }

    pub(crate) fn render_connection_import(
        &self,
        form: &ConnectionImport,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let close = |label: &'static str, cx: &mut Context<Self>| {
            button("dialog-cancel", label, ButtonKind::Flat, cx)
                .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx)))
                .seen()
        };
        match &form.progress {
            Progress::Asking => {
                let ready = !form.paths.is_empty();
                let import = button("dialog-accept", "Import", ButtonKind::Primary, cx)
                    .when(!ready, |this| this.opacity(0.5))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.submit_connection_import(window, cx);
                    }))
                    .seen();
                let footer = vec![close("Cancel", cx), import];
                (self.render_import_options(form, cx), footer)
            }
            Progress::Reading => {
                let bar = progress_bar("import-progress", None, cx);
                let body = vec![div().child("Importing").into_any_element(), bar];
                (body, vec![close("Cancel", cx)])
            }
            Progress::Done(stats, warnings) => {
                let directories = match stats.directories {
                    1 => "1 directory".into(),
                    count => format!("{count} directories"),
                };
                let connections = plural(stats.connections, "connection");
                let summary = SharedString::from(format!(
                    "Successfully imported {directories} and {connections}"
                ));
                let summary = div()
                    .id("import-summary")
                    .aria_label(summary.clone())
                    .child(summary);
                let mut body = vec![summary.seen()];
                let text =
                    SharedString::from(format!("Generated {}", plural(warnings.len(), "warning")));
                let glyph = match form.expanded {
                    true => icons::EXPAND_MORE,
                    false => icons::CHEVRON_RIGHT,
                };
                let row = div()
                    .id("import-warnings")
                    .aria_label(text.clone())
                    .flex()
                    .items_center()
                    .gap(r(0.25))
                    .when(!warnings.is_empty(), |this| {
                        this.cursor_pointer()
                            .child(icon(glyph).text_size(r(1.25)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(form) = this.connection_import() {
                                    form.expanded = !form.expanded;
                                }
                                cx.notify();
                            }))
                    })
                    .child(text);
                body.push(row.seen());
                if form.expanded {
                    let list = div()
                        .id("import-warning-list")
                        .max_h(r(12.))
                        .overflow_y_scroll()
                        .pl(r(1.5))
                        .children(
                            warnings
                                .iter()
                                .map(|warning| div().mb(r(0.25)).child(format!("• {warning}"))),
                        );
                    body.push(list.into_any_element());
                }
                (body, vec![close("Close", cx)])
            }
        }
    }

    fn render_import_options(
        &self,
        form: &ConnectionImport,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let kinds = [(false, "Individual Files"), (true, "Recursive Directory")];
        let kind = kinds[usize::from(form.directory)].1;
        let choices = move |_: &Self, _: &mut Window, _: &mut Context<Self>| {
            let items = kinds.map(|(directory, name)| {
                Item::new(name, move |this: &mut Self, _, cx| {
                    if let Some(form) = this.connection_import()
                        && form.directory != directory
                    {
                        form.directory = directory;
                        form.paths.clear();
                    }
                    cx.notify();
                })
            });
            items.into()
        };
        let kind = self.select("import-type", kind, choices, cx);
        let chosen = match &*form.paths {
            [] if form.directory => "No directory selected".into(),
            [] => "No files selected".into(),
            [path] => path.display().to_string(),
            paths => format!("{} files", paths.len()),
        };
        let choose = match form.directory {
            true => "Choose Directory",
            false => "Choose Files",
        };
        let files = div()
            .flex()
            .items_center()
            .gap(r(0.5))
            .child(
                field_frame(false, cx)
                    .flex_1()
                    .min_w(px(0.))
                    .px(r(0.75))
                    .child(div().truncate().child(chosen)),
            )
            .child(
                small(button("import-choose", choose, ButtonKind::Flat, cx))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.ask_connection_files(window, cx);
                    }))
                    .seen(),
            );
        let options = self.folder_options(FolderKind::Connections, None);
        let parent = options.iter().find(|(id, ..)| *id == form.parent);
        let parent = parent.map_or("No folder".into(), |(_, name, _)| name.clone());
        let folders = |this: &Self, _: &mut Window, _: &mut Context<Self>| {
            let options = this
                .folder_options(FolderKind::Connections, None)
                .into_iter();
            let items = options.map(|(id, name, depth)| {
                let name = format!("{}{name}", "   ".repeat(depth.saturating_sub(1)));
                Item::new(name, move |this: &mut Self, _, cx| {
                    if let Some(form) = this.connection_import() {
                        form.parent = id;
                    }
                    cx.notify();
                })
            });
            items.collect()
        };
        let parent = self.select("import-parent", parent, folders, cx);
        let about = "This will import connections exported from Beekeeper Studio Cloud";
        let label = if form.directory { "Directory" } else { "Files" };
        let mut body = vec![
            div().child(about).into_any_element(),
            labeled("Import Type", kind).into_any_element(),
            labeled(label, files).into_any_element(),
            labeled("Parent Folder", parent).into_any_element(),
        ];
        if form.directory {
            let hint = "Import Root directory, otherwise import children at the root of the \
                        parent folder";
            let check = checkbox("import-root", "Preserve Root", form.preserve_root, cx)
                .mt(r(0.4))
                .tooltip(tooltip(hint))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(form) = this.connection_import() {
                        form.preserve_root = !form.preserve_root;
                    }
                    cx.notify();
                }));
            body.push(check.seen());
        }
        body
    }
}
