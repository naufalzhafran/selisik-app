//! Saved connections, and what can be done with them.

use crate::home::Shelf;
use crate::overlay::{Dialog, Item, Prompt};
use crate::{State, Workspace};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::{ConnectionKind, SavedConnection};
use selisik_core::library::{Folder, FolderKind, RecentConnection};
use selisik_core::settings::SortOrder;
use selisik_ui::controls::*;
use selisik_ui::theme;
use std::rc::Rc;

/// What is saved about connections, as read last.
#[derive(Default)]
pub(crate) struct Library {
    pub connections: Vec<SavedConnection>,
    pub folders: Vec<Folder>,
    pub recent: Vec<RecentConnection>,
    pub pinned: Vec<i64>,
}

impl Library {
    pub fn connection(&self, id: i64) -> Option<&SavedConnection> {
        self.connections.iter().find(|c| c.id == Some(id))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum MoveTarget {
    Connection { id: i64, name: String },
    Folder { id: i64, name: String },
    Query { id: i64, name: String },
    QueryFolder { id: i64, name: String },
}

impl MoveTarget {
    pub fn name(&self) -> &str {
        match self {
            Self::Connection { name, .. }
            | Self::Folder { name, .. }
            | Self::Query { name, .. }
            | Self::QueryFolder { name, .. } => name,
        }
    }

    pub fn folder(&self) -> Option<i64> {
        match self {
            Self::Connection { .. } | Self::Query { .. } => None,
            Self::Folder { id, .. } | Self::QueryFolder { id, .. } => Some(*id),
        }
    }

    /// Which folders it can be in.
    pub fn kind(&self) -> FolderKind {
        match self {
            Self::Connection { .. } | Self::Folder { .. } => FolderKind::Connections,
            Self::Query { .. } | Self::QueryFolder { .. } => FolderKind::Queries,
        }
    }
}

impl Render for MoveTarget {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        div()
            .px(r(0.6))
            .py(r(0.3))
            .rounded(z(4.))
            .bg(Hsla::from(theme.panel_bg))
            .text_color(Hsla::from(theme.panel_fg))
            .child(self.name().to_string())
    }
}

/// A name that is being changed in the list.
pub(crate) struct Renaming {
    target: MoveTarget,
    input: Entity<InputState>,
}

impl Workspace {
    pub(crate) fn load_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let database = &State::get(cx).database;
        let result = (|| {
            Ok(Library {
                connections: database.connections()?,
                folders: database.folders(FolderKind::Connections)?,
                recent: database.recent_connections()?,
                pinned: database.pinned_connections()?,
            })
        })();
        if let Some(library) = self.check(result, window, cx) {
            self.library = library;
        }
        let known = &self.library;
        self.selected.retain(|id| known.connection(*id).is_some());
        if let Shelf::Folder(id) = self.shelf
            && !known.folders.iter().any(|folder| folder.id == id)
        {
            self.shelf = Shelf::All;
        }
        cx.notify();
    }

    /// Shows what went wrong, or lets every window read the list again.
    pub(crate) fn library_result<T>(
        &mut self,
        result: selisik_core::Result<T>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<T> {
        let value = self.check(result, window, cx);
        State::library_changed(cx);
        value
    }

    /// Folders to choose from, with how deep they are. Without `except` and
    /// what is in it.
    pub(crate) fn folder_options(
        &self,
        kind: FolderKind,
        except: Option<i64>,
    ) -> Vec<(Option<i64>, SharedString, usize)> {
        let folders = match (kind, &self.session) {
            (FolderKind::Connections, _) => self.library.folders.as_slice(),
            (FolderKind::Queries, Some(session)) => &session.query_folders,
            (FolderKind::Queries, None) => &[],
        };
        fn add(
            folders: &[Folder],
            parent: Option<i64>,
            except: Option<i64>,
            depth: usize,
            options: &mut Vec<(Option<i64>, SharedString, usize)>,
        ) {
            for folder in folders.iter().filter(|folder| folder.parent_id == parent) {
                if Some(folder.id) != except {
                    options.push((Some(folder.id), folder.name.clone().into(), depth));
                    add(folders, Some(folder.id), except, depth + 1, options);
                }
            }
        }
        let mut options = vec![(None, "No folder".into(), 0)];
        add(folders, None, except, 1, &mut options);
        options
    }

    pub(crate) fn move_to_folder(
        &mut self,
        target: MoveTarget,
        folder: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let database = &State::get(cx).database;
        let result = match target {
            MoveTarget::Folder { id, .. } => {
                database.move_folder(FolderKind::Connections, id, folder)
            }
            MoveTarget::Connection { id, .. } => {
                let mut ids = self.ids_in(folder);
                ids.retain(|other| *other != id);
                ids.push(id);
                database.place_connections(&ids, folder)
            }
            MoveTarget::Query { id, .. } => database.move_query(id, folder),
            MoveTarget::QueryFolder { id, .. } => {
                database.move_folder(FolderKind::Queries, id, folder)
            }
        };
        self.library_result(result, window, cx);
    }

    fn ids_in(&self, folder: Option<i64>) -> Vec<i64> {
        let connections = self.library.connections.iter();
        let inside = connections.filter(|connection| connection.folder_id == folder);
        inside.filter_map(|connection| connection.id).collect()
    }

    /// Puts a connection before another one.
    pub(crate) fn drop_before(
        &mut self,
        target: &MoveTarget,
        before: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = self.library.connection(before).and_then(|c| c.folder_id);
        let MoveTarget::Connection { id, .. } = *target else {
            return self.move_to_folder(target.clone(), folder, window, cx);
        };
        if id == before {
            return;
        }
        let mut ids = self.ids_in(folder);
        ids.retain(|other| *other != id);
        let index = ids.iter().position(|other| *other == before);
        ids.insert(index.unwrap_or(ids.len()), id);
        let result = State::get(cx).database.place_connections(&ids, folder);
        self.library_result(result, window, cx);
    }

    pub(crate) fn set_connection_pinned(
        &mut self,
        id: i64,
        pin: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut pinned = self.library.pinned.clone();
        pinned.retain(|other| *other != id);
        if pin {
            pinned.push(id);
        }
        let result = State::get(cx).database.set_pinned_connections(&pinned);
        self.library_result(result, window, cx);
    }

    fn duplicate_connection(
        &mut self,
        connection: &SavedConnection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let copy = SavedConnection {
            id: None,
            name: format!("Copy of {}", connection.display_name()),
            ..connection.clone()
        };
        let result = State::get(cx).database.save_connection(&copy);
        if self.library_result(result, window, cx).is_some() {
            let text = "The connection was successfully duplicated!";
            self.toast(Tone::Success, text, window, cx);
        }
    }

    pub(crate) fn ask_delete_connection(
        &mut self,
        id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(connection) = self.library.connection(id) else {
            return;
        };
        let name = connection.display_name();
        let run = {
            let name = name.clone();
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.delete_connections(&[id], window, cx);
                this.toast(Tone::Success, format!("{name} deleted"), window, cx);
            }
        };
        let title = format!("Delete \"{name}\"?");
        let message = "This action cannot be undone.";
        self.confirm(title, message, "Delete", run, window, cx);
    }

    pub(crate) fn ask_delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.selected.clone();
        let title = format!("Delete {} connections?", ids.len());
        let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.delete_connections(&ids, window, cx);
        };
        let message = "This action cannot be undone.";
        self.confirm(title, message, "Delete", run, window, cx);
    }

    fn delete_connections(&mut self, ids: &[i64], window: &mut Window, cx: &mut Context<Self>) {
        let database = &State::get(cx).database;
        let result = ids
            .iter()
            .try_for_each(|id| database.delete_connection(*id));
        // The form would save it again.
        let open = self.form.as_ref().and_then(|form| form.draft.id);
        if open.is_some_and(|open| ids.contains(&open)) {
            self.form = None;
        }
        self.library_result(result, window, cx);
    }

    fn copy_address(
        &mut self,
        connection: &SavedConnection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let what = match connection.kind {
            ConnectionKind::Sqlite => "path",
            _ => "Url",
        };
        cx.write_to_clipboard(ClipboardItem::new_string(connection.connection_string()));
        let text = format!("The {what} was successfully copied!");
        self.toast(Tone::Success, text, window, cx);
    }

    fn sort_connections(
        &mut self,
        by: &'static str,
        order: SortOrder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        State::update_settings(cx, |settings| {
            settings.connections_sort_by = by.into();
            settings.connections_sort_order = order;
        });
        let before: Vec<_> = self.placement();
        let mut sorted = self.library.connections.clone();
        match by {
            "labelColor" => sorted.sort_by_key(|c| {
                LABEL_COLORS
                    .iter()
                    .position(|color| *color == c.label_color)
            }),
            "createdAt" => sorted.sort_by_key(|c| c.id),
            "connectionType" => sorted.sort_by_key(|c| c.kind.id()),
            _ => sorted.sort_by_key(|c| c.display_name().to_lowercase()),
        }
        if order == SortOrder::Desc {
            sorted.reverse();
        }
        self.library.connections = sorted;
        let after = self.placement();
        self.place(&after, window, cx);
        let name = SORTS
            .iter()
            .find(|(id, _)| *id == by)
            .map_or("", |(_, name)| name);
        let undo: crate::overlay::Run =
            Rc::new(move |this, window, cx| this.place(&before, window, cx));
        let text = format!("Connections reordered by {name}");
        self.toast_with(Tone::Success, text, vec![("Undo", undo)], window, cx);
    }

    /// Every folder with its connections, in order.
    fn placement(&self) -> Vec<(Option<i64>, Vec<i64>)> {
        let folders = self.library.folders.iter().map(|folder| Some(folder.id));
        let folders = folders.chain([None]);
        folders
            .map(|folder| (folder, self.ids_in(folder)))
            .collect()
    }

    fn place(
        &mut self,
        order: &[(Option<i64>, Vec<i64>)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let database = &State::get(cx).database;
        let mut order = order.iter();
        let result = order.try_for_each(|(folder, ids)| database.place_connections(ids, *folder));
        self.library_result(result, window, cx);
    }

    pub(crate) fn new_folder(
        &mut self,
        parent: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        const NAME: &str = "Untitled folder";
        let database = &State::get(cx).database;
        let kind = FolderKind::Connections;
        let result = database.add_folder(kind, NAME, parent);
        let opened = parent.map_or(Ok(()), |id| database.expand_folder(kind, id, true));
        self.check(opened, window, cx);
        if let Some(id) = self.library_result(result, window, cx) {
            let target = MoveTarget::Folder {
                id,
                name: NAME.into(),
            };
            self.start_rename(target, window, cx);
        }
    }

    fn start_rename(&mut self, target: MoveTarget, window: &mut Window, cx: &mut Context<Self>) {
        let name = target.name().to_string();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.finish_rename(window, cx);
            }
        })
        .detach();
        self.renaming = Some(Renaming { target, input });
        cx.notify();
    }

    fn finish_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Renaming { target, input }) = self.renaming.take() else {
            return;
        };
        let name = input.read(cx).value().trim().to_string();
        cx.notify();
        if name.is_empty() || name == target.name() {
            return;
        }
        let database = &State::get(cx).database;
        let result = match target {
            MoveTarget::Folder { id, .. } => {
                database.rename_folder(FolderKind::Connections, id, &name)
            }
            MoveTarget::Connection { id, .. } => {
                let Some(connection) = self.library.connection(id) else {
                    return;
                };
                let renamed = SavedConnection {
                    name: name.clone(),
                    ..connection.clone()
                };
                database.save_connection(&renamed).map(|_| ())
            }
            // These have a dialog for it.
            MoveTarget::Query { .. } | MoveTarget::QueryFolder { .. } => return,
        };
        self.library_result(result, window, cx);
    }

    pub(crate) fn connection_menu(&self, connection: &SavedConnection) -> Vec<Item> {
        let Some(id) = connection.id else {
            return vec![];
        };
        if self.selected.len() > 1 && self.selected.contains(&id) {
            return vec![
                Item::new("Delete", |this, window, cx| {
                    this.ask_delete_selected(window, cx);
                })
                .danger(),
            ];
        }
        let action =
            |label: &str, run: fn(&mut Self, &SavedConnection, &mut Window, &mut Context<Self>)| {
                let connection = connection.clone();
                Item::new(label.to_string(), move |this, window, cx| {
                    run(this, &connection, window, cx);
                })
            };
        let target = MoveTarget::Connection {
            id,
            name: connection.display_name(),
        };
        let pinned = self.library.pinned.contains(&id);
        let copy = match connection.kind {
            ConnectionKind::Sqlite => "Copy path",
            _ => "Copy Url",
        };
        let mut items = vec![
            action("View", |this, connection, window, cx| {
                this.edit(connection.clone(), window, cx);
            }),
            action("Connect", |this, connection, window, cx| {
                this.connect(connection.clone(), window, cx);
            }),
            Item::separator(),
            Item::new(
                if pinned { "Unpin" } else { "Pin" },
                move |this, window, cx| {
                    this.set_connection_pinned(id, !pinned, window, cx);
                },
            ),
            Item::separator(),
            action("Duplicate", Self::duplicate_connection),
            action(copy, Self::copy_address),
            Item::separator(),
        ];
        items.push(rename_item(&target));
        if !self.library.folders.is_empty() {
            items.push(move_item(&target));
        }
        items.push(
            Item::new("Delete", move |this, window, cx| {
                this.ask_delete_connection(id, window, cx);
            })
            .danger(),
        );
        items
    }

    pub(crate) fn folder_menu(&self, folder: &Folder) -> Vec<Item> {
        let id = folder.id;
        let name = folder.name.clone();
        let target = MoveTarget::Folder {
            id,
            name: name.clone(),
        };
        vec![
            Item::new("New Folder", move |this, window, cx| {
                this.new_folder(Some(id), window, cx);
            }),
            Item::new("New Connection", move |this, window, cx| {
                this.new_connection(Some(id), window, cx);
            }),
            Item::separator(),
            rename_item(&target),
            move_item(&target),
            Item::new("Delete", move |this, window, cx| {
                let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    let database = &State::get(cx).database;
                    let result = database.delete_folder(FolderKind::Connections, id);
                    this.library_result(result, window, cx);
                };
                let title = format!("Delete folder \"{name}\"?");
                let message = "Connections in it are kept.";
                this.confirm(title, message, "Delete", run, window, cx);
            })
            .danger(),
        ]
    }

    pub(crate) fn ask_import_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("postgresql://user:password@host:5432/database")
        });
        let prompt = Prompt {
            title: "Import from URL".into(),
            warning: None,
            label: "Paste URL",
            input,
            yes: "Import",
            submit: Rc::new(|this, url: String, window, cx| {
                let mut parsed =
                    SavedConnection::from_url(&url).map_err(|error| error.to_string())?;
                // Changes the connection that is open in the form.
                if let Some(form) = &this.form {
                    let draft = form.read(cx);
                    parsed = SavedConnection {
                        id: draft.id,
                        name: draft.name,
                        folder_id: draft.folder_id,
                        position: draft.position,
                        label_color: draft.label_color,
                        remember_password: draft.remember_password,
                        read_only: draft.read_only,
                        ..parsed
                    };
                }
                this.edit(parsed, window, cx);
                Ok(())
            }),
            other: None,
            error: None,
        };
        self.open_dialog(Dialog::Prompt(prompt), window, cx);
    }

    pub(crate) fn select_connection(&mut self, id: i64, cx: &mut Context<Self>) {
        match self.selected.iter().position(|other| *other == id) {
            Some(index) => {
                self.selected.remove(index);
            }
            None => self.selected.push(id),
        }
        cx.notify();
    }

    /// The ways to sort, for a menu.
    pub(crate) fn sort_items(&self, cx: &App) -> Vec<Item> {
        let settings = State::get(cx).settings();
        let (current, order) = (
            settings.connections_sort_by.clone(),
            settings.connections_sort_order,
        );
        let mut items = vec![Item::heading("Sort by")];
        items.extend(SORTS.into_iter().map(|(id, name)| {
            Item::new(
                name,
                move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    this.sort_connections(id, order, window, cx);
                },
            )
            .checked(current == id)
        }));
        items.push(Item::separator());
        let by = SORTS
            .iter()
            .find(|(id, _)| *id == current)
            .map_or("name", |(id, _)| id);
        for (name, new) in [
            ("Ascending", SortOrder::Asc),
            ("Descending", SortOrder::Desc),
        ] {
            items.push(
                Item::new(name, move |this, window, cx| {
                    this.sort_connections(by, new, window, cx);
                })
                .checked(order == new),
            );
        }
        items
    }

    pub(crate) fn name_or_input(&self, target: &MoveTarget, name: String) -> AnyElement {
        match &self.renaming {
            Some(renaming) if renaming.target == *target => {
                bare_input(&renaming.input).px(px(0.)).into_any_element()
            }
            _ => div().truncate().child(name).into_any_element(),
        }
    }
}

/// Stored names, and those to show.
const SORTS: [(&str, &str); 4] = [
    ("labelColor", "Color"),
    ("createdAt", "Created"),
    ("name", "Name"),
    ("connectionType", "Type"),
];

fn rename_item(target: &MoveTarget) -> Item {
    let target = target.clone();
    Item::new("Rename", move |this, window, cx| {
        this.start_rename(target.clone(), window, cx);
    })
}

fn move_item(target: &MoveTarget) -> Item {
    let target = target.clone();
    Item::new("Move", move |this, window, cx| {
        this.open_dialog(Dialog::Move(target.clone(), None), window, cx);
    })
}
