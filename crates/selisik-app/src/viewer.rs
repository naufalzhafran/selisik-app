//! The JSON viewer in the right sidebar: the selected row as a tree.

use crate::overlay::Item;
use crate::sheet::Sheet;
use crate::table::{key_conditions, plain_columns};
use crate::{State, Workspace, cell};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_db::{Filter, ForeignKey, TableQuery, Value};
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};
use serde_json::{Map, Value as Json};
use std::collections::{HashMap, HashSet};

/// Longer text is cut until it is asked for.
const MAX_CHARS: usize = 30;

/// The names and indexes that lead to a value.
type Path = Vec<String>;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Token {
    Mark,
    Text,
    Number,
    Word,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Cut {
    No,
    /// Only the start is shown.
    Short,
    /// Long, and shown as a whole.
    Full,
}

#[derive(Clone, Debug, PartialEq)]
struct Line {
    depth: usize,
    path: Path,
    key: Option<String>,
    text: String,
    token: Token,
    /// Whether an object or a list is closed. `None` for what cannot close.
    folded: Option<bool>,
    comma: bool,
    cut: Cut,
}

/// A row that a foreign key points to.
struct Foreign {
    sheet: Sheet,
    keys: Vec<ForeignKey>,
}

struct Editing {
    path: Path,
    input: Entity<InputState>,
    _events: Subscription,
}

pub(crate) struct Viewer {
    filter: Entity<InputState>,
    list: ListState,
    lines: Vec<Line>,
    folded: HashSet<Path>,
    full: HashSet<Path>,
    foreign: HashMap<Path, Foreign>,
    /// The tab and the id of the row that is shown.
    row: Option<(i64, u64)>,
    wrap: bool,
    editing: Option<Editing>,
    /// Whether the lines have to be made again.
    pub stale: bool,
}

impl Viewer {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter keys by text or /regex/"));
        cx.subscribe(&filter, |this, _, event, cx| {
            if let InputEvent::Change = event {
                this.viewer_changed(cx);
            }
        })
        .detach();
        Self {
            filter,
            list: ListState::new(0, ListAlignment::Top, px(200.)),
            lines: vec![],
            folded: HashSet::new(),
            full: HashSet::new(),
            foreign: HashMap::new(),
            row: None,
            wrap: false,
            editing: None,
            stale: true,
        }
    }
}

/// The value of a column, with JSON that is stored as text read.
fn column_json(value: &Value, data_type: &str) -> Json {
    let Value::Text(text) = value else {
        return cell::json(value);
    };
    let text = text.trim();
    let looks = (text.starts_with('{') && text.ends_with('}'))
        || (text.starts_with('[') && text.ends_with(']'))
        || matches!(data_type.to_lowercase().as_str(), "json" | "jsonb");
    let read = looks.then(|| serde_json::from_str(text).ok()).flatten();
    read.unwrap_or_else(|| cell::json(value))
}

/// A row as an object. Foreign keys that were opened hold their row.
fn row_json(sheet: &Sheet, row: usize, at: &Path, foreign: &HashMap<Path, Foreign>) -> Json {
    let values = sheet.columns.iter().zip(&sheet.rows[row].values);
    let fields = values.map(|(column, value)| {
        let mut path = at.clone();
        path.push(column.name.clone());
        let value = match foreign.get(&path) {
            Some(target) if !target.sheet.rows.is_empty() => {
                row_json(&target.sheet, 0, &path, foreign)
            }
            _ => column_json(value, &column.data_type),
        };
        (column.name.clone(), value)
    });
    Json::Object(fields.collect())
}

/// Keeps the fields whose path contains the text, or matches `/regex/`.
fn filtered(value: &Json, filter: &str) -> Json {
    let regex = filter.strip_prefix('/').and_then(|rest| {
        let (pattern, flags) = rest.rsplit_once('/')?;
        let mut builder = regex::RegexBuilder::new(pattern);
        builder.case_insensitive(flags.contains('i')).build().ok()
    });
    let text = filter.to_lowercase();
    let matches = |path: &str| match &regex {
        Some(regex) => regex.is_match(path),
        None => path.to_lowercase().contains(&text),
    };
    fn pick(value: &Json, at: &str, matches: &dyn Fn(&str) -> bool) -> Option<Json> {
        match value {
            Json::Object(fields) if !fields.is_empty() || at.is_empty() => {
                let kept = fields.iter().filter_map(|(name, value)| {
                    let path = match at {
                        "" => name.clone(),
                        _ => format!("{at}.{name}"),
                    };
                    Some((name.clone(), pick(value, &path, matches)?))
                });
                let kept: Map<_, _> = kept.collect();
                (!kept.is_empty()).then_some(Json::Object(kept))
            }
            _ => matches(at).then(|| value.clone()),
        }
    }
    pick(value, "", &matches).unwrap_or_else(|| Json::Object(Map::new()))
}

fn add_lines(
    value: &Json,
    path: &Path,
    key: Option<String>,
    comma: bool,
    folded: &HashSet<Path>,
    full: &HashSet<Path>,
    lines: &mut Vec<Line>,
) {
    let line = Line {
        depth: path.len(),
        path: path.clone(),
        key,
        text: String::new(),
        token: Token::Mark,
        folded: None,
        comma,
        cut: Cut::No,
    };
    let (open, close, children): (_, _, Vec<(Option<String>, String, &Json)>) = match value {
        Json::Object(fields) => (
            "{",
            "}",
            fields
                .iter()
                .map(|(name, value)| (Some(name.clone()), name.clone(), value))
                .collect(),
        ),
        Json::Array(items) => (
            "[",
            "]",
            items
                .iter()
                .enumerate()
                .map(|(index, value)| (None, index.to_string(), value))
                .collect(),
        ),
        Json::String(text) => {
            let long = text.chars().count() > MAX_CHARS;
            let cut = match (long, full.contains(path)) {
                (false, _) => Cut::No,
                (true, false) => Cut::Short,
                (true, true) => Cut::Full,
            };
            let shown = match cut {
                Cut::Short => text.chars().take(MAX_CHARS).collect::<String>().into(),
                _ => value.clone(),
            };
            lines.push(Line {
                text: shown.to_string(),
                token: Token::Text,
                cut,
                ..line
            });
            return;
        }
        other => {
            let token = match other {
                Json::Number(_) => Token::Number,
                _ => Token::Word,
            };
            lines.push(Line {
                text: other.to_string(),
                token,
                ..line
            });
            return;
        }
    };
    if children.is_empty() {
        lines.push(Line {
            text: format!("{open}{close}"),
            ..line
        });
        return;
    }
    if folded.contains(path) {
        lines.push(Line {
            text: format!("{open}…{close}"),
            folded: Some(true),
            ..line
        });
        return;
    }
    let end = Line {
        key: None,
        text: close.into(),
        ..line.clone()
    };
    lines.push(Line {
        text: open.into(),
        folded: Some(false),
        comma: false,
        ..line
    });
    let count = children.len();
    for (index, (key, step, value)) in children.into_iter().enumerate() {
        let mut path = path.clone();
        path.push(step);
        add_lines(value, &path, key, index + 1 < count, folded, full, lines);
    }
    lines.push(end);
}

/// Replaces a value inside of another.
fn put(root: &mut Json, path: &[String], value: Json) {
    let mut at = root;
    for step in path {
        let next = match at {
            Json::Object(fields) => fields.get_mut(step),
            Json::Array(items) => step.parse::<usize>().ok().and_then(|at| items.get_mut(at)),
            _ => None,
        };
        let Some(next) = next else {
            return;
        };
        at = next;
    }
    *at = value;
}

fn at_path<'a>(root: &'a Json, path: &[String]) -> Option<&'a Json> {
    path.iter().try_fold(root, |at, step| match at {
        Json::Object(fields) => fields.get(step),
        Json::Array(items) => items.get(step.parse::<usize>().ok()?),
        _ => None,
    })
}

/// Every object and list below the whole.
fn all_folds(value: &Json, path: &Path, found: &mut HashSet<Path>) {
    let mut child = |name: String, value: &Json| {
        if value.is_object() || value.is_array() {
            let mut path = path.clone();
            path.push(name);
            all_folds(value, &path, found);
            found.insert(path);
        }
    };
    match value {
        Json::Object(fields) => fields.iter().for_each(|(name, v)| child(name.clone(), v)),
        Json::Array(items) => {
            let items = items.iter().enumerate();
            items.for_each(|(index, value)| child(index.to_string(), value));
        }
        _ => {}
    }
}

impl Workspace {
    fn viewer_mut(&mut self) -> Option<&mut Viewer> {
        self.session.as_mut().map(|session| &mut session.viewer)
    }

    pub(crate) fn viewer_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(viewer) = self.viewer_mut() {
            viewer.stale = true;
        }
        cx.notify();
    }

    /// The place of the selected row in the active table.
    fn viewed_row(&self, cx: &App) -> Option<(i64, usize, u64)> {
        let id = self.tabs()?.current()?.id;
        let grid = self.active_grid()?.read(cx);
        let (row, _) = grid.active()?;
        Some((id, row, grid.sheet.rows.get(row)?.id))
    }

    fn viewed_json(&self, cx: &App) -> Option<Json> {
        let (_, row, _) = self.viewed_row(cx)?;
        let sheet = &self.active_grid()?.read(cx).sheet;
        let foreign = &self.session.as_ref()?.viewer.foreign;
        Some(row_json(sheet, row, &vec![], foreign))
    }

    /// Makes the lines again if something changed.
    pub(crate) fn prepare_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !State::get(cx).settings().secondary_sidebar_open || self.session.is_none() {
            return;
        }
        let row = self.viewed_row(cx).map(|(tab, _, id)| (tab, id));
        let Some(viewer) = self.viewer_mut() else {
            return;
        };
        let other = viewer.row != row;
        if !other && !viewer.stale {
            return;
        }
        if other {
            viewer.row = row;
            viewer.foreign.clear();
            viewer.full.clear();
            viewer.editing = None;
        }
        viewer.stale = false;
        let term = viewer.filter.read(cx).value().trim().to_string();
        let mut json = self.viewed_json(cx);
        if let Some(json) = json.as_mut().filter(|_| !term.is_empty()) {
            *json = filtered(json, &term);
        }
        let Some(viewer) = self.viewer_mut() else {
            return;
        };
        let mut lines = Vec::new();
        if let Some(json) = &json {
            let (folded, full) = (&viewer.folded, &viewer.full);
            add_lines(json, &vec![], None, false, folded, full, &mut lines);
        }
        viewer.lines = lines;
        let top = viewer.list.logical_scroll_top();
        viewer.list.reset(viewer.lines.len());
        if !other {
            viewer.list.scroll_to(top);
        }
        if other {
            self.show_foreign_rows(window, cx);
        }
    }

    /// Opens the foreign keys of the selected row, if that is wanted.
    pub(crate) fn show_foreign_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.viewer_changed(cx);
        let settings = State::get(cx).settings();
        if !settings.expand_foreign_keys || !settings.secondary_sidebar_open {
            return;
        }
        let row = self.viewed_row(cx).map(|(tab, _, id)| (tab, id));
        let shown = self.session.as_ref().map(|session| session.viewer.row);
        // Otherwise it happens when the row is shown.
        if row.is_none() || shown != Some(row) {
            return;
        }
        let Some(table) = self.active_table() else {
            return;
        };
        let names = table.keys.iter().filter_map(|key| key.from_columns.first());
        let names: HashSet<_> = names.cloned().collect();
        for name in names {
            self.expand_key(vec![name], window, cx);
        }
    }

    /// The key that starts at a value, if it can be opened.
    fn key_at(&self, path: &Path, cx: &App) -> Option<(ForeignKey, Vec<selisik_db::Condition>)> {
        let (column, parent) = path.split_last()?;
        let session = self.session.as_ref()?;
        let foreign = &session.viewer.foreign;
        if foreign.contains_key(path) {
            return None;
        }
        let table = self.active_table()?;
        let grid;
        let (sheet, keys, row) = if parent.is_empty() {
            grid = table.grid.read(cx);
            let (_, row, _) = self.viewed_row(cx)?;
            (&grid.sheet, &table.keys, row)
        } else {
            let target = foreign.get(parent)?;
            (&target.sheet, &target.keys, 0)
        };
        let mut keys: Vec<_> = keys
            .iter()
            .filter(|key| key.from_columns.contains(column))
            .collect();
        keys.sort_by_key(|key| key.from_columns.len());
        keys.into_iter()
            .find_map(|key| Some((key.clone(), key_conditions(key, sheet, row)?)))
    }

    fn expand_key(&mut self, path: Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some((key, conditions)) = self.key_at(&path, cx) else {
            return;
        };
        let Some(session) = &self.session else {
            return;
        };
        let (driver, row) = (session.driver.clone(), session.viewer.row);
        let query = TableQuery {
            table: key.to,
            filter: Filter::Conditions(conditions),
            limit: Some(1),
            ..TableQuery::default()
        };
        let work = async move {
            let columns = driver.list_columns(Some(&query.table)).await?;
            let keys = driver.outgoing_keys(&query.table).await?;
            let rows = driver.select(&query).await?;
            Ok((columns, keys, rows))
        };
        let done = move |this: &mut Self, result, window: &mut Window, cx: &mut Context<Self>| {
            let Some((columns, keys, rows)) = this.check_driver(result, window, cx) else {
                return;
            };
            let Some(viewer) = this.viewer_mut().filter(|viewer| viewer.row == row) else {
                return;
            };
            let (columns, rows) = plain_columns(columns, rows);
            let sheet = Sheet::new(columns, vec![], rows);
            viewer.foreign.insert(path, Foreign { sheet, keys });
            this.viewer_changed(cx);
        };
        self.run_in_session(work, done, window, cx);
    }

    /// Whether a value can be changed here: not in other tables, and no keys.
    fn can_edit_path(&self, path: &Path, cx: &App) -> bool {
        let find = || {
            let grid = self.active_grid()?.read(cx);
            let (_, row, _) = self.viewed_row(cx)?;
            let name = path.first()?;
            let column = grid.sheet.columns.iter().position(|c| c.name == *name)?;
            let table = self.active_table();
            let foreign = table.is_some_and(|table| !table.keys_of(name).is_empty());
            let is_key = grid.sheet.keys.contains(&column) || foreign;
            Some(!is_key && grid.can_edit(row, column))
        };
        find().unwrap_or(false)
    }

    fn edit_path(&mut self, path: Path, window: &mut Window, cx: &mut Context<Self>) {
        let text = self
            .viewed_json(cx)
            .and_then(|json| at_path(&json, &path).map(Json::to_string));
        let Some(text) = text else {
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(text));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => this.submit_path(window, cx),
            InputEvent::Blur => {
                if let Some(viewer) = this.viewer_mut() {
                    viewer.editing = None;
                }
                cx.notify();
            }
            _ => {}
        });
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        if let Some(viewer) = self.viewer_mut() {
            viewer.editing = Some(Editing {
                path,
                input,
                _events: events,
            });
        }
        cx.notify();
    }

    fn submit_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.viewer_mut().and_then(|viewer| viewer.editing.take()) else {
            return;
        };
        let typed = editing.input.read(cx).value();
        let typed: Json = match serde_json::from_str(&typed) {
            Ok(typed) => typed,
            Err(_) => {
                self.toast(Tone::Danger, "Invalid JSON content", window, cx);
                if let Some(viewer) = self.viewer_mut() {
                    viewer.editing = Some(editing);
                }
                return;
            }
        };
        let grid = self.active_grid().cloned();
        let (Some((_, row, _)), Some(grid)) = (self.viewed_row(cx), grid) else {
            return;
        };
        let sheet = &grid.read(cx).sheet;
        let name = &editing.path[0];
        let Some(index) = sheet.columns.iter().position(|column| column.name == *name) else {
            return;
        };
        let (column, before) = (&sheet.columns[index], &sheet.rows[row].values[index]);
        let value = changed_value(&editing.path[1..], typed, column, before);
        match value {
            Ok(value) => grid.update(cx, |grid, cx| grid.set(vec![(row, index, value)], cx)),
            Err(problem) => self.toast(Tone::Danger, problem, window, cx),
        }
        self.focus.focus(window, cx);
        self.viewer_changed(cx);
    }

    fn viewer_menu(&self, cx: &App) -> Vec<Item> {
        let expand = State::get(cx).settings().expand_foreign_keys;
        let wrap = self
            .session
            .as_ref()
            .is_some_and(|session| session.viewer.wrap);
        vec![
            Item::new("Copy Visible", |this, _, cx| {
                let Some(session) = &this.session else {
                    return;
                };
                let filter = session.viewer.filter.read(cx).value().trim().to_string();
                if let Some(mut json) = this.viewed_json(cx) {
                    if !filter.is_empty() {
                        json = filtered(&json, &filter);
                    }
                    let text = serde_json::to_string_pretty(&json).unwrap_or_default();
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }),
            Item::new("Collapse all", |this, _, cx| {
                let json = this.viewed_json(cx);
                if let (Some(json), Some(viewer)) = (json, this.viewer_mut()) {
                    all_folds(&json, &vec![], &mut viewer.folded);
                }
                this.viewer_changed(cx);
            }),
            Item::new("Expand all", |this, _, cx| {
                if let Some(viewer) = this.viewer_mut() {
                    viewer.folded.clear();
                }
                this.viewer_changed(cx);
            }),
            Item::new("Always Expand Foreign Keys", |this, window, cx| {
                State::update_settings(cx, |settings| {
                    settings.expand_foreign_keys = !settings.expand_foreign_keys;
                });
                this.show_foreign_rows(window, cx);
            })
            .checked(expand),
            Item::new("Wrap Text", |this, _, cx| {
                if let Some(viewer) = this.viewer_mut() {
                    viewer.wrap = !viewer.wrap;
                }
                this.viewer_changed(cx);
            })
            .checked(wrap),
        ]
    }

    pub(crate) fn render_viewer(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(session) = &self.session else {
            return div().into_any_element();
        };
        let viewer = &session.viewer;
        let gray = Hsla::from(theme(cx).palette.gray.solid(10));
        if viewer.lines.is_empty() {
            let text = match self.active_grid() {
                Some(_) => "No Data",
                None => "Open a table to view its data",
            };
            return div()
                .id("viewer-empty")
                .aria_label(text)
                .p(r(0.8))
                .text_size(r(0.85))
                .text_color(gray)
                .child(text)
                .seen();
        }
        let more = icon_button("viewer-menu", icons::MORE_VERT, "Viewer options", 17., cx);
        let items = |this: &Self, _: &mut Window, cx: &mut Context<Self>| this.viewer_menu(cx);
        let field = text_field("viewer-filter", &viewer.filter, None, window, cx);
        let lines = list(
            viewer.list.clone(),
            cx.processor(|this, index: usize, window, cx| {
                this.render_viewer_line(index, window, cx)
            }),
        )
        .size_full();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(r(0.25))
                    .px(r(0.6))
                    .pb(r(0.4))
                    .child(field)
                    .child(self.with_menu("viewer-menu", more, items, cx)),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .child(lines)
                    .child(Scrollbar::vertical(&viewer.list).id("viewer-scroll")),
            )
            .into_any_element()
    }

    fn render_viewer_line(
        &self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(session) = &self.session else {
            return div().into_any_element();
        };
        let viewer = &session.viewer;
        let Some(line) = viewer.lines.get(index) else {
            return div().into_any_element();
        };
        let theme = theme(cx);
        let palette = &theme.palette;
        let muted = Hsla::from(palette.gray.solid(10));
        let link = Hsla::from(palette.primary.solid(11));
        // What changed is marked at the edge.
        let mark = (line.depth == 1 && line.key.is_some()).then(|| {
            let (_, row, _) = self.viewed_row(cx)?;
            let sheet = &self.active_grid()?.read(cx).sheet;
            let column = sheet.columns.iter().position(|c| c.name == line.path[0])?;
            let content = &sheet.rows[row];
            if content.deleted {
                Some(palette.red.solid(9))
            } else if content.saved.is_none() {
                Some(palette.green.solid(9))
            } else {
                let edited = sheet.is_edited(row, column);
                edited.then(|| palette.yellow.solid(9))
            }
        });
        let color = match line.token {
            Token::Mark => theme.app_fg,
            Token::Text => palette.green.solid(11),
            Token::Number => palette.orange.solid(11),
            Token::Word => palette.purple.solid(11),
        };
        let path = line.path.clone();
        let leaf = line.token != Token::Mark;
        let foreign = leaf && self.key_at(&path, cx).is_some();
        let wraps = viewer.wrap || line.cut == Cut::Full;
        let fold = line.folded.map(|folded| {
            let path = path.clone();
            let glyph = if folded {
                icons::CHEVRON_RIGHT
            } else {
                icons::EXPAND_MORE
            };
            div()
                .id(("viewer-fold", index))
                .role(Role::Button)
                .aria_label(if folded { "Expand" } else { "Collapse" })
                .cursor_pointer()
                .text_color(muted)
                .child(icon(glyph).text_size(z(14.)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(viewer) = this.viewer_mut()
                        && !viewer.folded.remove(&path)
                    {
                        viewer.folded.insert(path.clone());
                    }
                    this.viewer_changed(cx);
                }))
                .seen()
        });
        let editing = viewer.editing.as_ref();
        let editing = editing.filter(|editing| leaf && editing.path == path);
        let value = match editing {
            Some(editing) => text_field("viewer-value", &editing.input, None, window, cx),
            None => {
                let can_edit = leaf && !foreign && self.can_edit_path(&path, cx);
                let (open, own) = (path.clone(), path.clone());
                div()
                    .id(("viewer-text", index))
                    .aria_label(line.text.clone())
                    .min_w(px(0.))
                    .map(|this| match wraps {
                        true => this.whitespace_normal(),
                        false => this.truncate(),
                    })
                    .text_color(if foreign { link } else { color.into() })
                    .when(foreign, |this| {
                        this.cursor_pointer()
                            .underline()
                            .tooltip(tooltip("Expand foreign key"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.expand_key(open.clone(), window, cx);
                            }))
                    })
                    .when(can_edit, |this| {
                        this.cursor_text()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.edit_path(own.clone(), window, cx);
                            }))
                    })
                    .child(line.text.clone())
                    .seen()
            }
        };
        let cut = (line.cut != Cut::No && editing.is_none()).then(|| {
            let label = match line.cut {
                Cut::Short => "Show more",
                _ => "Show less",
            };
            div()
                .id(("viewer-more", index))
                .role(Role::Button)
                .aria_label(label)
                .flex_none()
                .ml(r(0.4))
                .text_size(r(0.7))
                .text_color(link)
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(viewer) = this.viewer_mut()
                        && !viewer.full.remove(&path)
                    {
                        viewer.full.insert(path.clone());
                    }
                    this.viewer_changed(cx);
                }))
                .seen()
        });
        div()
            .flex()
            .items_start()
            .w_full()
            .min_h(z(19.))
            .pr(r(0.8))
            .text_size(r(0.8))
            .font_family(crate::home::MONO)
            .child(
                div()
                    .flex_none()
                    .w(z(3.))
                    .h(z(19.))
                    .when_some(mark.flatten(), |this, color| this.bg(Hsla::from(color))),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .w(z(18.))
                    .h(z(19.))
                    .children(fold),
            )
            .child(div().flex_none().w(z(12. * line.depth as f32)))
            .children(line.key.as_ref().map(|key| {
                let name = Json::from(key.as_str()).to_string();
                div()
                    .flex_none()
                    .mr(r(0.4))
                    .text_color(Hsla::from(palette.blue.solid(11)))
                    .child(format!("{name}:"))
            }))
            .child(value)
            .when(line.comma && editing.is_none(), |this| this.child(","))
            .children(cut)
            .into_any_element()
    }
}

/// The new value of a column after a part of it was changed.
fn changed_value(
    path: &[String],
    typed: Json,
    column: &selisik_db::Column,
    before: &Value,
) -> Result<Value, String> {
    if path.is_empty() {
        return match typed {
            Json::Null => Ok(Value::Null),
            typed if matches!(before, Value::Json(_)) => Ok(Value::Json(typed)),
            Json::String(text) => cell::parse(&text, column, before),
            other => cell::parse(&other.to_string(), column, before),
        };
    }
    let mut root = column_json(before, &column.data_type);
    put(&mut root, path, typed);
    match before {
        Value::Json(_) => Ok(Value::Json(root)),
        _ => cell::parse(&root.to_string(), column, before),
    }
}

#[cfg(test)]
mod tests {
    use super::{HashSet, Json, Line, Path, Value, add_lines, changed_value, filtered};
    use selisik_db::Column;
    use serde_json::json;

    fn path(steps: &[&str]) -> Path {
        steps.iter().map(|step| step.to_string()).collect()
    }

    fn text(json: &Json, folded: &HashSet<Path>, full: &HashSet<Path>) -> Vec<String> {
        let mut lines = Vec::new();
        add_lines(json, &vec![], None, false, folded, full, &mut lines);
        let line = |line: &Line| {
            let key = line.key.as_ref().map(|key| format!("{key}: "));
            let comma = if line.comma { "," } else { "" };
            let indent = " ".repeat(line.depth);
            format!("{indent}{}{}{comma}", key.unwrap_or_default(), line.text)
        };
        lines.iter().map(line).collect()
    }

    #[test]
    fn writes_lines() {
        let json = json!({"a": [1, null], "b": "x".repeat(40), "c": {}});
        let (none, a) = (HashSet::new(), HashSet::from([path(&["a"])]));
        let short = format!(" b: \"{}\",", "x".repeat(30));
        let lines = text(&json, &none, &none);
        assert_eq!(lines[..5], ["{", " a: [", "  1,", "  null", " ],"]);
        assert_eq!(lines[5..], [short.as_str(), " c: {}", "}"]);
        let lines = text(&json, &a, &HashSet::from([path(&["b"])]));
        assert_eq!(lines[1], " a: […],");
        assert_eq!(lines[2].len(), short.len() + 10);
    }

    #[test]
    fn filters_keys() {
        let json = json!({"id": 1, "address": {"city": "Oslo", "zip": "1"}, "cities": [1]});
        let both = json!({"address": {"city": "Oslo"}, "cities": [1]});
        assert_eq!(filtered(&json, "CIT"), both);
        assert_eq!(filtered(&json, "/^id$/"), json!({"id": 1}));
        let whole = json!({"address": {"city": "Oslo", "zip": "1"}});
        assert_eq!(filtered(&json, "address"), whole);
        assert_eq!(filtered(&json, "nothing"), json!({}));
    }

    #[test]
    fn changes_a_part() {
        let column = |data_type: &str| Column {
            data_type: data_type.into(),
            ..Column::default()
        };
        let before = Value::from(r#"{"a":[1,2]}"#);
        let after = changed_value(&path(&["a", "1"]), json!("x"), &column("text"), &before);
        assert_eq!(after, Ok(r#"{"a":[1,"x"]}"#.into()));
        let before = Value::Json(json!({"a": 1}));
        let after = changed_value(&path(&["a"]), json!(null), &column("json"), &before);
        assert_eq!(after, Ok(Value::Json(json!({"a": null}))));
        let after = changed_value(&[], json!(7), &column("int"), &5.into());
        assert_eq!(after, Ok(7.into()));
    }
}
