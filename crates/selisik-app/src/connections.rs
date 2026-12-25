//! Saved connections: the list in the sidebar, and what can be done with them.

use crate::overlay::{Dialog, Item, Prompt};
use crate::tree::heading;
use crate::{State, Workspace};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::{ConnectionKind, SavedConnection};
use selisik_core::library::{Folder, FolderKind, RecentConnection};
use selisik_core::settings::SortOrder;
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};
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
        cx.notify();
    }

    /// Shows what went wrong, or lets every window read the list again.
    fn library_result<T>(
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
    fn drop_before(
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

    fn ask_delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn new_folder(&mut self, parent: Option<i64>, window: &mut Window, cx: &mut Context<Self>) {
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

    fn connection_menu(&self, connection: &SavedConnection) -> Vec<Item> {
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

    fn folder_menu(&self, folder: &Folder) -> Vec<Item> {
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

    fn select_connection(&mut self, id: i64, cx: &mut Context<Self>) {
        match self.selected.iter().position(|other| *other == id) {
            Some(index) => {
                self.selected.remove(index);
            }
            None => self.selected.push(id),
        }
        cx.notify();
    }

    pub(crate) fn render_connections(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let filter = self
            .connection_filter
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let new = round_button(
            "new-connection-side",
            icon(icons::ADD),
            "New Connection",
            "New Connection",
            cx,
        )
        .size(z(28.))
        .on_click(cx.listener(|this, _, window, cx| this.new_connection(None, window, cx)))
        .seen();
        let top = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(z(3.5))
            .px(r(0.8))
            .pt(r(0.8))
            .pb(r(0.5))
            .child(text_field(
                "connection-filter",
                &self.connection_filter,
                None,
                window,
                cx,
            ))
            .child(new);

        let pinned: Vec<_> = self
            .library
            .pinned
            .iter()
            .filter_map(|id| self.library.connection(*id))
            .collect();
        let pinned = (!pinned.is_empty() && filter.is_empty()).then(|| {
            let count = pinned.len();
            let rows: Vec<_> = pinned
                .into_iter()
                .map(|connection| self.render_connection(connection, 0, "pinned-row", window, cx))
                .collect();
            div()
                .flex()
                .flex_col()
                .flex_none()
                .max_h(relative(0.4))
                .child(heading("Pinned", cx).child(badge(count.to_string(), cx)))
                .child(
                    div()
                        .id("pinned-connections")
                        .overflow_y_scroll()
                        .px(r(0.4))
                        .children(rows),
                )
        });

        let mut rows = Vec::new();
        if filter.is_empty() {
            self.render_folder(None, 0, &mut rows, window, cx);
        } else {
            for connection in &self.library.connections {
                let text = format!(
                    "{} {}",
                    connection.display_name(),
                    connection.connection_string()
                );
                if text.to_lowercase().contains(&filter) {
                    rows.push(self.render_connection(connection, 0, "saved-row", window, cx));
                }
            }
        }
        let none = rows.is_empty().then(|| {
            let term = self.connection_filter.read(cx).value();
            let text = match filter.is_empty() {
                true => "No Saved Connections".into(),
                false => format!("No connections match \"{}\"", term.trim()),
            };
            div().px(r(0.6)).py(r(0.4)).text_size(r(0.85)).child(text)
        });

        let folder = icon_button(
            "new-folder",
            icons::CREATE_NEW_FOLDER,
            "New Folder",
            16.,
            cx,
        )
        .on_click(cx.listener(|this, _, window, cx| this.new_folder(None, window, cx)))
        .seen();
        let refresh = icon_button("refresh-connections", icons::REFRESH, "Refresh", 16., cx)
            .on_click(cx.listener(|_, _, _, cx| State::library_changed(cx)))
            .seen();
        let sort = icon_button("sort-connections", icons::SORT, "Sort By", 16., cx);
        let choices = |_: &Self, _: &mut Window, cx: &mut Context<Self>| {
            let settings = State::get(cx).settings();
            let (by, order) = (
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
                .checked(by == id)
            }));
            items.push(Item::separator());
            let by = SORTS
                .iter()
                .find(|(id, _)| *id == by)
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
        };
        let count = self.library.connections.len();
        let sorting = self.menu_is_open("sort-connections");
        let saved = heading("Saved", cx)
            .child(badge(count.to_string(), cx))
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(r(0.4))
                    .when(!sorting, |this| {
                        this.invisible()
                            .group_hover("connections-sidebar", |style| style.visible())
                    })
                    .child(folder)
                    .child(refresh)
                    .child(self.with_menu("sort-connections", sort, choices, cx)),
            );

        let bulk = (!self.selected.is_empty()).then(|| {
            div()
                .flex()
                .flex_none()
                .justify_end()
                .gap(r(0.4))
                .p(r(0.6))
                .child(
                    small(button("select-none", "Cancel", ButtonKind::Flat, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.selected.clear();
                            cx.notify();
                        }))
                        .seen(),
                )
                .child(
                    small(button("remove-selected", "Remove", ButtonKind::Danger, cx))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.ask_delete_selected(window, cx);
                        }))
                        .seen(),
                )
        });
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(top)
            .children(pinned)
            .child(saved)
            .child(
                div()
                    .id("saved-connections")
                    .flex_1()
                    .overflow_y_scroll()
                    .px(r(0.4))
                    // Outside of all folders.
                    .on_drop(cx.listener(|this, target: &MoveTarget, window, cx| {
                        this.move_to_folder(target.clone(), None, window, cx);
                    }))
                    .children(rows)
                    .children(none),
            )
            .children(bulk)
            .into_any_element()
    }

    fn render_folder(
        &self,
        parent: Option<i64>,
        depth: usize,
        rows: &mut Vec<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let theme = theme(cx);
        let hover = Hsla::from(theme.btn_bg_hover);
        let over = Hsla::from(theme.palette.primary.alpha(6));
        for folder in &self.library.folders {
            if folder.parent_id != parent {
                continue;
            }
            let (id, expanded) = (folder.id, folder.expanded);
            let target = MoveTarget::Folder {
                id,
                name: folder.name.clone(),
            };
            let chevron = if expanded {
                icons::EXPAND_MORE
            } else {
                icons::KEYBOARD_ARROW_RIGHT
            };
            let menu = {
                let folder = folder.clone();
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let items = this.folder_menu(&folder);
                    this.open_context_menu(event.position, items, cx);
                })
            };
            rows.push(
                div()
                    .id(("folder", id as u64))
                    .aria_label(folder.name.clone())
                    .aria_expanded(expanded)
                    .flex()
                    .items_center()
                    .h(r(1.75))
                    .pl(r(depth as f32))
                    .pr(r(0.8))
                    .rounded(z(4.))
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .drag_over::<MoveTarget>(move |style, _, _, _| style.bg(over))
                    .child(icon(chevron).text_size(r(1.25)))
                    .child(icon(icons::FOLDER).text_size(r(1.)).ml(r(0.25)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .ml(r(0.5))
                            .child(self.name_or_input(&target, folder.name.clone())),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let database = &State::get(cx).database;
                        let kind = FolderKind::Connections;
                        let result = database.expand_folder(kind, id, !expanded);
                        this.library_result(result, window, cx);
                    }))
                    .on_mouse_down(MouseButton::Right, menu)
                    .on_drag(target, |target, _, _, cx| cx.new(|_| target.clone()))
                    .on_drop(cx.listener(move |this, target: &MoveTarget, window, cx| {
                        cx.stop_propagation();
                        this.move_to_folder(target.clone(), Some(id), window, cx);
                    }))
                    .seen(),
            );
            if !expanded {
                continue;
            }
            let before = rows.len();
            self.render_folder(Some(id), depth + 1, rows, window, cx);
            if rows.len() == before {
                rows.push(
                    div()
                        .pl(r(depth as f32 + 1.55))
                        .my(r(0.25))
                        .opacity(0.6)
                        .child("No Connections")
                        .into_any_element(),
                );
            }
        }
        for connection in &self.library.connections {
            if connection.folder_id == parent {
                rows.push(self.render_connection(connection, depth, "saved-row", window, cx));
            }
        }
    }

    fn name_or_input(&self, target: &MoveTarget, name: String) -> AnyElement {
        match &self.renaming {
            Some(renaming) if renaming.target == *target => {
                bare_input(&renaming.input).px(px(0.)).into_any_element()
            }
            _ => div().truncate().child(name).into_any_element(),
        }
    }

    fn render_connection(
        &self,
        connection: &SavedConnection,
        depth: usize,
        list: &'static str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme(cx);
        let gray = &theme.palette.gray;
        let id = connection.id.unwrap_or_default();
        let name = connection.display_name();
        let target = MoveTarget::Connection {
            id,
            name: name.clone(),
        };
        let active = self
            .form
            .as_ref()
            .is_some_and(|form| form.draft.id == Some(id));
        let selected = self.selected.contains(&id);
        let muted = Hsla::from(gray.solid(10));
        let hover = Hsla::from(theme.btn_bg_hover);
        let label = label_color(&connection.label_color, theme).unwrap_or(gray.solid(6));
        let subtitle = match Self::privacy(cx) {
            true => "******".into(),
            false => connection.short_string(),
        };
        let pinned = self.library.pinned.contains(&id);
        let group = SharedString::from(format!("{list}-{id}"));
        let pin = {
            let (path, title) = match pinned {
                true => (icons::PIN, "Unpin"),
                false => (icons::PIN_OUTLINE, "Pin"),
            };
            image_button((list, id as usize * 2 + 1), path, title, 13., cx)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.set_connection_pinned(id, !pinned, window, cx);
                }))
                .seen()
        };
        let click = {
            let connection = connection.clone();
            cx.listener(move |this, event: &ClickEvent, window, cx| {
                let modifiers = event.modifiers();
                if modifiers.secondary(cx) || modifiers.shift {
                    this.select_connection(id, cx);
                } else if event.click_count() > 1 {
                    this.connect(connection.clone(), window, cx);
                } else {
                    this.edit(connection.clone(), window, cx);
                }
            })
        };
        let menu = {
            let connection = connection.clone();
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                let items = this.connection_menu(&connection);
                this.open_context_menu(event.position, items, cx);
            })
        };
        let line = Hsla::from(theme.palette.primary.solid(9));
        div()
            .id((list, id as usize * 2))
            .aria_label(name.clone())
            .group(group.clone())
            .flex()
            .items_center()
            .py(r(0.4))
            .pr(r(0.2))
            .pl(r(0.5 + depth as f32 * 1.15))
            .rounded(z(4.))
            .border_t_2()
            .border_color(transparent_black())
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .when(active, |this| this.bg(Hsla::from(gray.solid(5))))
            .when(selected, |this| {
                this.bg(Hsla::from(theme.palette.primary.alpha(5)))
            })
            .child(
                div()
                    .flex_none()
                    .w(z(3.))
                    .h(z(30.))
                    .mr(r(0.68))
                    .rounded(z(3.))
                    .bg(Hsla::from(label)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .child(div().min_w(px(0.)).child(self.name_or_input(&target, name)))
                            .when(connection.read_only, |this| {
                                this.child(
                                    icon(icons::LOCK).text_size(r(0.9)).ml(r(0.35)).opacity(0.6),
                                )
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(r(0.8))
                            .text_color(muted)
                            .child(subtitle),
                    ),
            )
            .child(badge(connection.kind.id(), cx).ml(r(0.4)).text_size(r(0.8)))
            .child(
                div()
                    .flex_none()
                    .when(!pinned, |this| {
                        this.invisible().group_hover(group, |style| style.visible())
                    })
                    .child(pin),
            )
            .on_click(click)
            .on_mouse_down(MouseButton::Right, menu)
            .on_drag(target, |target, _, _, cx| cx.new(|_| target.clone()))
            .drag_over::<MoveTarget>(move |style, _, _, _| style.border_color(line))
            .on_drop(cx.listener(move |this, target: &MoveTarget, window, cx| {
                cx.stop_propagation();
                this.drop_before(target, id, window, cx);
            }))
            .seen()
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
