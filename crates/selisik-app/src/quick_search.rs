//! Finds tables, queries, connections and databases by typing.

use crate::Workspace;
use crate::session::Section;
use crate::tabs::table_icon;
use crate::text::fuzzy;
use crate::tree::{Entity as Entry, entity_icon};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::SavedConnection;
use selisik_core::library::{Folder, FolderKind};
use selisik_core::tab::{QueryItem, Tab, TabKind};
use selisik_db::Table;
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};
use std::rc::Rc;

#[derive(Clone)]
enum Target {
    Table(Rc<Table>),
    Query(QueryItem),
    Connection(Box<SavedConnection>),
    Database(String),
    /// A closed tab.
    Closed(Box<Tab>),
}

#[derive(Clone)]
struct Candidate {
    text: String,
    target: Target,
}

pub(crate) struct Search {
    input: Entity<InputState>,
    all: Vec<Candidate>,
    closed: Vec<Candidate>,
    /// What to show, with the bytes that matched.
    results: Vec<(Candidate, Vec<usize>)>,
    selected: usize,
}

/// `work > shop > name`.
fn folder_path(folders: &[Folder], id: Option<i64>, name: &str) -> String {
    let mut parts = vec![name.to_string()];
    let mut next = id;
    while let Some(folder) = next.and_then(|id| folders.iter().find(|f| f.id == id)) {
        parts.push(folder.name.clone());
        // Folders cannot be inside each other, but a loop would never end.
        next = folder.parent_id.filter(|_| parts.len() <= folders.len());
    }
    parts.reverse();
    parts.join(" > ")
}

impl Workspace {
    pub(crate) fn open_quick_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        let database = &crate::State::get(cx).database;
        let query_folders = database.folders(FolderKind::Queries).unwrap_or_default();
        let closed = session.connection.id.map(|id| database.closed_tabs(id, 10));
        let closed = closed.and_then(Result::ok).unwrap_or_default();

        let tables = session.tree.tables.iter().map(|table| Candidate {
            text: match &table.schema {
                Some(schema) => format!("{schema}.{}", table.name),
                None => table.name.clone(),
            },
            target: Target::Table(table.clone()),
        });
        let queries = session.queries.iter().map(|query| Candidate {
            text: folder_path(&query_folders, query.folder_id, &query.title),
            target: Target::Query(query.clone()),
        });
        let others = self.library.connections.iter();
        let connections = others
            .filter(|connection| connection.id != session.connection.id)
            .map(|connection| {
                let name = connection.display_name();
                let path = folder_path(&self.library.folders, connection.folder_id, &name);
                Candidate {
                    text: format!("connection: {path}"),
                    target: Target::Connection(Box::new(connection.clone())),
                }
            });
        let databases = session.databases.iter();
        let databases = databases
            .filter(|name| Some(*name) != session.database.as_ref())
            .map(|name| Candidate {
                text: format!("database: {name}"),
                target: Target::Database(name.clone()),
            });
        let all = tables.chain(queries).chain(connections).chain(databases);
        let closed = closed.into_iter().map(|tab| Candidate {
            text: format!("{} - recently closed", tab.title),
            target: Target::Closed(Box::new(tab)),
        });
        let (all, closed) = (all.collect(), closed.collect());

        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Quick Search"));
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.search(cx);
            }
        })
        .detach();
        self.menu = None;
        self.quick_search = Some(Search {
            input,
            all,
            closed,
            results: vec![],
            selected: 0,
        });
        self.search(cx);
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let Some(search) = &mut self.quick_search else {
            return;
        };
        let term = search.input.read(cx).value();
        search.selected = 0;
        search.results = if term.trim().is_empty() {
            let closed = search.closed.iter().cloned();
            closed.map(|candidate| (candidate, vec![])).collect()
        } else {
            let mut found: Vec<_> = search
                .all
                .iter()
                .filter_map(|candidate| {
                    let (score, matched) = fuzzy(&term, &candidate.text)?;
                    Some((score, candidate, matched))
                })
                .collect();
            found.sort_by_key(|(score, ..)| std::cmp::Reverse(*score));
            let best = found.into_iter().take(20);
            best.map(|(_, candidate, matched)| (candidate.clone(), matched))
                .collect()
        };
        cx.notify();
    }

    pub(crate) fn search_move(&mut self, down: bool, cx: &mut Context<Self>) {
        if let Some(search) = &mut self.quick_search
            && !search.results.is_empty()
        {
            let last = search.results.len() - 1;
            search.selected = match (down, search.selected) {
                (true, index) if index == last => 0,
                (true, index) => index + 1,
                (false, 0) => last,
                (false, index) => index - 1,
            };
            cx.notify();
        }
    }

    /// Opens the selected result. `other` opens the structure of a table.
    pub(crate) fn search_open(
        &mut self,
        other: bool,
        in_background: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(search) = &self.quick_search else {
            return;
        };
        let Some((candidate, _)) = search.results.get(search.selected) else {
            return;
        };
        let target = candidate.target.clone();
        if in_background {
            // For tables only. The search stays open.
            if let Target::Table(table) = target {
                self.open_table(&table, other, true, window, cx);
            }
            return;
        }
        self.quick_search = None;
        self.focus.focus(window, cx);
        match target {
            Target::Table(table) => self.open_table(&table, other, false, window, cx),
            Target::Query(query) => self.open_saved(Section::Queries, &query, window, cx),
            Target::Connection(connection) => self.switch_connection(*connection, window, cx),
            Target::Database(name) => self.change_database(name, window, cx),
            Target::Closed(tab) => {
                let tab = Tab {
                    position: 0.,
                    ..*tab
                };
                self.open_tab(tab, false, window, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn render_quick_search(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(search) = &self.quick_search else {
            return div().into_any_element();
        };
        let theme = theme(cx);
        let gray = &theme.palette.gray;
        let muted = Hsla::from(gray.solid(10));
        let has_text = !search.input.read(cx).value().trim().is_empty();
        let clear = icon_button("quick-search-clear", icons::CANCEL, "Clear", 16., cx)
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(search) = &this.quick_search {
                    let input = search.input.clone();
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                }
                this.search(cx);
            }))
            .seen();
        let field = div()
            .id("quick-search-input")
            .flex()
            .items_center()
            .h(r(2.6))
            .pr(r(0.6))
            .rounded(z(6.))
            .bg(Hsla::from(theme.panel_bg))
            .text_color(Hsla::from(theme.input_fg))
            .shadow_lg()
            .child(bare_input(&search.input).text_size(r(1.1)))
            .child(clear)
            .seen();

        let results = search.results.iter().enumerate();
        let rows: Vec<_> = results
            .map(|(index, (candidate, matched))| {
                let glyph = match &candidate.target {
                    Target::Table(table) => entity_icon(&Entry::Table(table.clone()), cx),
                    target => {
                        let (glyph, color) = match target {
                            Target::Connection(_) => (icons::POWER, theme.panel_fg),
                            Target::Database(_) => (icons::STORAGE, theme.panel_fg),
                            Target::Closed(tab) => match tab.kind {
                                TabKind::Table => {
                                    let kind = tab.entity_kind.as_deref();
                                    table_icon(kind.unwrap_or("table"), theme)
                                }
                                TabKind::TableProperties => {
                                    (icons::CONSTRUCTION, theme.icon_table_fg)
                                }
                                _ => (icons::CODE, theme.icon_query_fg),
                            },
                            _ => (icons::CODE, theme.icon_query_fg),
                        };
                        div()
                            .w(r(1.4))
                            .child(icon(glyph).text_color(Hsla::from(color)))
                    }
                };
                let bold = HighlightStyle {
                    font_weight: Some(FontWeight::BOLD),
                    ..Default::default()
                };
                let highlights = matched.iter().map(|start| {
                    let letter = candidate.text[*start..].chars().next();
                    (*start..start + letter.map_or(1, char::len_utf8), bold)
                });
                let text = StyledText::new(candidate.text.clone()).with_highlights(highlights);
                let hover = Hsla::from(gray.alpha(3));
                div()
                    .id(("result", index))
                    .aria_label(candidate.text.clone())
                    .aria_selected(index == search.selected)
                    .flex()
                    .items_center()
                    .h(r(2.4))
                    .px(r(1.))
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .when(index == search.selected, |this| {
                        this.bg(Hsla::from(gray.alpha(4)))
                    })
                    .child(glyph)
                    .child(div().min_w(px(0.)).truncate().child(text))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if let Some(search) = &mut this.quick_search {
                            search.selected = index;
                        }
                        this.search_open(event.modifiers().secondary(cx), false, window, cx);
                    }))
                    .seen()
            })
            .collect();

        let panel = || {
            div()
                .mt(r(0.2))
                .py(r(0.4))
                .rounded(z(6.))
                .bg(Hsla::from(theme.panel_bg))
                .shadow_lg()
        };
        let list = match (rows.is_empty(), has_text) {
            (true, true) => Some(panel().child(div().px(r(1.)).py(r(0.4)).child("No Results"))),
            (true, false) => None,
            _ => Some(
                panel().child(
                    div()
                        .id("results")
                        .max_h(r(30.))
                        .overflow_y_scroll()
                        .children(rows),
                ),
            ),
        };
        let modifier = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        };
        let hints: [(&str, Vec<&str>, bool); 4] = [
            ("Open", vec!["Enter"], false),
            ("Alt Open", vec![modifier, "Enter"], true),
            ("Open In Background", vec!["Right Arrow"], true),
            ("Alt In Background", vec![modifier, "Right Arrow"], true),
        ];
        let help = (!has_text).then(|| {
            let rows = hints.map(|(name, keys, tables)| {
                div()
                    .flex()
                    .items_center()
                    .gap(r(0.4))
                    .py(r(0.3))
                    .text_size(r(0.95))
                    .child(div().w(r(10.)).child(name))
                    .children(keys.into_iter().map(|key| kbd(key, cx)))
                    .when(tables, |this| this.child("(tables only)"))
            });
            panel()
                .px(r(1.))
                .text_color(muted)
                .child(div().py(r(0.4)).child("Type a table name or query name"))
                .children(rows)
        });
        div()
            .id("quick-search")
            .key_context("QuickSearch")
            .on_action(cx.listener(|this, _: &crate::Cancel, window, cx| this.cancel(window, cx)))
            .on_action(cx.listener(|this, _: &crate::SelectUp, _, cx| this.search_move(false, cx)))
            .on_action(cx.listener(|this, _: &crate::SelectDown, _, cx| this.search_move(true, cx)))
            .on_action(cx.listener(|this, _: &crate::QuickSearchOpen, window, cx| {
                this.search_open(false, false, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &crate::QuickSearchAltOpen, window, cx| {
                    this.search_open(true, false, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::QuickSearchOpenInBackground, window, cx| {
                    this.search_open(false, true, window, cx);
                }),
            )
            .on_action(cx.listener(
                |this, _: &crate::QuickSearchAltOpenInBackground, window, cx| {
                    this.search_open(true, true, window, cx);
                },
            ))
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .items_center()
            .pt(r(2.4))
            .bg(Hsla::from(theme.overlay_subtle_bg))
            .text_color(Hsla::from(theme.panel_fg))
            .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx)))
            .child(
                div()
                    .id("quick-search-panel")
                    .w(z(500.))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(field)
                    .children(list)
                    .children(help),
            )
            .into_any_element()
    }
}
