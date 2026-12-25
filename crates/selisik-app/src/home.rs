//! The first screen: where to look at the left, and connections as cards.

use crate::connections::MoveTarget;
use crate::overlay::{Item, kind_name};
use crate::text::{short_folder, time_ago};
use crate::tree::heading;
use crate::{State, Workspace, start};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::{ConnectionKind, SavedConnection};
use selisik_core::library::{Folder, FolderKind};
use selisik_ui::controls::*;
use selisik_ui::theme::Theme;
use selisik_ui::{icons, theme};
use std::path::Path;

/// How many connections that are not saved are shown among the others.
const LIMIT: usize = 6;
/// The least width of a card, and the space between two.
const CARD: f32 = 250.;
const GAP: f32 = 12.;
/// Left and right of the cards.
const MARGIN: f32 = 22.;

/// Which connections are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shelf {
    All,
    Pinned,
    Recent,
    Folder(i64),
}

struct Card {
    connection: SavedConnection,
    /// Set if it was opened before.
    recent_id: Option<i64>,
    age: Option<i64>,
}

/// What a section takes when something is dropped on it.
#[derive(Clone, Copy, PartialEq)]
enum Drop {
    Nothing,
    Into(Option<i64>),
}

struct Section {
    title: SharedString,
    cards: Vec<Card>,
    drop: Drop,
}

impl Section {
    fn new(title: impl Into<SharedString>, cards: Vec<Card>, drop: Drop) -> Self {
        Self {
            title: title.into(),
            cards,
            drop,
        }
    }
}

/// The colors of the first screen, where cards are lighter than what is behind.
struct Colors {
    back: Hsla,
    card: Hsla,
    top: Hsla,
}

impl Colors {
    fn new(theme: &Theme) -> Self {
        let app = Hsla::from(theme.app_bg);
        match app.l < 0.5 {
            true => Self {
                back: app,
                card: theme.sidebar_bg.into(),
                top: app,
            },
            false => Self {
                back: theme.palette.gray.solid(3).into(),
                card: app,
                top: app,
            },
        }
    }
}

/// The color a database is known by.
fn brand(kind: ConnectionKind) -> Hsla {
    let color = match kind {
        ConnectionKind::Postgres => 0x336791,
        ConnectionKind::Mysql => 0x00758f,
        ConnectionKind::Mariadb => 0xa9674a,
        ConnectionKind::Sqlite => 0x0f7fcc,
        ConnectionKind::Redis => 0xd33a2c,
    };
    rgb(color).into()
}

impl Workspace {
    fn card(&self, connection: &SavedConnection) -> Card {
        let mut recent = self.library.recent.iter();
        let used = recent.find(|recent| recent.connection.id == connection.id);
        Card {
            connection: connection.clone(),
            recent_id: None,
            age: used.map(|recent| recent.age_seconds),
        }
    }

    /// Those that were opened without being saved.
    fn unsaved(&self) -> impl Iterator<Item = Card> {
        let recent = self.library.recent.iter();
        let unsaved = recent.filter(|recent| recent.connection.id.is_none());
        unsaved.map(|recent| Card {
            connection: recent.connection.clone(),
            recent_id: Some(recent.id),
            age: Some(recent.age_seconds),
        })
    }

    /// A folder and those in it, each as a section.
    fn add_folders(
        &self,
        parent: Option<i64>,
        path: &str,
        with_pinned: bool,
        sections: &mut Vec<Section>,
    ) {
        let library = &self.library;
        let folders = library.folders.iter();
        for folder in folders.filter(|folder| folder.parent_id == parent) {
            let title = match path {
                "" => folder.name.clone(),
                path => format!("{path} / {}", folder.name),
            };
            let cards = self.cards_in(Some(folder.id), with_pinned);
            let drop = Drop::Into(Some(folder.id));
            sections.push(Section::new(title.clone(), cards, drop));
            self.add_folders(Some(folder.id), &title, with_pinned, sections);
        }
    }

    fn cards_in(&self, folder: Option<i64>, with_pinned: bool) -> Vec<Card> {
        let library = &self.library;
        let inside = library.connections.iter().filter(|connection| {
            let pinned = connection.id.is_some_and(|id| library.pinned.contains(&id));
            connection.folder_id == folder && (with_pinned || !pinned)
        });
        inside.map(|connection| self.card(connection)).collect()
    }

    fn pinned_cards(&self) -> Vec<Card> {
        let pinned = self.library.pinned.iter();
        let pinned = pinned.filter_map(|id| self.library.connection(*id));
        pinned.map(|connection| self.card(connection)).collect()
    }

    /// Every connection is shown once.
    fn sections(&self) -> Vec<Section> {
        let library = &self.library;
        let mut sections = Vec::new();
        match self.shelf {
            Shelf::All => {
                sections.push(Section::new("Pinned", self.pinned_cards(), Drop::Nothing));
                let cards = self.cards_in(None, false);
                sections.push(Section::new("Connections", cards, Drop::Into(None)));
                self.add_folders(None, "", false, &mut sections);
                let unsaved = self.unsaved().take(LIMIT).collect();
                sections.push(Section::new("Not saved", unsaved, Drop::Nothing));
            }
            Shelf::Pinned => {
                sections.push(Section::new("Pinned", self.pinned_cards(), Drop::Nothing));
            }
            Shelf::Recent => {
                let cards = library.recent.iter().filter_map(|recent| {
                    // As it is saved now, if it still is.
                    let connection = match recent.connection.id {
                        Some(id) => library.connection(id)?.clone(),
                        None => recent.connection.clone(),
                    };
                    Some(Card {
                        connection,
                        recent_id: Some(recent.id),
                        age: Some(recent.age_seconds),
                    })
                });
                sections.push(Section::new("Recent", cards.collect(), Drop::Nothing));
            }
            Shelf::Folder(id) => {
                let folder = library.folders.iter().find(|folder| folder.id == id);
                let title = folder.map_or(String::new(), |folder| folder.name.clone());
                let (cards, drop) = (self.cards_in(Some(id), true), Drop::Into(Some(id)));
                sections.push(Section::new(title.clone(), cards, drop));
                self.add_folders(Some(id), &title, true, &mut sections);
            }
        }
        sections.retain(|section| !section.cards.is_empty());
        sections
    }

    fn found(&self, term: &str) -> Vec<Card> {
        let term = term.to_lowercase();
        let saved = self
            .library
            .connections
            .iter()
            .map(|saved| self.card(saved));
        let all = saved.chain(self.unsaved());
        all.filter(|card| {
            let connection = &card.connection;
            let name = connection.display_name();
            let text = format!("{name} {}", connection.connection_string());
            text.to_lowercase().contains(&term)
        })
        .collect()
    }

    /// What the button next to the search opens: the address that was entered,
    /// or the only connection that was found.
    fn search_target(&self, cx: &App) -> Option<SavedConnection> {
        let text = self.connection_filter.read(cx).value();
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let path = Path::new(text);
        if text.contains("://") || (path.is_absolute() && path.is_file()) {
            return start::target(text).ok();
        }
        let mut found = self.found(text);
        match found.len() {
            1 => found.pop().map(|card| card.connection),
            _ => None,
        }
    }

    pub(crate) fn connect_found(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(connection) = self.search_target(cx) {
            self.connection_filter.update(cx, |input, cx| {
                input.set_value("", window, cx);
            });
            self.connect(connection, window, cx);
        }
    }

    fn show_shelf(&mut self, shelf: Shelf, window: &mut Window, cx: &mut Context<Self>) {
        self.shelf = shelf;
        self.form = None;
        self.connection_filter.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        cx.notify();
    }

    /// Where new connections go.
    fn open_folder(&self) -> Option<i64> {
        match self.shelf {
            Shelf::Folder(id) => Some(id),
            _ => None,
        }
    }

    /// A row of the sidebar. The caller adds what is in it.
    fn shelf_row(
        &self,
        id: impl Into<ElementId>,
        shelf: Shelf,
        label: SharedString,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = theme(cx);
        let gray = &theme.palette.gray;
        let active = self.shelf == shelf;
        let hover = Hsla::from(gray.alpha(if active { 5 } else { 3 }));
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .flex()
            .flex_none()
            .items_center()
            .gap(z(12.))
            .h(z(36.))
            .px(z(12.))
            .rounded(z(8.))
            .border_1()
            .border_color(transparent_black())
            .cursor_pointer()
            .text_color(Hsla::from(gray.solid(12)))
            .when(active, |this| {
                this.bg(Hsla::from(gray.alpha(5)))
                    .font_weight(FontWeight::MEDIUM)
            })
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.renaming.is_none() {
                    this.show_shelf(shelf, window, cx);
                }
            }))
    }

    /// The sidebar.
    pub(crate) fn render_shelves(&self, cx: &mut Context<Self>) -> AnyElement {
        let gray = &theme(cx).palette.gray;
        let line = Hsla::from(theme(cx).palette.primary.solid(9));
        let color = Hsla::from(gray.solid(11));
        let glyph = |glyph| icon(glyph).text_size(z(18.)).text_color(color);
        let all = self
            .shelf_row("shelf-all", Shelf::All, "Connections".into(), cx)
            .child(glyph(icons::STORAGE))
            .child("Connections")
            // Outside of all folders.
            .drag_over::<MoveTarget>(move |style, _, _, _| style.border_color(line))
            .on_drop(cx.listener(|this, target: &MoveTarget, window, cx| {
                this.move_to_folder(target.clone(), None, window, cx);
            }))
            .seen();
        let pinned = self
            .shelf_row("shelf-pinned", Shelf::Pinned, "Pinned".into(), cx)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_center()
                    .w(z(18.))
                    .child(image_icon(icons::PIN, 15., color)),
            )
            .child("Pinned")
            .seen();
        let recent = self
            .shelf_row("shelf-recent", Shelf::Recent, "Recent".into(), cx)
            .child(glyph(icons::ACCESS_TIME))
            .child("Recent")
            .seen();
        let new_folder = icon_button(
            "new-folder",
            icons::CREATE_NEW_FOLDER,
            "New Folder",
            17.,
            cx,
        )
        .on_click(cx.listener(|this, _, window, cx| this.new_folder(None, window, cx)))
        .seen();
        let mut folders = Vec::new();
        self.render_folders(None, 0, &mut folders, cx);
        let version = div()
            .id("version")
            .flex_none()
            .px(z(22.))
            .py(z(10.))
            .text_size(r(0.8))
            .text_color(Hsla::from(gray.solid(9)))
            .cursor_pointer()
            .child(format!("Selisik {}", env!("CARGO_PKG_VERSION")))
            .tooltip(tooltip("Releases"))
            .on_click(|_, _, cx| cx.open_url(crate::actions::RELEASES));
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(z(4.))
                    .p(z(10.))
                    .child(all)
                    .child(pinned)
                    .child(recent),
            )
            .child(
                heading("Folders", cx)
                    .pl(z(22.))
                    .pr(z(16.))
                    .child(div().flex_1())
                    .child(new_folder),
            )
            .child(
                div()
                    .id("connection-folders")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap(z(2.))
                    .px(z(10.))
                    .overflow_y_scroll()
                    .children(folders),
            )
            .child(version)
            .into_any_element()
    }

    fn render_folders(
        &self,
        parent: Option<i64>,
        depth: usize,
        rows: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        let all = &self.library.folders;
        for folder in all.iter().filter(|folder| folder.parent_id == parent) {
            let nested = all.iter().any(|other| other.parent_id == Some(folder.id));
            rows.push(self.render_folder(folder, depth, nested, cx));
            if folder.expanded {
                self.render_folders(Some(folder.id), depth + 1, rows, cx);
            }
        }
    }

    fn render_folder(
        &self,
        folder: &Folder,
        depth: usize,
        nested: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let line = Hsla::from(theme(cx).palette.primary.solid(9));
        let color = Hsla::from(theme(cx).palette.gray.solid(11));
        let (id, expanded) = (folder.id, folder.expanded);
        let target = MoveTarget::Folder {
            id,
            name: folder.name.clone(),
        };
        let menu = {
            let folder = folder.clone();
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                let items = this.folder_menu(&folder);
                this.open_context_menu(event.position, items, cx);
            })
        };
        let toggle = nested.then(|| {
            let (glyph, name) = match expanded {
                true => (icons::EXPAND_MORE, "Collapse"),
                false => (icons::KEYBOARD_ARROW_RIGHT, "Expand"),
            };
            icon_button(("toggle-folder", id as u64), glyph, name, 17., cx)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let database = &State::get(cx).database;
                    let kind = FolderKind::Connections;
                    let result = database.expand_folder(kind, id, !expanded);
                    this.library_result(result, window, cx);
                }))
                .seen()
        });
        self.shelf_row(
            ("folder", id as u64),
            Shelf::Folder(id),
            folder.name.clone().into(),
            cx,
        )
        .pl(z(12. + depth as f32 * 16.))
        .pr(z(6.))
        .child(icon(icons::FOLDER).text_size(z(18.)).text_color(color))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .child(self.name_or_input(&target, folder.name.clone())),
        )
        .children(toggle)
        .on_mouse_down(MouseButton::Right, menu)
        .on_drag(target, |target, _, _, cx| cx.new(|_| target.clone()))
        .drag_over::<MoveTarget>(move |style, _, _, _| style.border_color(line))
        .on_drop(cx.listener(move |this, target: &MoveTarget, window, cx| {
            cx.stop_propagation();
            this.move_to_folder(target.clone(), Some(id), window, cx);
        }))
        .seen()
    }

    fn render_search(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let input = &self.connection_filter;
        let focused = input.read(cx).focus_handle(cx).is_focused(window);
        let ready = !self.connecting && self.search_target(cx).is_some();
        let (label, kind) = match (self.connecting, ready) {
            (true, _) => ("Connecting", ButtonKind::Flat),
            (_, true) => ("Connect", ButtonKind::Primary),
            _ => ("Connect", ButtonKind::Flat),
        };
        let connect = button("connect-found", label, kind, cx)
            .when(!ready, |this| this.opacity(0.5))
            .on_click(cx.listener(|this, _, window, cx| this.connect_found(window, cx)))
            .seen();
        field_frame(focused, cx)
            .id("connection-filter")
            .h(z(40.))
            .rounded(z(10.))
            .pl(z(12.))
            .pr(z(5.))
            .child(
                icon(icons::SEARCH)
                    .text_size(z(18.))
                    .text_color(Hsla::from(theme(cx).palette.gray.solid(10))),
            )
            .child(bare_input(input).text_size(r(1.)))
            .child(connect)
            .seen()
    }

    fn render_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let folder = self.open_folder();
        let new = icon_text_button(
            "new-connection",
            icons::ADD,
            "New Connection",
            ButtonKind::Primary,
            cx,
        )
        .rounded_r_none()
        .on_click(cx.listener(move |this, _, window, cx| {
            this.new_connection(folder, window, cx);
        }))
        .seen();
        let types = button("new-connection-type", "", ButtonKind::Primary, cx)
            .aria_label("Connection Types")
            .min_w(px(0.))
            .px(z(5.))
            .ml(px(1.))
            .rounded_l_none()
            .child(icon(icons::EXPAND_MORE).text_size(z(17.)));
        let kinds = move |_: &Self, _: &mut Window, _: &mut Context<Self>| {
            let kinds = ConnectionKind::ALL.into_iter();
            kinds
                .map(|kind| {
                    Item::new(
                        kind_name(kind),
                        move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                            this.new_in_folder = folder;
                            this.choose_kind(kind, window, cx);
                        },
                    )
                })
                .collect()
        };
        let link = icon(icons::LINK).text_size(z(18.));
        let import = toolbar_text_button("import-url", link, "Import from URL", cx)
            .on_click(cx.listener(|this, _, window, cx| this.ask_import_url(window, cx)))
            .seen();
        let end = match self.selected.len() {
            0 => {
                let sort = icon_button("sort-connections", icons::SORT, "Sort By", 19., cx);
                let items =
                    |this: &Self, _: &mut Window, cx: &mut Context<Self>| this.sort_items(cx);
                let refresh =
                    icon_button("refresh-connections", icons::REFRESH, "Refresh", 19., cx)
                        .on_click(cx.listener(|_, _, _, cx| State::library_changed(cx)))
                        .seen();
                div()
                    .child(self.with_menu("sort-connections", sort, items, cx))
                    .child(refresh)
            }
            count => {
                let cancel = button("select-none", "Cancel", ButtonKind::Flat, cx)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selected.clear();
                        cx.notify();
                    }))
                    .seen();
                let remove = button("remove-selected", "Delete", ButtonKind::Danger, cx)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.ask_delete_selected(window, cx);
                    }))
                    .seen();
                div()
                    .child(format!("{count} selected"))
                    .child(cancel)
                    .child(remove)
            }
        };
        div()
            .flex()
            .items_center()
            .gap(z(12.))
            .child(div().flex().flex_none().child(new).child(self.with_menu(
                "new-connection-type",
                types,
                kinds,
                cx,
            )))
            .child(import)
            .child(div().flex_1())
            .child(end.flex().flex_none().items_center().gap(z(8.)))
            .into_any_element()
    }

    /// As many cards next to each other as fit.
    fn columns(window: &Window, cx: &App) -> u16 {
        let zoom = f32::from(window.rem_size()) / 14.;
        let width = f32::from(window.viewport_size().width) / zoom;
        let side = State::get(cx).settings().connections_sidebar_size as f32;
        let width = width * (1. - side) - 2. * MARGIN;
        ((width + GAP) / (CARD + GAP)).floor().clamp(1., 5.) as u16
    }

    pub(crate) fn render_home(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = Colors::new(theme(cx));
        let line = Hsla::from(theme(cx).palette.gray.alpha(4));
        let term = self.connection_filter.read(cx).value().trim().to_string();
        let sections = match term.is_empty() {
            true => self.sections(),
            false => {
                let mut found = vec![Section::new("Results", self.found(&term), Drop::Nothing)];
                found.retain(|section| !section.cards.is_empty());
                found
            }
        };
        let empty = sections
            .is_empty()
            .then(|| self.render_empty(&term, &colors, cx));
        let columns = Self::columns(window, cx);
        let sections: Vec<_> = sections
            .into_iter()
            .enumerate()
            .map(|(index, section)| self.render_shelf_section(index, section, columns, &colors, cx))
            .collect();
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(z(12.))
                    .px(z(MARGIN))
                    .py(z(12.))
                    .bg(colors.top)
                    .border_b_1()
                    .border_color(line)
                    .child(self.render_search(window, cx))
                    .child(self.render_actions(cx)),
            )
            .child(
                div()
                    .id("connection-main")
                    .flex_1()
                    .min_h(px(0.))
                    .px(z(MARGIN))
                    .py(z(20.))
                    .bg(colors.back)
                    .overflow_y_scroll()
                    .children(sections)
                    .children(empty)
                    .seen(),
            )
            .into_any_element()
    }

    fn render_empty(&self, term: &str, colors: &Colors, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme(cx);
        let gray = &theme.palette.gray;
        let (title, hint): (SharedString, &str) = match self.shelf {
            _ if !term.is_empty() && self.search_target(cx).is_some() => {
                ("New address".into(), "Connect opens it without saving it.")
            }
            _ if !term.is_empty() => (
                "No results".into(),
                "Names and addresses are searched. A URL or the path of a SQLite file can be opened directly.",
            ),
            Shelf::All => (
                "No connections yet".into(),
                "Add a connection, import one from a URL, or drop a SQLite file here.",
            ),
            Shelf::Pinned => (
                "No pinned connections".into(),
                "The pin on a connection adds it here.",
            ),
            Shelf::Recent => (
                "No recent connections".into(),
                "Connections appear here after they were opened.",
            ),
            Shelf::Folder(_) => (
                "This folder is empty".into(),
                "New connections are added here, and others can be dragged onto the folder.",
            ),
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(r(0.8))
            .px(r(1.))
            .py(r(5.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(z(52.))
                    .rounded(z(14.))
                    .bg(colors.card)
                    .child(
                        icon(icons::STORAGE)
                            .text_size(z(28.))
                            .text_color(Hsla::from(theme.palette.primary.solid(11))),
                    ),
            )
            .child(
                div()
                    .text_size(r(1.05))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .text_size(r(0.9))
                    .text_color(Hsla::from(gray.solid(10)))
                    .child(hint),
            )
            .into_any_element()
    }

    fn render_shelf_section(
        &self,
        index: usize,
        section: Section,
        columns: u16,
        colors: &Colors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let drop = section.drop;
        let cards: Vec<_> = section
            .cards
            .into_iter()
            .map(|card| self.render_card(card, drop != Drop::Nothing, colors, cx))
            .collect();
        div()
            .id(("section", index))
            .mb(z(24.))
            .child(
                div()
                    .mb(z(10.))
                    .text_size(r(1.05))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(Hsla::from(theme(cx).palette.gray.solid(12)))
                    .child(section.title),
            )
            .child(div().grid().grid_cols(columns).gap(z(GAP)).children(cards))
            .when_some(
                match drop {
                    Drop::Into(folder) => Some(folder),
                    Drop::Nothing => None,
                },
                |this, folder| {
                    this.on_drop(cx.listener(move |this, target: &MoveTarget, window, cx| {
                        this.move_to_folder(target.clone(), folder, window, cx);
                    }))
                },
            )
            .into_any_element()
    }

    fn render_card(
        &self,
        card: Card,
        sorted: bool,
        colors: &Colors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme(cx);
        let gray = &theme.palette.gray;
        let light = Hsla::from(gray.solid(10));
        let primary = Hsla::from(theme.palette.primary.solid(9));
        let connection = card.connection;
        let saved = connection.id;
        // Those that are not saved have no number of their own.
        let (list, number) = match (saved, card.recent_id) {
            (Some(id), _) => ("saved-row", id as usize),
            (None, recent) => ("recent-row", recent.unwrap_or_default() as usize),
        };
        let name = connection.display_name();
        let address = match connection.kind {
            _ if Self::privacy(cx) => "******".into(),
            ConnectionKind::Sqlite => {
                short_folder(connection.database.as_deref().unwrap_or_default())
            }
            _ => connection.connection_string(),
        };
        let subtitle = match (self.shelf, card.age) {
            (Shelf::Recent, Some(age)) => format!("{}, {address}", time_ago(age)),
            _ => address,
        };
        let group = SharedString::from(format!("{list}-{number}"));
        let pinned = saved.is_some_and(|id| self.library.pinned.contains(&id));
        let selected = saved.is_some_and(|id| self.selected.contains(&id));

        let edit = {
            let edit_id = match saved {
                Some(_) => "edit-saved",
                None => "edit-recent",
            };
            let connection = connection.clone();
            icon_button((edit_id, number), icons::EDIT, "Edit connection", 16., cx)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.edit(connection.clone(), window, cx);
                }))
                .seen()
        };
        let forget = card.recent_id.map(|id| {
            icon_button(
                ("forget", id as usize),
                icons::CLOSE,
                "Remove from recent",
                16.,
                cx,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                let result = State::get(cx).database.delete_recent(id);
                this.library_result(result, window, cx);
            }))
            .seen()
        });
        let pin = saved.map(|id| {
            let (path, title) = match pinned {
                true => (icons::PIN, "Unpin"),
                false => (icons::PIN_OUTLINE, "Pin"),
            };
            image_button((list, number * 2 + 1), path, title, 14., cx)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.set_connection_pinned(id, !pinned, window, cx);
                }))
                .seen()
        });
        let mark = label_color(&connection.label_color, theme).map(|color| {
            div()
                .absolute()
                .right(z(-3.))
                .bottom(z(-3.))
                .size(z(13.))
                .rounded_full()
                .border_2()
                .border_color(colors.card)
                .bg(Hsla::from(color))
        });
        let picture = div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(z(42.))
            .rounded(z(10.))
            .bg(brand(connection.kind))
            .child(image_icon(
                icons::database(connection.kind.id()).unwrap_or(icons::DATABASE),
                24.,
                white(),
            ))
            .children(mark);
        let target = MoveTarget::Connection {
            id: saved.unwrap_or_default(),
            name: name.clone(),
        };
        let title = match saved {
            Some(_) => self.name_or_input(&target, name.clone()),
            None => div().truncate().child(name.clone()).into_any_element(),
        };
        let border = match selected {
            true => primary,
            false => gray.alpha(3).into(),
        };
        let hover = Hsla::from(gray.alpha(7));
        let read_only = connection.read_only;
        let clicked = connection.clone();
        let base = div()
            .id((list, number * 2))
            .role(Role::Button)
            .aria_label(name)
            .group(group.clone())
            .relative()
            .flex()
            .items_center()
            .gap(z(12.))
            .min_w(px(0.))
            .h(z(66.))
            .pl(z(12.))
            .pr(z(8.))
            .rounded(z(12.))
            .border_1()
            .border_color(border)
            .bg(colors.card)
            .cursor_pointer()
            .when(!selected, |this| {
                this.hover(move |style| style.border_color(hover))
            })
            .child(picture)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(r(0.35))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(Hsla::from(gray.solid(12)))
                            .child(div().min_w(px(0.)).child(title))
                            .when(read_only, |this| {
                                this.child(icon(icons::LOCK).text_size(r(0.85)).opacity(0.6))
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(r(0.85))
                            .text_color(light)
                            .child(subtitle),
                    ),
            )
            .when(pinned, |this| {
                this.child(image_icon(icons::PIN, 14., light).mr(z(4.)))
            })
            // Over the text, so that it has all the space before.
            .child(
                div()
                    .absolute()
                    .right(z(7.))
                    .flex()
                    .gap(z(2.))
                    .pl(z(6.))
                    .bg(colors.card)
                    .invisible()
                    .group_hover(group, |style| style.visible())
                    .child(edit)
                    .children(forget)
                    .children(pin),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let modifiers = event.modifiers();
                if let Some(id) = saved
                    && (modifiers.secondary(cx) || modifiers.shift)
                {
                    this.select_connection(id, cx);
                } else if event.click_count() < 2 && this.renaming.is_none() {
                    // The second click of a double click is not another one.
                    this.connect(clicked.clone(), window, cx);
                }
            }));
        let Some(id) = saved else {
            return base.seen();
        };
        base.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                let items = this.connection_menu(&connection);
                this.open_context_menu(event.position, items, cx);
            }),
        )
        .on_drag(target, |target, _, _, cx| cx.new(|_| target.clone()))
        .when(sorted, |this| {
            this.drag_over::<MoveTarget>(move |style, _, _, _| style.border_color(primary))
                .on_drop(cx.listener(move |this, target: &MoveTarget, window, cx| {
                    cx.stop_propagation();
                    this.drop_before(target, id, window, cx);
                }))
        })
        .seen()
    }
}

/// The font for code.
pub(crate) const MONO: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else if cfg!(windows) {
    "Consolas"
} else {
    "DejaVu Sans Mono"
};
