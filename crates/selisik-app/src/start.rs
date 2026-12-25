//! The first start, and files and links to open.

use crate::overlay::Run;
use crate::{State, Workspace};
use gpui_kit::*;
use selisik_core::Result;
use selisik_core::connection::{ConnectionKind, SavedConnection};
use selisik_core::database::{Database, FILE};
use selisik_core::import::{self, Report};
use selisik_core::tab::{Tab, TabKind};
use selisik_core::url::is_sqlite_path;
use selisik_ui::controls::Tone;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const DEMO: &[u8] = include_bytes!("../assets/demo.db");
const DEMO_QUERY: &str = include_str!("../assets/demo.sql");

/// What the first start did, for the first window to tell.
pub(crate) enum FirstStart {
    Imported(Report),
    Failed(String),
}

/// The open windows, to find one for a file or link.
#[derive(Default)]
pub(crate) struct Windows(Vec<(AnyWindowHandle, WeakEntity<Workspace>)>);

impl Global for Windows {}

/// Fills a new data folder: with the data of the Electron app if there is any,
/// else with the demo. Returns nothing if the folder is not new.
pub(crate) fn fill(data_dir: &Path, old_dir: Option<&Path>) -> Option<FirstStart> {
    if data_dir.join(FILE).exists() {
        return None;
    }
    let mut first = None;
    if let Some(old_dir) = old_dir.filter(|dir| dir.join("app.db").is_file()) {
        let mut result = import::run(old_dir, data_dir);
        // The old app may be writing just now.
        for _ in 0..2 {
            if result.is_err() {
                std::thread::sleep(std::time::Duration::from_millis(300));
                result = import::run(old_dir, data_dir);
            }
        }
        match result {
            Ok(report) => return Some(FirstStart::Imported(report)),
            Err(error) => {
                tracing::error!("Data of the previous version could not be imported: {error}");
                first = Some(FirstStart::Failed(error.to_string()));
            }
        }
    }
    if let Err(error) = add_demo(data_dir) {
        tracing::warn!("The demo could not be added: {error}");
    }
    first
}

fn add_demo(data_dir: &Path) -> Result<()> {
    let database = Database::open(data_dir)?;
    let path = data_dir.join("demo.db");
    // The Electron app put the same file here, and it may have been changed.
    if !path.exists()
        && let Err(error) = std::fs::write(&path, DEMO)
    {
        tracing::warn!("The demo database could not be written: {error}");
        return Ok(());
    }
    let connection = database.save_connection(&SavedConnection {
        name: "Demo Database".into(),
        database: Some(path.to_string_lossy().into_owned()),
        ..SavedConnection::new(ConnectionKind::Sqlite)
    })?;
    let tab = Tab {
        unsaved_text: Some(DEMO_QUERY.into()),
        active: true,
        position: 1.,
        ..Tab::new(TabKind::Query, "Demo Query")
    };
    database.save_tab(connection, &tab)?;
    Ok(())
}

/// The connection for a file or link that the system or the command line gives.
pub(crate) fn target(text: &str) -> std::result::Result<SavedConnection, String> {
    let file = |path: PathBuf| {
        let text = path.to_string_lossy().into_owned();
        if !is_sqlite_path(&text) {
            return Err(format!(
                "Unable to open '{text}'. It is not a valid SQLite file."
            ));
        }
        Ok(SavedConnection {
            database: Some(
                std::path::absolute(&path).map_or(text, |path| path.to_string_lossy().into_owned()),
            ),
            ..SavedConnection::new(ConnectionKind::Sqlite)
        })
    };
    if text.to_lowercase().starts_with("file://") {
        let path = url::Url::parse(text)
            .ok()
            .and_then(|url| url.to_file_path().ok());
        return file(path.ok_or("The link has no valid file path")?);
    }
    if text.contains("://") {
        // The link itself can have a password, so it is not shown.
        return SavedConnection::from_url(text).map_err(|error| error.to_string());
    }
    file(text.into())
}

/// Opens files and links, each in a window without a connection or a new one.
pub fn open_targets(targets: Vec<String>, cx: &mut App) {
    for text in targets {
        let target = target(&text);
        let mut windows = cx.default_global::<Windows>().0.clone();
        windows.retain(|(_, workspace)| {
            let workspace = workspace.upgrade();
            workspace.is_some_and(|workspace| workspace.read(cx).is_free())
        });
        let show = |this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
            window.activate_window();
            match target {
                Ok(connection) => this.connect(connection, window, cx),
                Err(problem) => this.toast(Tone::Danger, problem, window, cx),
            }
        };
        if let Some((window, workspace)) = windows.pop() {
            let shown = window.update(cx, |_, window, cx| {
                workspace.update(cx, |this, cx| show(this, window, cx))
            });
            if let Err(error) = shown {
                tracing::error!("A file or link could not be opened: {error}");
            }
            continue;
        }
        let opening = crate::open_window(cx);
        cx.spawn(async move |cx| {
            let (window, workspace) = opening.await?;
            window.update(cx, |_, window, cx| {
                workspace.update(cx, |this, cx| show(this, window, cx));
            })
        })
        .detach_and_log_err(cx);
    }
}

impl Workspace {
    /// Remembers the window, and tells what the first start did.
    pub(crate) fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = (window.window_handle(), cx.weak_entity());
        let windows = &mut cx.default_global::<Windows>().0;
        windows.retain(|(_, workspace)| workspace.upgrade().is_some());
        windows.push(this);

        let close: Run = Rc::new(|_, _, _| {});
        match State::take_first_start(cx) {
            Some(FirstStart::Imported(report)) => {
                let count = |name: &str| {
                    let items = report.items.iter().filter(|item| item.name == name);
                    items.map(|item| item.imported).sum::<usize>()
                };
                let connections = count("Connections");
                let mut text = format!(
                    "Saved data of the previous version was copied, and the original is unchanged. Connections: {connections}."
                );
                for note in &report.notes {
                    text.push_str("\n\n");
                    text.push_str(note);
                }
                self.toast_with(Tone::Info, text, vec![("Close", close)], window, cx);
            }
            Some(FirstStart::Failed(error)) => {
                let text = format!(
                    "Saved data of the previous version could not be copied, and is unchanged. {error}"
                );
                self.toast_with(Tone::Danger, text, vec![("Close", close)], window, cx);
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FirstStart, fill, target};
    use selisik_core::connection::ConnectionKind;
    use selisik_core::database::{Database, FILE};
    use std::path::Path;

    #[test]
    fn a_new_folder_gets_the_demo_once() {
        let dir = tempfile::tempdir().unwrap();
        assert!(fill(dir.path(), None).is_none());
        let database = Database::open(dir.path()).unwrap();
        let connections = database.connections().unwrap();
        assert_eq!(connections.len(), 1);
        assert_eq!(connections[0].name, "Demo Database");
        assert!(dir.path().join("demo.db").is_file());
        let id = connections[0].id.unwrap();
        assert_eq!(database.tabs(id).unwrap().len(), 1);

        // Not again after it was deleted.
        database.delete_connection(id).unwrap();
        drop(database);
        assert!(fill(dir.path(), None).is_none());
        let database = Database::open(dir.path()).unwrap();
        assert!(database.connections().unwrap().is_empty());
    }

    #[test]
    fn files_of_the_electron_app_in_the_same_folder_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let names = ["app.db", ".key", "demo.db", "user.config.ini"];
        for name in names {
            std::fs::write(dir.path().join(name), "; mine").unwrap();
        }
        let first = fill(dir.path(), Some(dir.path()));
        assert!(matches!(first, Some(FirstStart::Failed(_))));
        assert!(dir.path().join(FILE).is_file());
        for name in names {
            let text = std::fs::read_to_string(dir.path().join(name)).unwrap();
            assert_eq!(text, "; mine", "{name}");
        }
    }

    #[test]
    fn unreadable_old_data_is_reported() {
        let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(old.path().join("app.db"), "not a database").unwrap();
        let first = fill(new.path(), Some(old.path()));
        assert!(matches!(first, Some(FirstStart::Failed(_))));
        // The app still starts.
        assert!(new.path().join(FILE).is_file());
    }

    #[test]
    fn reads_files_and_links() {
        let database = |text: &str| target(text).unwrap().database.unwrap();
        assert_eq!(database("file:///tmp/my%20shop.db"), "/tmp/my shop.db");
        assert_eq!(database("/tmp/shop.sqlite"), "/tmp/shop.sqlite");
        assert!(Path::new(&database("shop.db")).is_absolute());
        let link = target("postgres://ada:pw@example.com/shop").unwrap();
        assert_eq!(link.kind, ConnectionKind::Postgres);
        assert_eq!(link.host.as_deref(), Some("example.com"));
        assert!(target("/tmp/notes.txt").is_err());
        assert!(target("https://example.com").is_err());
    }
}
