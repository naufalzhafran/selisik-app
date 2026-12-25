//! The tabs that save a whole database to a file and read it back.

use crate::backup::{self, Command, Content, FileKind, Log};
use crate::export::{PartFile, safe_name};
use crate::overlay::{Item, kind_name};
use crate::tools::{
    Job, Next, Pick, Tool, fact, file_time, line, note, output_folder, remember_folder, typed_path,
};
use crate::{State, Workspace};
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::{ConnectionKind, SavedConnection};
use selisik_db::sql::Dialect;
use selisik_db::{CancellationToken, Driver, QueryOptions};
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How many lines of the output are shown.
const LINES: usize = 300;

pub(crate) struct BackupTab {
    /// Whether it reads a backup.
    restore: bool,
    pub step: usize,
    pub job: Job,
    connection: ConnectionKind,
    database: String,
    kind: FileKind,
    content: Content,
    /// Drops what is there first.
    clean: bool,
    name: Entity<InputState>,
    folder: Entity<InputState>,
    /// The file to restore.
    file: Entity<InputState>,
    program: Entity<InputState>,
    error: Option<String>,
    plan: Option<Plan>,
    replaces: bool,
    log: Log,
    scroll: ScrollHandle,
    cancel: CancellationToken,
    read_only: bool,
}

/// What the last step does.
#[derive(Clone)]
struct Plan {
    kind: FileKind,
    path: PathBuf,
    /// `None` if the app does it itself.
    program: Option<PathBuf>,
    content: Content,
    clean: bool,
}

impl Plan {
    fn command(
        &self,
        restore: bool,
        connection: &SavedConnection,
        database: &str,
        path: &Path,
    ) -> Option<Command> {
        let program = self.program.clone()?;
        Some(match restore {
            true => backup::restore(program, connection, database, self.kind, self.clean, path),
            false => backup::dump(program, connection, database, self.kind, self.content, path),
        })
    }
}

impl Drop for BackupTab {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl BackupTab {
    pub const STEPS: [&'static str; 2] = ["Configure", "Review & Execute"];

    pub fn back(&mut self) -> &mut usize {
        self.job = Job::Waiting;
        &mut self.step
    }

    pub fn status(&self, cx: &App) -> (Option<(char, String)>, bool, Option<Next>) {
        let run = if self.restore {
            "Run Restore"
        } else {
            "Run Backup"
        };
        let (label, problem) = match (self.step, &self.job) {
            (0, _) if self.restore && self.read_only => (
                "Review & Execute",
                Some("The connection is read-only".to_string()),
            ),
            (0, _) => {
                let empty = self.restore && self.file.read(cx).value().trim().is_empty();
                (
                    "Review & Execute",
                    empty.then(|| "No file is chosen".into()),
                )
            }
            (_, Job::Running) => ("Cancel", None),
            (_, Job::Done(_)) if self.restore => (run, None),
            (_, Job::Done(_)) => ("Show File", None),
            (_, Job::Waiting) => (run, None),
            _ => ("Try Again", None),
        };
        let info = (icons::STORAGE, self.database.clone());
        let back = self.step > 0 && self.job != Job::Running;
        (Some(info), back, Some(Next { label, problem }))
    }

    /// What was filled in, or what is wrong with it.
    fn plan(&self, cx: &App) -> Result<Plan, String> {
        let (kind, path) = if self.restore {
            let path = typed_path(&self.file, cx).filter(|path| path.is_file());
            let path = path.ok_or("The file was not found")?;
            let kind = FileKind::read(&path).map_err(|error| error.to_string())?;
            let fits = match kind {
                FileKind::Archive => self.connection == ConnectionKind::Postgres,
                FileKind::Database => self.connection == ConnectionKind::Sqlite,
                FileKind::Script => true,
            };
            if !fits {
                let (file, name) = (kind.name(), kind_name(self.connection));
                return Err(format!(
                    "The file is of the kind {file}, which is not for {name}"
                ));
            }
            (kind, path)
        } else {
            let name = self.name.read(cx).value().trim().to_string();
            if name.is_empty() || name != safe_name(&name) {
                return Err("File Name is empty or has letters that files cannot have".into());
            }
            let folder = typed_path(&self.folder, cx).filter(|folder| folder.is_dir());
            (
                self.kind,
                folder.ok_or("Output Directory was not found")?.join(name),
            )
        };
        let names = backup::programs(self.connection, kind, self.restore);
        let program = match (names, typed_path(&self.program, cx)) {
            ([], _) => None,
            (_, Some(program)) if program.is_file() => Some(program),
            (_, Some(_)) => return Err("The program was not found".into()),
            ([first, ..], None) => match backup::find_program(names) {
                Some(program) => Some(program),
                None => {
                    let client = match self.connection {
                        ConnectionKind::Postgres => "PostgreSQL",
                        ConnectionKind::Mariadb => "MariaDB",
                        _ => "MySQL",
                    };
                    return Err(format!(
                        "{first} was not found. It comes with the {client} client programs. \
                         If it is installed, choose it under Program."
                    ));
                }
            },
        };
        if program.is_some() && self.database.is_empty() {
            return Err("No database is chosen in the sidebar".into());
        }
        Ok(Plan {
            kind,
            path,
            program,
            content: self.content,
            clean: self.clean,
        })
    }
}

/// All that the last step needs.
struct Work {
    restore: bool,
    plan: Plan,
    connection: SavedConnection,
    database: String,
    driver: Arc<dyn Driver>,
    private_dir: PathBuf,
    log: Log,
    cancel: CancellationToken,
}

/// Does the work of the last step. Returns `false` if it was stopped.
async fn work(work: Work) -> Result<bool, String> {
    let Work {
        restore,
        plan,
        connection,
        database,
        driver,
        private_dir,
        log,
        cancel,
    } = work;
    let show = |error: selisik_db::Error| error.to_string();
    if restore {
        if let Some(command) = plan.command(true, &connection, &database, &plan.path) {
            return backup::run(command, private_dir, log, cancel).await;
        }
        if plan.kind == FileKind::Database {
            driver.restore_file(&plan.path).await.map_err(show)?;
        } else {
            let sql = tokio::fs::read_to_string(&plan.path).await;
            let sql = sql.map_err(|error| error.to_string())?;
            driver.run_in_transaction(&sql, None).await.map_err(show)?;
        }
        return Ok(true);
    }
    // A backup that did not end well leaves no file.
    let (part, file) = PartFile::create(&plan.path).map_err(|error| error.to_string())?;
    drop(file);
    let done = match plan.command(false, &connection, &database, part.part()) {
        Some(command) => backup::run(command, private_dir, log, cancel).await?,
        None => {
            let path = Dialect::Sqlite.text(&part.part().to_string_lossy());
            let sql = format!("VACUUM INTO {path}");
            driver
                .run(&sql, &QueryOptions::default())
                .await
                .map_err(show)?;
            true
        }
    };
    if done {
        part.keep().map_err(|error| error.to_string())?;
    }
    Ok(done)
}

impl Workspace {
    pub(crate) fn new_backup(
        &self,
        restore: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> BackupTab {
        let session = self.session.as_ref();
        let connection = session.map_or(ConnectionKind::Sqlite, |session| session.connection.kind);
        let database = session
            .and_then(|session| session.database.clone())
            .unwrap_or_default();
        // The database is a file there.
        let database = match connection {
            ConnectionKind::Sqlite => {
                let name = Path::new(&database).file_name().unwrap_or_default();
                name.to_string_lossy().into_owned()
            }
            _ => database,
        };
        let kind = FileKind::of(connection)[0];
        let stem = match connection {
            ConnectionKind::Sqlite => database
                .rsplit_once('.')
                .map_or(&*database, |(stem, _)| stem),
            _ => &database,
        };
        let name = format!("{}_{}.{}", safe_name(stem), file_time(cx), kind.extension());
        let folder = output_folder(cx);
        BackupTab {
            restore,
            step: 0,
            job: Job::Waiting,
            connection,
            kind,
            content: Content::All,
            clean: false,
            name: cx.new(|cx| InputState::new(window, cx).default_value(name)),
            folder: cx.new(|cx| InputState::new(window, cx).default_value(folder)),
            file: {
                let file = cx.new(|cx| InputState::new(window, cx));
                cx.observe(&file, |_, _, cx| cx.notify()).detach();
                file
            },
            program: cx.new(|cx| InputState::new(window, cx).placeholder("Found automatically")),
            database,
            error: None,
            plan: None,
            replaces: false,
            log: Log::default(),
            scroll: ScrollHandle::new(),
            cancel: CancellationToken::new(),
            read_only: session.is_some_and(|session| session.driver.read_only()),
        }
    }

    fn backup_mut(&mut self, id: i64) -> Option<&mut BackupTab> {
        match self.tool_mut(id)? {
            Tool::Backup(tab) => Some(tab),
            _ => None,
        }
    }

    pub(crate) fn backup_next(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.backup_mut(id) else {
            return;
        };
        match (tab.step, &tab.job) {
            (0, _) => match tab.plan(cx) {
                Ok(plan) => {
                    tab.replaces = !tab.restore && plan.path.exists();
                    (tab.plan, tab.error) = (Some(plan), None);
                    (tab.step, tab.job) = (1, Job::Waiting);
                    tab.log = Log::default();
                }
                Err(error) => tab.error = Some(error),
            },
            (_, Job::Running) => tab.cancel.cancel(),
            (_, Job::Done(_)) if !tab.restore => {
                if let Some(plan) = &tab.plan {
                    cx.reveal_path(&plan.path);
                }
            }
            _ if tab.restore => {
                let text = format!(
                    "This changes the database {}, and can replace or delete what is in it. \
                     It cannot be undone.",
                    tab.database
                );
                let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    this.run_backup(id, window, cx);
                };
                self.confirm("Restore this backup?", text, "Restore", run, window, cx);
            }
            _ => self.run_backup(id, window, cx),
        }
    }

    fn run_backup(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        let (driver, connection) = (session.driver.clone(), session.connection.clone());
        let private_dir = State::get(cx).data_dir.clone();
        let Some(tab) = self.backup_mut(id) else {
            return;
        };
        let Some(plan) = tab.plan.clone() else {
            return;
        };
        (tab.job, tab.log, tab.cancel) = (Job::Running, Log::default(), CancellationToken::new());
        let restore = tab.restore;
        let work = work(Work {
            restore,
            plan: plan.clone(),
            connection,
            database: tab.database.clone(),
            driver,
            private_dir,
            log: tab.log.clone(),
            cancel: tab.cancel.clone(),
        });
        if let Some(folder) = plan.path.parent().filter(|_| !restore) {
            remember_folder(folder, cx);
        }
        let done = move |this: &mut Self,
                         result: Result<bool, String>,
                         window: &mut Window,
                         cx: &mut Context<Self>| {
            let what = if restore { "Restore" } else { "Backup" };
            let finished = matches!(result, Ok(true));
            if let Some(tab) = this.backup_mut(id) {
                tab.job = match result {
                    Ok(true) => Job::Done(format!("{what} complete")),
                    Ok(false) => Job::Stopped,
                    Err(error) => Job::Failed(error),
                };
            }
            if finished {
                this.toast(Tone::Success, format!("{what} complete"), window, cx);
            }
            // A script that failed may have changed something too.
            if restore {
                this.load_entities(window, cx);
            }
        };
        self.run_in_session(work, done, window, cx);
        self.watch(move |this| this.is_working(&[id]), window, cx);
        cx.notify();
    }

    pub(crate) fn render_backup(
        &self,
        id: i64,
        tab: &BackupTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = match tab.step {
            0 => self.render_backup_form(id, tab, window, cx),
            _ => self.render_backup_review(tab, cx),
        };
        div()
            .id("backup")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .items_center()
            .overflow_y_scroll()
            .pb(r(1.5))
            .child(
                body.w_full()
                    .max_w(z(if tab.step == 0 { 550. } else { 800. })),
            )
            .into_any_element()
    }

    fn render_backup_form(
        &self,
        id: i64,
        tab: &BackupTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let error = tab
            .error
            .clone()
            .map(|error| error_box("backup-error", error, cx));
        let title = match tab.restore {
            true => format!("Restore a backup into {}", tab.database),
            false => format!("Back up {}", tab.database),
        };
        let mut form = card(title, cx).children(error);
        if tab.restore {
            let file = self.path_field("restore-file", &tab.file, Pick::File, window, cx);
            let warning = "A backup can run any command in the database. Restore only files from \
                           a source you trust.";
            form = form
                .child(alert(Tone::Warning, Some(icons::WARNING), warning, cx))
                .child(line(labeled("Backup File", file)));
            if tab.connection == ConnectionKind::Postgres {
                let clean = checkbox(
                    "restore-clean",
                    "Drop existing objects first",
                    tab.clean,
                    cx,
                )
                .py(r(0.25))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(tab) = this.backup_mut(id) {
                        tab.clean = !tab.clean;
                    }
                    cx.notify();
                }))
                .seen();
                form = form
                    .child(clean)
                    .child(note("For custom archives only", cx));
            }
        } else {
            let name = text_field("backup-name", &tab.name, None, window, cx);
            let folder = self.path_field("backup-folder", &tab.folder, Pick::Folder, window, cx);
            form = form.child(line(labeled("File Name", name)));
            let (now, kinds) = (tab.kind, FileKind::of(tab.connection));
            if kinds.len() > 1 {
                let items = move |_: &Self, _: &mut Window, _: &mut Context<Self>| {
                    let item = |kind: &FileKind| {
                        let kind = *kind;
                        Item::new(kind.name(), move |this, window, cx| {
                            this.set_backup_kind(id, kind, window, cx);
                        })
                        .checked(kind == now)
                    };
                    kinds.iter().map(item).collect()
                };
                let field = self.select("backup-kind", now.name(), items, cx);
                form = form.child(line(labeled("Format", field)));
            }
            if tab.connection != ConnectionKind::Sqlite {
                let now = tab.content;
                let items = move |_: &Self, _: &mut Window, _: &mut Context<Self>| {
                    let item = |content: Content| {
                        Item::new(content.name(), move |this: &mut Self, _, cx| {
                            if let Some(tab) = this.backup_mut(id) {
                                tab.content = content;
                            }
                            cx.notify();
                        })
                        .checked(content == now)
                    };
                    Content::ALL.map(item).into()
                };
                let field = self.select("backup-content", now.name(), items, cx);
                form = form.child(line(labeled("Content", field)));
            }
            form = form.child(line(labeled("Output Directory", folder)));
        }
        if tab.connection != ConnectionKind::Sqlite {
            let program = self.path_field("backup-program", &tab.program, Pick::File, window, cx);
            let names = match (tab.connection, tab.restore) {
                (ConnectionKind::Postgres, true) => "pg_restore for archives, psql for SQL scripts",
                (ConnectionKind::Postgres, false) => "pg_dump, at least as new as the server",
                (_, true) => "mysql or mariadb",
                (_, false) => "mysqldump or mariadb-dump",
            };
            form = form
                .child(line(labeled("Program", program)))
                .child(note(names, cx));
        }
        form
    }

    fn set_backup_kind(
        &mut self,
        id: i64,
        kind: FileKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.backup_mut(id) else {
            return;
        };
        let name = tab.name.read(cx).value().to_string();
        if let Some(stem) = name.strip_suffix(&format!(".{}", tab.kind.extension())) {
            let name = format!("{stem}.{}", kind.extension());
            tab.name
                .update(cx, |input, cx| input.set_value(name, window, cx));
        }
        tab.kind = kind;
        cx.notify();
    }

    fn render_backup_review(&self, tab: &BackupTab, cx: &mut Context<Self>) -> Div {
        let Some((plan, session)) = tab.plan.as_ref().zip(self.session.as_ref()) else {
            return div();
        };
        let palette = &theme(cx).palette;
        let what = if tab.restore { "Restore" } else { "Backup" };
        let mut review = card(format!("Ready for the {}", what.to_lowercase()), cx)
            .child(fact("Database", tab.database.clone(), cx))
            .child(fact("File", plan.path.to_string_lossy().into_owned(), cx))
            .child(fact("Format", plan.kind.name(), cx));
        if tab.replaces && tab.job == Job::Waiting {
            let text = "The file exists already and is replaced.";
            review = review.child(alert(Tone::Warning, Some(icons::WARNING), text, cx));
        }
        let code = |id: &'static str| {
            div()
                .id(id)
                .flex_none()
                .p(r(0.7))
                .rounded(z(6.))
                .bg(Hsla::from(palette.gray.alpha(2)))
                .font_family(crate::home::MONO)
                .text_size(r(0.78))
        };
        let command = plan.command(tab.restore, &session.connection, &tab.database, &plan.path);
        if let Some(command) = command {
            let text = command.text();
            review = review
                .child(note("Command (the password is passed separately)", cx))
                .child(
                    code("backup-command")
                        .aria_label(text.clone())
                        .child(text)
                        .seen(),
                );
        }
        let result = match &tab.job {
            Job::Running => Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(r(0.4))
                    .child(note(format!("{what} is running"), cx))
                    .child(progress_bar("tool-progress", None, cx))
                    .into_any_element(),
            ),
            job => crate::tools::render_job(job, &Arc::default(), what, cx),
        };
        let lines = tab.log.lines();
        let from = lines.len().saturating_sub(LINES);
        if tab.job == Job::Running {
            tab.scroll.scroll_to_bottom();
        }
        let log = (!lines.is_empty()).then(|| {
            code("backup-log")
                .max_h(z(260.))
                .overflow_y_scroll()
                .track_scroll(&tab.scroll)
                .children(lines[from..].iter().cloned().map(|line| div().child(line)))
        });
        review.children(result).children(log)
    }
}
