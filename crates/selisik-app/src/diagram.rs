//! The tables of a database and how they refer to each other, as a picture.

use crate::layout::arrange;
use crate::overlay::{Dialog, Item, MenuPlace};
use crate::picture::{Colors, PictureForm};
use crate::table::plural;
use crate::{State, Workspace};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::ConnectionKind;
use selisik_core::tab::{Tab, TabKind};
use selisik_db::{Column, Driver, ForeignKey, NameFilter, TableKind, TableRef};
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};
use serde_json::{Value as Json, json};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

pub(crate) const HEADER: f32 = 35.;
pub(crate) const ROW: f32 = 36.;
pub(crate) const FONT: f32 = 14.;
/// Around the tables of a schema, and above them for its name.
const FRAME: f32 = 42.;
const SCHEMA_GAP: f32 = 100.;
/// How far a line ends from a table. The marker is in between.
const MARKER: f32 = 18.;
const MIN_ZOOM: f32 = 0.03;
const MAX_ZOOM: f32 = 2.;
/// How many tables are read at the same time.
const READERS: usize = 4;
/// The longest type that is shown.
const TYPE: usize = 28;

/// What a diagram shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Scope {
    All,
    Schema(String),
    /// A table and those it is related to.
    Table(TableRef),
}

impl Scope {
    fn of(tab: &Tab) -> Self {
        match (&tab.schema, &tab.entity) {
            (schema, Some(name)) => Self::Table(TableRef {
                schema: schema.clone(),
                name: name.clone(),
            }),
            (Some(schema), None) => Self::Schema(schema.clone()),
            (None, None) => Self::All,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct NodeColumn {
    pub name: String,
    pub data_type: String,
    pub primary: bool,
    pub foreign: bool,
    /// Whether another table refers to it.
    referenced: bool,
}

impl NodeColumn {
    fn is_key(&self) -> bool {
        self.primary || self.foreign || self.referenced
    }
}

/// A table of the diagram.
#[derive(Clone, Debug, Default)]
pub(crate) struct Node {
    pub table: TableRef,
    columns: Vec<NodeColumn>,
    pub at: Point<f32>,
    pub width: f32,
    hidden: bool,
}

impl Node {
    /// The columns that are shown: the keys, then the others.
    pub fn shown(&self, all: bool) -> impl Iterator<Item = &NodeColumn> {
        let keys = self.columns.iter().filter(|column| column.is_key());
        keys.chain(
            self.columns
                .iter()
                .filter(move |column| all && !column.is_key()),
        )
    }

    pub fn height(&self, all: bool) -> f32 {
        HEADER + ROW * self.shown(all).count() as f32
    }

    pub fn title(&self) -> String {
        match &self.table.schema {
            Some(schema) => format!("{schema}.{}", self.table.name),
            None => self.table.name.clone(),
        }
    }

    fn bounds(&self, all: bool) -> Bounds<f32> {
        Bounds {
            origin: self.at,
            size: size(self.width, self.height(all)),
        }
    }

    /// The middle of the row of a column.
    fn row(&self, name: &str) -> f32 {
        // Keys are always shown.
        let row = self.shown(false).position(|column| column.name == name);
        row.map_or(HEADER / 2., |row| HEADER + ROW * (row as f32 + 0.5))
    }
}

/// A foreign key, by one of its columns.
#[derive(Clone, Debug, PartialEq)]
struct Link {
    from: usize,
    column: String,
    to: usize,
    target: String,
}

/// The end of a line at a table.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum End {
    One,
    Many,
}

/// The line of a link, from the end of one marker to that of the other.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Curve {
    pub from: Point<f32>,
    pub bend: [Point<f32>; 2],
    pub to: Point<f32>,
    /// The directions to the tables, and what is drawn there.
    pub ends: [(Point<f32>, End); 2],
    /// Whether it is chosen, or belongs to a table that is.
    pub state: Mark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Mark {
    #[default]
    None,
    Near,
    Selected,
}

impl Curve {
    fn at(&self, part: f32) -> Point<f32> {
        let rest = 1. - part;
        let weights = [
            rest * rest * rest,
            3. * rest * rest * part,
            3. * rest * part * part,
            part * part * part,
        ];
        let points = [self.from, self.bend[0], self.bend[1], self.to];
        let mut sum = point(0., 0.);
        for (at, weight) in points.iter().zip(weights) {
            sum.x += at.x * weight;
            sum.y += at.y * weight;
        }
        sum
    }

    /// The lines of the markers, from the curve to the tables.
    pub fn markers(&self) -> Vec<[Point<f32>; 2]> {
        let ends = [self.from, self.to].into_iter().zip(self.ends);
        let lines = ends.flat_map(|(at, (direction, end))| {
            // Along the line and across it.
            let place = |along: f32, across: f32| {
                point(
                    at.x + (direction.x * along - direction.y * across) * 1.8,
                    at.y + (direction.y * along + direction.x * across) * 1.8,
                )
            };
            let mut lines = vec![[place(0., 0.), place(8., 0.)]];
            match end {
                End::One => lines.push([place(4., 4.), place(4., -4.)]),
                End::Many => lines.extend([
                    [place(8., -4.), place(0., 0.)],
                    [place(0., 0.), place(8., 4.)],
                    [place(0., 4.), place(0., -4.)],
                ]),
            }
            lines
        });
        lines.collect()
    }
}

#[derive(Clone, Copy)]
enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    fn direction(self) -> Point<f32> {
        match self {
            Self::Left => point(-1., 0.),
            Self::Right => point(1., 0.),
            Self::Top => point(0., -1.),
            Self::Bottom => point(0., 1.),
        }
    }

    fn is_flat(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

/// The side of `one` that faces `other`.
fn facing(one: Bounds<f32>, other: Bounds<f32>) -> Side {
    let middle = |bounds: Bounds<f32>| {
        point(
            bounds.origin.x + bounds.size.width / 2.,
            bounds.origin.y + bounds.size.height / 2.,
        )
    };
    let (one, other) = (middle(one), middle(other));
    if (one.x - other.x).abs() > (one.y - other.y).abs() {
        if one.x > other.x {
            Side::Left
        } else {
            Side::Right
        }
    } else if one.y > other.y {
        Side::Top
    } else {
        Side::Bottom
    }
}

/// How far a line goes straight, given how far the other end is that way.
fn reach(distance: f32) -> f32 {
    match distance >= 0. {
        true => distance / 2.,
        false => 0.25 * 25. * (-distance).sqrt(),
    }
}

/// What a diagram is made of.
#[derive(Clone, Debug, Default)]
pub(crate) struct Graph {
    pub nodes: Vec<Node>,
    links: Vec<Link>,
    selected: BTreeSet<usize>,
    link: Option<usize>,
    pub all_columns: bool,
}

impl Graph {
    fn new(tables: Vec<Loaded>) -> Self {
        let mut graph = Self::default();
        let places = tables.iter().enumerate();
        let places: HashMap<_, _> = places
            .map(|(at, loaded)| (loaded.table.clone(), at))
            .collect();
        for loaded in &tables {
            let columns = loaded.columns.iter().map(|column| NodeColumn {
                name: column.name.clone(),
                data_type: match column.data_type.char_indices().nth(TYPE) {
                    Some((end, _)) => format!("{}…", &column.data_type[..end]),
                    None => column.data_type.clone(),
                },
                primary: loaded.primary.contains(&column.name),
                ..NodeColumn::default()
            });
            graph.nodes.push(Node {
                table: loaded.table.clone(),
                columns: columns.collect(),
                ..Node::default()
            });
        }
        for key in tables.iter().flat_map(|loaded| &loaded.keys) {
            let ends = places.get(&key.from).zip(places.get(&key.to));
            let pairs = key.from_columns.iter().zip(&key.to_columns);
            for (column, target) in pairs {
                if let Some(from) = places.get(&key.from) {
                    graph.mark(*from, column, |column| column.foreign = true);
                }
                if let Some((from, to)) = ends {
                    graph.mark(*to, target, |column| column.referenced = true);
                    let link = Link {
                        from: *from,
                        column: column.clone(),
                        to: *to,
                        target: target.clone(),
                    };
                    if !graph.links.contains(&link) {
                        graph.links.push(link);
                    }
                }
            }
        }
        graph
    }

    fn mark(&mut self, node: usize, name: &str, change: impl FnOnce(&mut NodeColumn)) {
        let mut columns = self.nodes[node].columns.iter_mut();
        if let Some(column) = columns.find(|column| column.name == name) {
            change(column);
        }
    }

    pub fn visible(&self) -> impl Iterator<Item = (usize, &Node)> {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| !node.hidden)
    }

    /// Places tables next to those they refer to, and schemas next to each
    /// other. `placed` stay where they are, and the others go below them.
    fn arrange(&mut self, placed: &BTreeSet<usize>) {
        let mut schemas: BTreeMap<Option<String>, Vec<usize>> = BTreeMap::new();
        for (index, node) in self.nodes.iter().enumerate() {
            if !placed.contains(&index) {
                schemas
                    .entry(node.table.schema.clone())
                    .or_default()
                    .push(index);
            }
        }
        let below = placed.iter().map(|index| {
            let node = &self.nodes[*index];
            node.at.y + node.height(self.all_columns) + FRAME * 3.
        });
        let top = below.fold(0., f32::max);
        let mut left = 0.;
        for nodes in schemas.into_values() {
            let sizes: Vec<_> = nodes
                .iter()
                .map(|index| {
                    let node = &self.nodes[*index];
                    (node.width, node.height(self.all_columns))
                })
                .collect();
            let place = |index: usize| nodes.iter().position(|node| *node == index);
            let links = self.links.iter();
            let links = links.filter_map(|link| place(link.from).zip(place(link.to)));
            let links: Vec<_> = links.collect();
            let mut right = left;
            for ((index, (x, y)), (width, _)) in
                nodes.iter().zip(arrange(&sizes, &links)).zip(&sizes)
            {
                self.nodes[*index].at = point(left + x, top + y);
                right = f32::max(right, left + x + width);
            }
            left = right + FRAME * 2. + SCHEMA_GAP;
        }
    }

    /// Where the visible tables are, with some space.
    pub fn bounds(&self) -> Option<Bounds<f32>> {
        let frames = self.frames();
        let frames = frames.iter().map(|(_, bounds)| *bounds);
        let nodes = self
            .visible()
            .map(|(_, node)| node.bounds(self.all_columns));
        nodes.chain(frames).reduce(joined)
    }

    /// The schemas that have visible tables, and where they are.
    pub fn frames(&self) -> Vec<(&str, Bounds<f32>)> {
        let mut frames: BTreeMap<&str, Bounds<f32>> = BTreeMap::new();
        for (_, node) in self.visible() {
            if let Some(schema) = &node.table.schema {
                let bounds = node.bounds(self.all_columns);
                let frame = frames.entry(schema).or_insert(bounds);
                *frame = joined(*frame, bounds);
            }
        }
        let frames = frames.into_iter().map(|(name, bounds)| {
            let bounds = Bounds {
                origin: point(bounds.origin.x - FRAME, bounds.origin.y - FRAME),
                size: size(
                    bounds.size.width + FRAME * 2.,
                    bounds.size.height + FRAME * 2.,
                ),
            };
            (name, bounds)
        });
        frames.collect()
    }

    pub fn mark_of(&self, index: usize) -> Mark {
        if self.selected.contains(&index) {
            return Mark::Selected;
        }
        let mut links = self.links.iter().enumerate();
        let near = links.any(|(at, link)| {
            let other = match (link.from == index, link.to == index) {
                (true, _) => link.to,
                (_, true) => link.from,
                _ => return false,
            };
            self.selected.contains(&other) || self.link == Some(at)
        });
        if near { Mark::Near } else { Mark::None }
    }

    /// The lines between visible tables, by their links.
    pub fn curves(&self) -> Vec<(usize, Curve)> {
        // Lines at the top and the bottom are spread over the width.
        let (mut out, mut into) = (vec![0; self.nodes.len()], vec![0; self.nodes.len()]);
        let shown = |link: &&(usize, &Link)| {
            !self.nodes[link.1.from].hidden && !self.nodes[link.1.to].hidden
        };
        let links: Vec<_> = self.links.iter().enumerate().collect();
        let links: Vec<_> = links.iter().filter(shown).collect();
        for (_, link) in &links {
            out[link.from] += 1;
            into[link.to] += 1;
        }
        let (mut out_at, mut into_at) = (vec![0; self.nodes.len()], vec![0; self.nodes.len()]);
        let curves = links.into_iter().map(|(index, link)| {
            out_at[link.from] += 1;
            into_at[link.to] += 1;
            let state = if self.link == Some(*index) {
                Mark::Selected
            } else if self.selected.contains(&link.from) || self.selected.contains(&link.to) {
                Mark::Near
            } else {
                Mark::None
            };
            let (from, to) = (&self.nodes[link.from], &self.nodes[link.to]);
            let ends = [self.start(link), End::One];
            let rows = (
                from.at.y + from.row(&link.column),
                to.at.y + to.row(&link.target),
            );
            if link.from == link.to {
                let x = from.at.x + from.width + MARKER;
                let left = Side::Left.direction();
                let curve = Curve {
                    from: point(x, rows.0),
                    bend: [point(x + 50., rows.0), point(x + 50., rows.1)],
                    to: point(x, rows.1),
                    ends: ends.map(|end| (left, end)),
                    state,
                };
                return (*index, curve);
            }
            let boxes = [from.bounds(self.all_columns), to.bounds(self.all_columns)];
            let sides = [facing(boxes[0], boxes[1]), facing(boxes[1], boxes[0])];
            let spread = [
                (out_at[link.from], out[link.from]),
                (into_at[link.to], into[link.to]),
            ];
            let place = |at: usize, row: f32| {
                let (area, side) = (boxes[at], sides[at]);
                let (number, count) = spread[at];
                let part = number as f32 / (count + 1) as f32;
                let across = area.origin.x + area.size.width * part;
                match side {
                    Side::Left => point(area.origin.x - MARKER, row),
                    Side::Right => point(area.origin.x + area.size.width + MARKER, row),
                    Side::Top => point(across, area.origin.y - MARKER),
                    Side::Bottom => point(across, area.origin.y + area.size.height + MARKER),
                }
            };
            let (start, end) = (place(0, rows.0), place(1, rows.1));
            let bend = |side: Side, own: Point<f32>, other: Point<f32>| {
                let direction = side.direction();
                let far = match side.is_flat() {
                    true => reach((other.x - own.x) * direction.x),
                    false => reach((other.y - own.y) * direction.y),
                };
                point(own.x + direction.x * far, own.y + direction.y * far)
            };
            let towards = |side: Side| {
                let direction = side.direction();
                point(-direction.x, -direction.y)
            };
            let curve = Curve {
                from: start,
                bend: [bend(sides[0], start, end), bend(sides[1], end, start)],
                to: end,
                ends: [(towards(sides[0]), ends[0]), (towards(sides[1]), ends[1])],
                state,
            };
            (*index, curve)
        });
        let mut curves: Vec<_> = curves.collect();
        // The chosen ones on top.
        curves.sort_by_key(|(_, curve)| curve.state);
        curves
    }

    /// A key that identifies its row can only be there once.
    fn start(&self, link: &Link) -> End {
        let node = &self.nodes[link.from];
        let composite = node.columns.iter().filter(|column| column.primary).count() > 1;
        let mut columns = node.columns.iter();
        let own = columns.any(|column| column.name == link.column && column.primary);
        if own && !composite {
            End::One
        } else {
            End::Many
        }
    }

    fn to_json(&self) -> String {
        let entities = self.nodes.iter().map(|node| {
            json!({
                "id": node.title(),
                "position": {"x": node.at.x, "y": node.at.y},
                "hidden": node.hidden,
            })
        });
        json!({"version": 1, "entities": entities.collect::<Vec<_>>()}).to_string()
    }

    /// Puts tables where they were. Returns which ones were known.
    fn restore(&mut self, state: &str) -> BTreeSet<usize> {
        let state: Json = serde_json::from_str(state).unwrap_or_default();
        let entities = state["entities"].as_array();
        let known: HashMap<_, _> = entities
            .into_iter()
            .flatten()
            .filter_map(|entity| {
                let number = |name: &str| entity["position"][name].as_f64().map(|at| at as f32);
                let at = point(number("x")?, number("y")?);
                let hidden = entity["hidden"].as_bool().unwrap_or_default();
                Some((entity["id"].as_str()?, (at, hidden)))
            })
            .collect();
        let mut found = BTreeSet::new();
        for (index, node) in self.nodes.iter_mut().enumerate() {
            if let Some((at, hidden)) = known.get(&*node.title()) {
                (node.at, node.hidden) = (*at, *hidden);
                found.insert(index);
            }
        }
        found
    }
}

fn joined(one: Bounds<f32>, other: Bounds<f32>) -> Bounds<f32> {
    let left = one.origin.x.min(other.origin.x);
    let top = one.origin.y.min(other.origin.y);
    let right = (one.origin.x + one.size.width).max(other.origin.x + other.size.width);
    let bottom = (one.origin.y + one.size.height).max(other.origin.y + other.size.height);
    Bounds {
        origin: point(left, top),
        size: size(right - left, bottom - top),
    }
}

/// A table as the database describes it.
#[derive(Clone, Debug, Default)]
struct Loaded {
    table: TableRef,
    columns: Vec<Column>,
    primary: Vec<String>,
    keys: Vec<ForeignKey>,
}

/// How many tables of how many were read.
type Reading = Arc<(AtomicUsize, AtomicUsize)>;

/// Schemas of PostgreSQL itself. Shown only when asked for by name.
fn is_system(schema: &str) -> bool {
    let starts = ["pg_toast", "pg_temp_", "pg_internal"];
    matches!(schema, "pg_catalog" | "information_schema")
        || starts.iter().any(|start| schema.starts_with(start))
}

async fn load(
    driver: Arc<dyn Driver>,
    scope: Scope,
    reading: Reading,
) -> selisik_db::Result<Vec<Loaded>> {
    let mut tables = Vec::new();
    if let Scope::Table(table) = &scope {
        let table = driver.resolve(table);
        let outgoing = driver.outgoing_keys(&table).await?;
        let incoming = driver.incoming_keys(&table).await?;
        tables.push(table);
        let others = outgoing.into_iter().map(|key| key.to);
        for other in others.chain(incoming.into_iter().map(|key| key.from)) {
            if !tables.contains(&other) {
                tables.push(other);
            }
        }
    } else {
        let listed = driver.list_tables(&NameFilter::default()).await?;
        let listed = listed.iter().filter(|table| {
            let inside = match &scope {
                Scope::Schema(schema) => table.schema.as_ref() == Some(schema),
                _ => !table.schema.as_deref().is_some_and(is_system),
            };
            // A partition has the columns of its table.
            inside && table.kind == TableKind::Table && !table.is_partition
        });
        tables.extend(listed.map(|table| table.table_ref()));
    }
    let mut columns: HashMap<TableRef, Vec<Column>> = HashMap::new();
    if !matches!(scope, Scope::Table(_)) {
        for column in driver.list_columns(None).await? {
            let table = TableRef {
                schema: column.schema.clone(),
                name: column.table.clone(),
            };
            columns.entry(table).or_default().push(column);
        }
    }
    reading.1.store(tables.len(), Ordering::Relaxed);
    let tables = Arc::new(tables);
    let next = Arc::new(AtomicUsize::new(0));
    let columns = Arc::new(columns);
    let mut readers = tokio::task::JoinSet::new();
    for _ in 0..READERS {
        let (driver, tables, next) = (driver.clone(), tables.clone(), next.clone());
        let (columns, reading) = (columns.clone(), reading.clone());
        readers.spawn(async move {
            let mut read = Vec::new();
            loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(table) = tables.get(index) else {
                    return Ok::<_, selisik_db::Error>(read);
                };
                let own = match columns.get(table) {
                    Some(columns) => columns.clone(),
                    None => driver.list_columns(Some(table)).await?,
                };
                let primary = driver.primary_keys(table).await?;
                let loaded = Loaded {
                    table: table.clone(),
                    columns: own,
                    primary: primary.into_iter().map(|key| key.name).collect(),
                    keys: driver.outgoing_keys(table).await?,
                };
                read.push((index, loaded));
                reading.0.fetch_add(1, Ordering::Relaxed);
            }
        });
    }
    let mut loaded = Vec::new();
    while let Some(read) = readers.join_next().await {
        // Only a panic gives no result.
        loaded.extend(read.expect("readers do not panic")?);
    }
    loaded.sort_by_key(|(index, _)| *index);
    Ok(loaded.into_iter().map(|(_, loaded)| loaded).collect())
}

enum Drag {
    Pan(Point<Pixels>),
    Move {
        last: Point<Pixels>,
        moved: bool,
    },
    /// Selects what is inside. In the units of the diagram.
    Select(Point<f32>, Point<f32>),
}

pub(crate) struct DiagramTab {
    pub graph: Graph,
    scope: Scope,
    loading: Option<Reading>,
    error: Option<String>,
    /// Where the diagram begins in the tab.
    offset: Point<f32>,
    zoom: f32,
    fit: bool,
    drag: Option<Drag>,
    area: Rc<Cell<Bounds<Pixels>>>,
    zoom_input: Entity<InputState>,
    /// The name its state is saved with.
    view: String,
    _events: Subscription,
}

impl DiagramTab {
    /// A place in the window, in the units of the diagram.
    fn place(&self, at: Point<Pixels>) -> Point<f32> {
        let at = at - self.area.get().origin;
        point(
            (f32::from(at.x) - self.offset.x) / self.zoom,
            (f32::from(at.y) - self.offset.y) / self.zoom,
        )
    }

    /// Changes the zoom. What is at `at` in the window stays there.
    fn zoom_to(&mut self, zoom: f32, at: Option<Point<Pixels>>) {
        let area = self.area.get();
        let at = at.unwrap_or(area.center());
        let before = self.place(at);
        self.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let at = at - area.origin;
        self.offset = point(
            f32::from(at.x) - before.x * self.zoom,
            f32::from(at.y) - before.y * self.zoom,
        );
    }

    fn fit_view(&mut self) {
        let area = self.area.get();
        let Some(bounds) = self.graph.bounds().filter(|_| area.size.width > px(0.)) else {
            return;
        };
        let (width, height) = (f32::from(area.size.width), f32::from(area.size.height));
        let zoom = (width / bounds.size.width).min(height / bounds.size.height) * 0.9;
        self.zoom = zoom.clamp(MIN_ZOOM, 1.);
        self.offset = point(
            width / 2. - (bounds.origin.x + bounds.size.width / 2.) * self.zoom,
            height / 2. - (bounds.origin.y + bounds.size.height / 2.) * self.zoom,
        );
        self.fit = false;
    }
}

fn text_width(text: &str, weight: FontWeight, window: &Window) -> f32 {
    let mut run = window.text_style().to_run(text.len());
    run.font.weight = weight;
    // Lines cannot be in it.
    let text = text.replace(['\n', '\r'], " ");
    run.len = text.len();
    let line = window
        .text_system()
        .shape_line(text.into(), px(FONT), &[run], None);
    f32::from(line.width)
}

impl Workspace {
    pub(crate) fn open_diagram(
        &mut self,
        scope: Scope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (name, schema, entity) = match scope {
            Scope::All => {
                let database = self
                    .session
                    .as_ref()
                    .and_then(|session| session.database.clone());
                let database = database.unwrap_or_default();
                let file = std::path::Path::new(&database).file_name();
                let name = file.map(|name| name.to_string_lossy().into_owned());
                (name.unwrap_or(database), None, None)
            }
            Scope::Schema(schema) => (schema.clone(), Some(schema), None),
            Scope::Table(table) => (table.name.clone(), table.schema, Some(table.name)),
        };
        let title = match name.is_empty() {
            true => "ER Diagram".to_string(),
            false => format!("{name} - ERD"),
        };
        let tab = Tab {
            schema,
            entity,
            ..Tab::new(TabKind::ErDiagram, title)
        };
        self.open_tab(tab, window, cx);
    }

    /// The tab that shows a diagram: one of its own, or that of a table.
    fn diagram_tab(&self) -> Option<&Tab> {
        let tab = self.tabs()?.current()?;
        let own = tab.kind == TabKind::ErDiagram;
        let shown = own || self.shown_structure().is_some_and(|s| s.diagram);
        shown.then_some(tab)
    }

    pub(crate) fn active_diagram(&self) -> Option<(i64, &DiagramTab)> {
        let session = self.session.as_ref()?;
        let id = self.diagram_tab()?.id;
        Some((id, session.diagrams.get(&id)?))
    }

    fn diagram_mut(&mut self, id: i64) -> Option<&mut DiagramTab> {
        self.session.as_mut()?.diagrams.get_mut(&id)
    }

    pub(crate) fn prepare_diagram(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        let Some(tab) = self.diagram_tab() else {
            return;
        };
        let id = tab.id;
        if session.connection.kind == ConnectionKind::Redis {
            return;
        }
        if !session.diagrams.contains_key(&id) {
            let scope = Scope::of(tab);
            let view = match &scope {
                Scope::All => "all".into(),
                Scope::Schema(schema) => format!("schema:{schema}"),
                Scope::Table(TableRef { schema, name }) => {
                    format!("table:{}:{name}", schema.as_deref().unwrap_or_default())
                }
            };
            let view = format!("{}:{view}", session.database_key());
            let input = cx.new(|cx| InputState::new(window, cx).default_value("100%"));
            let events = cx.subscribe_in(&input, window, move |this, input, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    let text = input.read(cx).value().replace('%', "");
                    let zoom = text.trim().parse::<f32>().ok().filter(|zoom| *zoom > 0.);
                    if let Some(diagram) = this.diagram_mut(id) {
                        // The text was rounded.
                        let same = (diagram.zoom * 100.).round();
                        if let Some(zoom) = zoom.filter(|zoom| *zoom != same) {
                            diagram.zoom_to(zoom / 100., None);
                        }
                    }
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.focus.focus(window, cx);
                    }
                    cx.notify();
                }
            });
            let tab = DiagramTab {
                graph: Graph::default(),
                scope,
                loading: None,
                error: None,
                offset: point(0., 0.),
                zoom: 1.,
                fit: false,
                drag: None,
                area: Rc::default(),
                zoom_input: input,
                view,
                _events: events,
            };
            if let Some(session) = &mut self.session {
                session.diagrams.insert(id, tab);
            }
            self.load_diagram(id, window, cx);
        }
        let all_columns = State::get(cx).settings().diagram_all_columns;
        if let Some(diagram) = self.diagram_mut(id) {
            diagram.graph.all_columns = all_columns;
            if diagram.fit {
                diagram.fit_view();
            }
            let text = format!("{}%", (diagram.zoom * 100.).round());
            let input = diagram.zoom_input.clone();
            let typing = input.read(cx).focus_handle(cx).is_focused(window);
            if !typing && *input.read(cx).value() != *text {
                input.update(cx, |input, cx| input.set_value(text, window, cx));
            }
        }
    }

    /// Reads the tables, also when they changed.
    pub(crate) fn load_diagram(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        let (driver, connection) = (session.driver.clone(), session.connection.id);
        let Some(diagram) = self
            .diagram_mut(id)
            .filter(|diagram| diagram.loading.is_none())
        else {
            return;
        };
        let reading = Reading::default();
        (diagram.loading, diagram.error) = (Some(reading.clone()), None);
        let work = load(driver, diagram.scope.clone(), reading);
        let done = move |this: &mut Self,
                         result: selisik_db::Result<Vec<Loaded>>,
                         window: &mut Window,
                         cx: &mut Context<Self>| {
            let all_columns = State::get(cx).settings().diagram_all_columns;
            let Some(diagram) = this.diagram_mut(id) else {
                return;
            };
            diagram.loading = None;
            let tables = match result {
                Ok(tables) => tables,
                Err(error) => {
                    diagram.error = Some(error.to_string());
                    return;
                }
            };
            let first = diagram.graph.nodes.is_empty();
            // Places that are not saved, because the connection is not.
            let before = (!first).then(|| diagram.graph.to_json());
            let mut graph = Graph::new(tables);
            graph.all_columns = all_columns;
            for node in &mut graph.nodes {
                let title = text_width(&node.table.name, FontWeight::BOLD, window) + 52.;
                let columns = node.columns.iter().map(|column| {
                    text_width(&column.name, FontWeight::NORMAL, window)
                        + text_width(&column.data_type, FontWeight::NORMAL, window)
                        + 66.
                });
                node.width = columns.fold(title, f32::max).max(120.).ceil();
            }
            let saved = connection.and_then(|connection| {
                let state = State::get(cx).database.diagram(connection, &diagram.view);
                state.unwrap_or_else(|error| {
                    tracing::warn!("The diagram could not be restored: {error}");
                    None
                })
            });
            let known = before.or(saved).map(|state| graph.restore(&state));
            graph.arrange(&known.unwrap_or_default());
            diagram.graph = graph;
            diagram.fit |= first;
        };
        self.run_in_session(work, done, window, cx);
        self.watch(
            move |this| {
                let session = this.session.as_ref();
                let diagram = session.and_then(|session| session.diagrams.get(&id));
                diagram.is_some_and(|diagram| diagram.loading.is_some())
            },
            window,
            cx,
        );
        cx.notify();
    }

    /// Diagrams that were being read when the connection went away.
    pub(crate) fn resume_diagrams(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let diagrams = self
            .session
            .iter_mut()
            .flat_map(|session| &mut session.diagrams);
        let waiting = diagrams.filter_map(|(id, diagram)| diagram.loading.take().map(|_| *id));
        for id in waiting.collect::<Vec<_>>() {
            self.load_diagram(id, window, cx);
        }
    }

    fn save_diagram(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        let connection = session.connection.id;
        if let Some((connection, diagram)) = connection.zip(session.diagrams.get(&id)) {
            let state = diagram.graph.to_json();
            let saved = State::get(cx)
                .database
                .save_diagram(connection, &diagram.view, &state);
            self.check(saved, window, cx);
        }
    }

    fn change_diagram(
        &mut self,
        id: i64,
        change: impl FnOnce(&mut DiagramTab),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(diagram) = self.diagram_mut(id) {
            change(diagram);
        }
        self.save_diagram(id, window, cx);
        cx.notify();
    }

    /// Selects a table that was pressed, and begins to move it.
    fn press_table(
        &mut self,
        id: i64,
        node: usize,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(diagram) = self.diagram_mut(id) else {
            return;
        };
        let selected = &mut diagram.graph.selected;
        let more = event.modifiers.shift || event.modifiers.secondary(cx);
        if more && selected.contains(&node) {
            selected.remove(&node);
        } else {
            if !more && !selected.contains(&node) {
                selected.clear();
            }
            selected.insert(node);
        }
        diagram.graph.link = None;
        if event.button == MouseButton::Left {
            diagram.drag = Some(Drag::Move {
                last: event.position,
                moved: false,
            });
        }
        cx.notify();
    }

    /// Selects a line that was pressed, or begins to select an area.
    fn press_diagram(
        &mut self,
        id: i64,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Leaves the field for the zoom.
        self.focus.focus(window, cx);
        let Some(diagram) = self.diagram_mut(id) else {
            return;
        };
        if event.button == MouseButton::Middle {
            diagram.drag = Some(Drag::Pan(event.position));
            return;
        }
        let at = diagram.place(event.position);
        let near = 8. / diagram.zoom;
        let curves = diagram.graph.curves();
        let hit = curves.iter().rev().find(|(_, curve)| {
            (0..=60).any(|step| {
                let place = curve.at(step as f32 / 60.);
                (place.x - at.x).hypot(place.y - at.y) < near
            })
        });
        diagram.graph.link = hit.map(|(index, _)| *index);
        diagram.graph.selected.clear();
        if hit.is_none() {
            diagram.drag = Some(Drag::Select(at, at));
        }
        cx.notify();
    }

    fn drag_diagram(
        &mut self,
        id: i64,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(diagram) = self
            .diagram_mut(id)
            .filter(|diagram| diagram.drag.is_some())
        else {
            return;
        };
        if event.pressed_button.is_none() {
            // It was let go outside of the window.
            return self.drop_diagram(id, window, cx);
        }
        let at = diagram.place(event.position);
        let (zoom, all) = (diagram.zoom, diagram.graph.all_columns);
        let graph = &mut diagram.graph;
        match &mut diagram.drag {
            Some(Drag::Pan(last)) => {
                let by = event.position - *last;
                *last = event.position;
                diagram.offset.x += f32::from(by.x);
                diagram.offset.y += f32::from(by.y);
            }
            Some(Drag::Move { last, moved }) => {
                let by = event.position - *last;
                (*last, *moved) = (event.position, true);
                for index in &graph.selected {
                    let place = &mut graph.nodes[*index].at;
                    place.x += f32::from(by.x) / zoom;
                    place.y += f32::from(by.y) / zoom;
                }
            }
            Some(Drag::Select(start, end)) => {
                *end = at;
                let area = between(*start, *end);
                let inside = graph.visible().filter(|(_, node)| {
                    let node = node.bounds(all);
                    node.origin.x < area.origin.x + area.size.width
                        && area.origin.x < node.origin.x + node.size.width
                        && node.origin.y < area.origin.y + area.size.height
                        && area.origin.y < node.origin.y + node.size.height
                });
                graph.selected = inside.map(|(index, _)| index).collect();
            }
            None => {}
        }
        cx.notify();
    }

    fn drop_diagram(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let drag = self.diagram_mut(id).and_then(|diagram| diagram.drag.take());
        if let Some(Drag::Move { moved: true, .. }) = drag {
            self.save_diagram(id, window, cx);
        }
        if drag.is_some() {
            cx.notify();
        }
    }

    fn scroll_diagram(&mut self, id: i64, event: &ScrollEvent, cx: &mut Context<Self>) {
        let by = event.delta.pixel_delta(px(40.));
        let Some(diagram) = self.diagram_mut(id) else {
            return;
        };
        if event.modifiers.control || event.modifiers.secondary(cx) {
            let zoom = diagram.zoom * (f32::from(by.y) * 0.005).exp();
            diagram.zoom_to(zoom, Some(event.position));
        } else {
            let (mut x, mut y) = (f32::from(by.x), f32::from(by.y));
            // A wheel has only one direction.
            if event.modifiers.shift && x == 0. {
                (x, y) = (y, 0.);
            }
            diagram.offset.x += x;
            diagram.offset.y += y;
        }
        cx.notify();
    }

    fn hide_tables(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let hide = |diagram: &mut DiagramTab| {
            for index in std::mem::take(&mut diagram.graph.selected) {
                diagram.graph.nodes[index].hidden = true;
            }
            diagram.graph.link = None;
        };
        self.change_diagram(id, hide, window, cx);
    }

    fn diagram_menu(&self, id: i64, cx: &App) -> Vec<Item> {
        let all = State::get(cx).settings().diagram_all_columns;
        vec![
            Item::new("Auto Layout", move |this, window, cx| {
                let arrange = |diagram: &mut DiagramTab| {
                    diagram.graph.arrange(&BTreeSet::new());
                    diagram.fit_view();
                };
                this.change_diagram(id, arrange, window, cx);
            })
            .icon(icons::AUTO_AWESOME_MOSAIC),
            Item::new("Fit to Screen", move |this, _, cx| {
                if let Some(diagram) = this.diagram_mut(id) {
                    diagram.fit_view();
                }
                cx.notify();
            })
            .icon(icons::FIT_SCREEN),
            Item::separator(),
            Item::new("Reload Schema", move |this, window, cx| {
                this.load_diagram(id, window, cx);
            })
            .icon(icons::REFRESH),
            Item::new(
                match all {
                    true => "Show Keys Only",
                    false => "Show All Columns",
                },
                move |_, _, cx| {
                    State::update_settings(cx, |settings| settings.diagram_all_columns = !all);
                    cx.notify();
                },
            )
            .icon(icons::VIEW_COLUMN),
            Item::new("Export as Image", move |this, window, cx| {
                this.export_diagram(id, window, cx);
            })
            .icon(icons::DOWNLOAD),
        ]
    }

    fn export_diagram(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let colors = Colors::of(theme(cx));
        let Some(diagram) = self.diagram_mut(id) else {
            return;
        };
        let mut graph = diagram.graph.clone();
        (graph.selected, graph.link) = (BTreeSet::new(), None);
        let Some(form) = PictureForm::new(&graph, &colors) else {
            return self.toast(Tone::Warning, "The diagram is empty", window, cx);
        };
        self.open_dialog(Dialog::Picture(form), window, cx);
        self.draw_picture(window, cx);
    }

    pub(crate) fn render_diagram_status(&self, diagram: &DiagramTab) -> Vec<AnyElement> {
        let count = diagram.graph.visible().count();
        let text = SharedString::from(plural(count, "table"));
        let item = div()
            .id("diagram-count")
            .aria_label(text.clone())
            .child(text);
        vec![item.seen()]
    }

    pub(crate) fn render_diagram(
        &self,
        id: i64,
        diagram: &DiagramTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = Colors::of(theme(cx));
        let (zoom, offset, graph) = (diagram.zoom, diagram.offset, &diagram.graph);
        let area = diagram.area.get().size;
        // In pixels of the tab.
        let screen =
            move |at: Point<f32>| point(px(at.x * zoom + offset.x), px(at.y * zoom + offset.y));
        let seen = move |bounds: Bounds<f32>| {
            let start = screen(bounds.origin);
            start.x < area.width
                && start.y < area.height
                && start.x + px(bounds.size.width * zoom) > px(0.)
                && start.y + px(bounds.size.height * zoom) > px(0.)
        };
        let nodes = graph
            .visible()
            .filter(|(_, node)| seen(node.bounds(graph.all_columns)));
        let nodes: Vec<_> = nodes
            .map(|(index, node)| self.render_node(id, index, node, diagram, &colors, cx))
            .collect();
        let frames = graph.frames();
        let titles: Vec<_> = frames
            .iter()
            .filter(|(_, bounds)| seen(*bounds))
            .map(|(name, bounds)| self.render_frame_title(id, name, *bounds, diagram, &colors, cx))
            .collect();
        let lines = graph.curves();
        let frames: Vec<_> = frames.into_iter().map(|(_, bounds)| bounds).collect();
        let selection = match &diagram.drag {
            Some(Drag::Select(start, end)) => Some(between(*start, *end)),
            _ => None,
        };
        let cell = diagram.area.clone();
        let paint = move |bounds: Bounds<Pixels>, (): (), window: &mut Window, _: &mut App| {
            let place = |at: Point<f32>| screen(at) + bounds.origin;
            // The dots are never too close.
            let mut gap = 20. * zoom;
            while gap < 14. {
                gap *= 2.;
            }
            let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let mut y = offset.y.rem_euclid(gap);
            while y < height {
                let mut x = offset.x.rem_euclid(gap);
                while x < width {
                    let dot = Bounds {
                        origin: bounds.origin + point(px(x), px(y)),
                        size: size(px(1.), px(1.)),
                    };
                    window.paint_quad(fill(dot, colors.dots));
                    x += gap;
                }
                y += gap;
            }
            let thin = px((2. * zoom).max(1.));
            for frame in &frames {
                let area = Bounds {
                    origin: place(frame.origin),
                    size: size(px(frame.size.width * zoom), px(frame.size.height * zoom)),
                };
                let border = px((2. * zoom).max(1.));
                window.paint_quad(quad(
                    area,
                    px(6. * zoom),
                    transparent_black(),
                    border,
                    colors.frame,
                    BorderStyle::Dashed,
                ));
            }
            for (_, curve) in &lines {
                let color = colors.line(curve.state);
                let mut path = PathBuilder::stroke(thin);
                path.move_to(place(curve.from));
                path.cubic_bezier_to(place(curve.to), place(curve.bend[0]), place(curve.bend[1]));
                for [from, to] in curve.markers() {
                    path.move_to(place(from));
                    path.line_to(place(to));
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
            if let Some(area) = selection {
                let area = Bounds {
                    origin: place(area.origin),
                    size: size(px(area.size.width * zoom), px(area.size.height * zoom)),
                };
                let color = colors.selected;
                let border = color.opacity(0.5);
                let style = BorderStyle::Solid;
                window.paint_quad(quad(
                    area,
                    px(0.),
                    color.opacity(0.1),
                    px(1.),
                    border,
                    style,
                ));
            }
        };
        let picture = canvas(move |bounds, _, _| cell.set(bounds), paint)
            .absolute()
            .size_full();
        let release = cx.listener(move |this, _: &MouseUpEvent, window, cx| {
            this.drop_diagram(id, window, cx);
        });
        let release = Rc::new(release);
        let (up, out, middle) = (release.clone(), release.clone(), release);
        let press = cx.listener(move |this, event: &MouseDownEvent, window, cx| {
            this.press_diagram(id, event, window, cx);
        });
        let press = Rc::new(press);
        let press_middle = press.clone();
        div()
            .id("diagram")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(colors.background)
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                press(event, window, cx)
            })
            .on_mouse_down(MouseButton::Middle, move |event, window, cx| {
                press_middle(event, window, cx)
            })
            .on_mouse_move(cx.listener(move |this, event, window, cx| {
                this.drag_diagram(id, event, window, cx);
            }))
            .on_mouse_up(MouseButton::Left, move |event, window, cx| {
                up(event, window, cx)
            })
            .on_mouse_up_out(MouseButton::Left, move |event, window, cx| {
                out(event, window, cx)
            })
            .on_mouse_up(MouseButton::Middle, move |event, window, cx| {
                middle(event, window, cx)
            })
            .on_scroll(cx.listener(move |this, event, _, cx| {
                this.scroll_diagram(id, event, cx);
            }))
            .on_pinch(cx.listener(move |this, event: &PinchEvent, _, cx| {
                if let Some(diagram) = this.diagram_mut(id) {
                    let zoom = diagram.zoom * (1. + event.delta);
                    diagram.zoom_to(zoom, Some(event.position));
                }
                cx.notify();
            }))
            .child(picture)
            .children(titles)
            .children(nodes)
            .child(self.render_diagram_menu(id, cx))
            .child(self.render_diagram_zoom(id, diagram, window, cx))
            .children(render_diagram_state(diagram, cx))
            .into_any_element()
    }

    /// The name of a schema. Moves all of its tables.
    fn render_frame_title(
        &self,
        id: i64,
        name: &str,
        bounds: Bounds<f32>,
        diagram: &DiagramTab,
        colors: &Colors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Can be read when the tables cannot.
        let scale = diagram.zoom.max(0.7);
        let schema = name.to_string();
        div()
            .id(SharedString::from(format!("diagram-schema-{name}")))
            .aria_label(format!("Schema {name}"))
            .absolute()
            .left(px(bounds.origin.x * diagram.zoom + diagram.offset.x))
            .top(px(
                bounds.origin.y * diagram.zoom + diagram.offset.y - 22. * scale
            ))
            .max_w(px(f32::max(bounds.size.width * diagram.zoom, 60.)))
            .h(px(20. * scale))
            .flex()
            .items_center()
            .gap(px(6. * scale))
            .text_size(px(12. * scale))
            .font_weight(FontWeight::BOLD)
            .text_color(colors.text)
            .cursor_grab()
            .child(
                icon(icons::FOLDER)
                    .text_size(px(15. * scale))
                    .text_color(colors.light),
            )
            .child(div().truncate().child(name.to_string()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if let Some(diagram) = this.diagram_mut(id) {
                        let own = diagram.graph.visible();
                        let own =
                            own.filter(|(_, node)| node.table.schema.as_ref() == Some(&schema));
                        diagram.graph.selected = own.map(|(index, _)| index).collect();
                        diagram.drag = Some(Drag::Move {
                            last: event.position,
                            moved: false,
                        });
                    }
                    cx.notify();
                }),
            )
            .seen()
    }

    fn render_node(
        &self,
        id: i64,
        index: usize,
        node: &Node,
        diagram: &DiagramTab,
        colors: &Colors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (zoom, all) = (diagram.zoom, diagram.graph.all_columns);
        let s = |size: f32| px(size * zoom);
        let title = SharedString::from(node.title());
        // Too small to read, and there may be thousands.
        let readable = zoom > 0.25;
        let rows = node.shown(all).enumerate().map(|(row, column)| {
            let key = if column.foreign {
                colors.foreign
            } else {
                colors.primary
            };
            let has_key = column.primary || column.foreign;
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(s(ROW))
                .pl(s(12.))
                .pr(s(14.))
                .when(row % 2 == 0, |this| this.bg(colors.stripe))
                .when(readable, |this| {
                    this.child(div().flex_none().w(s(24.)).when(has_key, |this| {
                        this.child(icon(icons::VPN_KEY).text_size(s(17.)).text_color(key))
                    }))
                    .child(
                        div()
                            .flex_1()
                            .whitespace_nowrap()
                            .child(column.name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .text_color(colors.light)
                            .child(column.data_type.clone()),
                    )
                })
        });
        let mark = diagram.graph.mark_of(index);
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .h(s(HEADER))
            .px(s(12.))
            .font_weight(FontWeight::BOLD)
            .child(
                div().flex_none().w(s(24.)).child(
                    icon(icons::GRID_ON)
                        .text_size(s(17.))
                        .text_color(colors.selected),
                ),
            )
            .child(div().whitespace_nowrap().child(node.table.name.clone()));
        let press = cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.press_table(id, index, event, cx);
        });
        let name = node.table.name.clone();
        let menu = cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            let selected = this
                .active_diagram()
                .map(|(_, diagram)| &diagram.graph.selected);
            if !selected.is_some_and(|selected| selected.contains(&index)) {
                this.press_table(id, index, event, cx);
            }
            let selected = this
                .active_diagram()
                .map(|(_, diagram)| diagram.graph.selected.len());
            let label = match selected {
                Some(count) if count > 1 => "Hide selected entities".to_string(),
                _ => format!("Hide {name}"),
            };
            let hide = Item::new(label, move |this: &mut Self, window, cx| {
                this.hide_tables(id, window, cx);
            });
            this.open_context_menu(event.position, vec![hide], cx);
        });
        let edge = match mark {
            Mark::None => transparent_black(),
            Mark::Near => colors.near,
            Mark::Selected => colors.selected,
        };
        let line = px((2. * zoom).max(1.));
        div()
            .id(("diagram-table", index))
            .aria_label(title)
            .aria_selected(mark == Mark::Selected)
            .absolute()
            // The border is around the table.
            .left(px(node.at.x * zoom + diagram.offset.x) - line * 2.)
            .top(px(node.at.y * zoom + diagram.offset.y) - line * 2.)
            .p(line)
            .border(line)
            .border_color(edge)
            .when(mark == Mark::Near, |this| this.border_dashed())
            .rounded(s(8.))
            .text_size(s(FONT))
            .line_height(relative(1.3))
            .text_color(colors.text)
            .cursor_grab()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(s(node.width))
                    .h(s(node.height(all)))
                    .rounded(s(6.))
                    .overflow_hidden()
                    .bg(colors.table)
                    .when(zoom > 0.1, |this| this.shadow_md())
                    .child(header)
                    .children(rows),
            )
            .on_mouse_down(MouseButton::Left, press)
            .on_mouse_down(MouseButton::Right, menu)
            .seen()
    }

    fn render_diagram_menu(&self, id: i64, cx: &mut Context<Self>) -> AnyElement {
        let more = icon_button("diagram-menu", icons::MORE_VERT, "Diagram menu", 20., cx)
            .size(z(34.))
            .rounded(z(8.))
            .bg(Hsla::from(theme(cx).btn_flat_bg));
        let items =
            move |this: &Self, _: &mut Window, cx: &mut Context<Self>| this.diagram_menu(id, cx);
        panel()
            .top(z(14.))
            .right(z(14.))
            .child(self.with_menu("diagram-menu", more, items, cx))
            .into_any_element()
    }

    fn render_diagram_zoom(
        &self,
        id: i64,
        diagram: &DiagramTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let flat = Hsla::from(theme(cx).btn_flat_bg);
        let zoom = |name: &'static str,
                    glyph: char,
                    hint: &'static str,
                    by: f32,
                    cx: &mut Context<Self>| {
            icon_button(name, glyph, hint, 20., cx)
                .size(z(34.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(diagram) = this.diagram_mut(id) {
                        diagram.zoom_to(diagram.zoom * by, None);
                    }
                    cx.notify();
                }))
                .seen()
        };
        let hidden = diagram.graph.nodes.iter().any(|node| node.hidden);
        let hidden = hidden.then(|| {
            let button = icon_button(
                "diagram-hidden",
                icons::VISIBILITY_OFF,
                "Hidden entities",
                20.,
                cx,
            )
            .size(z(34.))
            .rounded(z(8.))
            .bg(flat);
            let items =
                move |this: &Self, _: &mut Window, _: &mut Context<Self>| this.hidden_tables(id);
            self.with_menu("diagram-hidden", button, items, cx)
        });
        let zooms = div()
            .flex()
            .items_center()
            .rounded(z(8.))
            .bg(flat)
            .child(zoom("diagram-out", icons::REMOVE, "Zoom out", 1. / 1.2, cx))
            .child(div().w(z(62.)).child(text_field(
                "diagram-zoom",
                &diagram.zoom_input,
                None,
                window,
                cx,
            )))
            .child(zoom("diagram-in", icons::ADD, "Zoom in", 1.2, cx));
        panel()
            .bottom(z(14.))
            .right(z(14.))
            .children(hidden)
            .child(zooms)
            .into_any_element()
    }

    /// The hidden tables, to show them again.
    fn hidden_tables(&self, id: i64) -> Vec<Item> {
        let session = self.session.as_ref();
        let diagram = session.and_then(|session| session.diagrams.get(&id));
        let nodes = diagram
            .iter()
            .flat_map(|diagram| diagram.graph.nodes.iter().enumerate());
        let hidden = nodes.filter(|(_, node)| node.hidden).map(|(index, node)| {
            Item::new(node.title(), move |this: &mut Self, window, cx| {
                let show = |diagram: &mut DiagramTab| {
                    diagram.graph.nodes[index].hidden = false;
                    diagram.graph.selected.insert(index);
                };
                this.change_diagram(id, show, window, cx);
                // To choose the next one.
                let items = this.hidden_tables(id);
                if items.len() > 1
                    && let Some(menu) = &mut this.menu
                    && matches!(&menu.place, MenuPlace::Button(_))
                {
                    menu.items = items;
                }
            })
            .icon(icons::GRID_ON)
        });
        let mut items = vec![Item::heading("Click to unhide entity")];
        items.extend(hidden);
        items
    }
}

/// Buttons above the diagram, which do not move with it.
fn panel() -> Div {
    div()
        .absolute()
        .flex()
        .gap(z(7.))
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// What is in the middle while there is no diagram.
fn render_diagram_state(diagram: &DiagramTab, cx: &App) -> Option<AnyElement> {
    let body = if let Some(reading) = &diagram.loading {
        let (done, all) = (
            reading.0.load(Ordering::Relaxed),
            reading.1.load(Ordering::Relaxed),
        );
        let part = (all > 0).then(|| done as f32 / all as f32);
        card("Loading schema...", cx).child(progress_bar("diagram-progress", part, cx))
    } else if let Some(error) = &diagram.error {
        div().child(error_box("diagram-error", error.clone(), cx))
    } else if diagram.graph.nodes.is_empty() {
        card("No tables", cx)
    } else {
        return None;
    };
    let layer = div()
        .absolute()
        .top_0()
        .left_0()
        .flex()
        .size_full()
        .items_center()
        .justify_center();
    Some(layer.child(body.w(z(360.))).into_any_element())
}

fn between(one: Point<f32>, other: Point<f32>) -> Bounds<f32> {
    Bounds {
        origin: point(one.x.min(other.x), one.y.min(other.y)),
        size: size((one.x - other.x).abs(), (one.y - other.y).abs()),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use core::prelude::v1::test;

    /// Orders refer to customers, and employees to each other.
    pub(crate) fn graph() -> Graph {
        let column = |name: &str| Column {
            name: name.into(),
            data_type: "integer".into(),
            ..Column::default()
        };
        let key = |from: &str, column: &str, to: &str| ForeignKey {
            name: String::new(),
            from: from.into(),
            from_columns: vec![column.into()],
            to: to.into(),
            to_columns: vec!["id".into()],
            on_update: None,
            on_delete: None,
        };
        let table = |name: &str, columns: &[&str], keys: Vec<ForeignKey>| Loaded {
            table: name.into(),
            columns: columns.iter().map(|name| column(name)).collect(),
            primary: vec!["id".into()],
            keys,
        };
        let mut graph = Graph::new(vec![
            table(
                "orders",
                &["note", "id", "customer_id"],
                vec![
                    key("orders", "customer_id", "customers"),
                    key("orders", "note", "gone"),
                ],
            ),
            table("customers", &["id", "name <b>"], vec![]),
            table(
                "profiles",
                &["id"],
                vec![key("profiles", "id", "customers")],
            ),
            table(
                "staff",
                &["id", "boss"],
                vec![key("staff", "boss", "staff")],
            ),
        ]);
        for node in &mut graph.nodes {
            node.width = 200.;
        }
        graph.arrange(&BTreeSet::new());
        graph
    }

    #[test]
    fn links_tables() {
        let mut graph = graph();
        let names = |graph: &Graph, all| -> Vec<String> {
            let shown = graph.nodes[0].shown(all);
            shown.map(|column| column.name.clone()).collect()
        };
        assert_eq!(names(&graph, false), ["note", "id", "customer_id"]);
        graph.nodes[0].columns[0].foreign = false;
        assert_eq!(names(&graph, false), ["id", "customer_id"]);
        assert_eq!(names(&graph, true), ["id", "customer_id", "note"]);
        assert!(graph.nodes[0].at.x < graph.nodes[1].at.x);

        let curves = graph.curves();
        assert_eq!(curves.len(), 3);
        let ends = |index: usize| {
            let (_, curve) = curves.iter().find(|(link, _)| *link == index).unwrap();
            curve.ends.map(|(_, end)| end)
        };
        assert_eq!(ends(0), [End::Many, End::One]);
        assert_eq!(ends(1), [End::One, End::One]);
        assert_eq!(ends(2), [End::Many, End::One]);

        graph.selected.insert(1);
        assert_eq!(graph.mark_of(0), Mark::Near);
        assert_eq!(graph.mark_of(3), Mark::None);
        graph.nodes[1].hidden = true;
        assert_eq!(graph.curves().len(), 1);
    }

    #[test]
    fn remembers_places() {
        let mut before = graph();
        before.nodes[0].at = point(-50., 7.5);
        before.nodes[1].hidden = true;
        let mut after = graph();
        after.nodes[3].table = "new".into();
        let known = after.restore(&before.to_json());
        assert_eq!(known, BTreeSet::from([0, 1, 2]));
        after.arrange(&known);
        assert_eq!(after.nodes[0].at, point(-50., 7.5));
        assert!(after.nodes[1].hidden);
        // Below the others.
        assert!(after.nodes[3].at.y > after.nodes[0].at.y);
        assert!(after.restore("not JSON").is_empty());
    }
}
