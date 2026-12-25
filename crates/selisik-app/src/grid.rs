//! The data grid: cells that can be selected, edited, copied and pasted into.
//!
//! It draws only what is visible, and places the columns itself, because the
//! column with the row numbers stays while the others scroll.

use crate::cell;
use crate::copy::{self, Cells, Format};
use crate::sheet::{Edit, Sheet};
use crate::{
    Cancel, CloneRows, DeleteRows, EditBackspace, EditNext, EditPrevious, SelectDown, SelectUp,
    SetNull,
};
use gpui_kit::component::input::{self, Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarHandle};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_db::{Direction, Value};
use selisik_ui::controls::*;
use selisik_ui::{icons, metrics, theme};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::ops::Range;
use std::rc::Rc;

// In the pixels of the design, which grow with the zoom level.
const ROW: f32 = 30.;
const HEADER: f32 = 34.;
const NUMBERS: f32 = 38.;
const PADDING: f32 = 0.8 * 14.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mark {
    #[default]
    None,
    Primary,
    Foreign,
    Generated,
}

/// How a column of the sheet is shown.
#[derive(Clone, Debug, Default)]
pub(crate) struct GridColumn {
    /// Which column of the sheet it is.
    pub index: usize,
    pub width: f32,
    pub hidden: bool,
    pub right: bool,
    pub mark: Mark,
    pub sortable: bool,
    pub tooltip: String,
    /// The table a foreign key of the column points to.
    pub link: Option<String>,
}

/// The widths a column can have.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Widths {
    pub min: f32,
    pub max: f32,
    pub max_initial: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Target {
    Cell,
    Row,
    Column,
    Corner,
    Empty,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum GridEvent {
    Menu(Target, Point<Pixels>),
    /// Of a column of the sheet.
    Sort(usize),
    /// Another row or cell is selected.
    Selected,
    /// Values, new rows or deleted rows changed.
    Edited,
    /// Columns were moved, resized or hidden.
    Layout,
    /// The foreign key of a row and a column of the sheet was clicked.
    OpenKey(usize, usize),
    Problem(String),
}

/// A row, and a place among the visible columns.
type Place = (usize, usize);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Area {
    anchor: Place,
    head: Place,
}

impl Area {
    fn rows(&self) -> std::ops::RangeInclusive<usize> {
        self.anchor.0.min(self.head.0)..=self.anchor.0.max(self.head.0)
    }

    fn columns(&self) -> std::ops::RangeInclusive<usize> {
        self.anchor.1.min(self.head.1)..=self.anchor.1.max(self.head.1)
    }

    /// Grown to a place, along the direction it is farther away in.
    fn grown(&self, (row, column): Place) -> Self {
        let (rows, columns) = (self.rows(), self.columns());
        let (mut top, mut bottom) = rows.into_inner();
        let (mut left, mut right) = columns.into_inner();
        let down = top.saturating_sub(row).max(row.saturating_sub(bottom));
        let across = left
            .saturating_sub(column)
            .max(column.saturating_sub(right));
        if down > 0 && down >= across {
            (top, bottom) = (top.min(row), bottom.max(row));
        } else {
            (left, right) = (left.min(column), right.max(column));
        }
        Self {
            anchor: (top, left),
            head: (bottom, right),
        }
    }

    fn has(&self, (row, column): Place) -> bool {
        self.rows().contains(&row) && self.columns().contains(&column)
    }
}

#[derive(Clone, Copy, Debug)]
enum Drag {
    Cells,
    Rows,
    /// A visible column, where the mouse was, and how wide the column was.
    Resize(usize, Pixels, f32),
    /// Repeats what was selected in more cells.
    Fill(Area),
}

enum Editor {
    /// One line, which can be NULL.
    Line(Entity<InputState>, bool),
    Lines(Entity<TextareaState>),
    List(Vec<Value>, usize),
}

struct Editing {
    /// The id of the row.
    row: u64,
    /// A column of the sheet.
    column: usize,
    editor: Editor,
    _events: Option<Subscription>,
}

/// How far the columns are scrolled. The list of rows only scrolls down.
#[derive(Clone, Default)]
struct Sideways(Rc<SidewaysState>);

#[derive(Default)]
struct SidewaysState {
    offset: Cell<Pixels>,
    content: Cell<Pixels>,
    view: Cell<Bounds<Pixels>>,
}

impl Sideways {
    fn set(&self, offset: Pixels) {
        let end = (self.0.content.get() - self.0.view.get().size.width).max(px(0.));
        self.0.offset.set(offset.clamp(px(0.), end));
    }
}

impl ScrollbarHandle for Sideways {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.0.view.get()
    }

    fn offset(&self) -> Point<Pixels> {
        point(-self.0.offset.get(), px(0.))
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.set(-offset.x);
    }

    fn content_size(&self) -> Size<Pixels> {
        size(self.0.content.get(), self.0.view.get().size.height)
    }
}

/// A column that is being moved.
#[derive(Clone)]
struct DraggedColumn {
    grid: EntityId,
    place: usize,
    name: SharedString,
}

impl Render for DraggedColumn {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        div()
            .px(r(0.8))
            .py(r(0.4))
            .rounded(z(4.))
            .text_size(z(11.))
            .bg(Hsla::from(theme.panel_bg))
            .text_color(Hsla::from(theme.panel_fg))
            .shadow_md()
            .child(self.name.clone())
    }
}

pub(crate) struct Grid {
    pub focus: FocusHandle,
    pub sheet: Sheet,
    /// All columns, in the order they are shown.
    pub columns: Vec<GridColumn>,
    pub widths: Widths,
    /// Whether rows of the database can be changed.
    pub editable: bool,
    /// Whether rows can be added.
    pub insertable: bool,
    /// Whether the key of an existing row can be changed.
    pub editable_keys: bool,
    pub sort: Option<(usize, Direction)>,
    /// The number of the first row, counted from 0.
    pub first_row: usize,
    pub loading: bool,
    /// Whether the header shows the types of the columns.
    pub types: bool,
    areas: Vec<Area>,
    drag: Option<Drag>,
    editing: Option<Editing>,
    /// Cells that were just saved.
    saved: Vec<(u64, usize)>,
    scroll: UniformListScrollHandle,
    sideways: Sideways,
}

impl EventEmitter<GridEvent> for Grid {}

impl Focusable for Grid {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn zoom(window: &Window) -> f32 {
    f32::from(window.rem_size()) / 14.
}

impl Grid {
    pub fn new(widths: Widths, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            sheet: Sheet::default(),
            columns: vec![],
            widths,
            editable: false,
            insertable: false,
            editable_keys: false,
            sort: None,
            first_row: 0,
            loading: false,
            types: true,
            areas: vec![],
            drag: None,
            editing: None,
            saved: vec![],
            scroll: UniformListScrollHandle::new(),
            sideways: Sideways::default(),
        }
    }

    /// Shows other rows, at the top. The columns stay where they are.
    pub fn set_sheet(&mut self, sheet: Sheet, cx: &mut Context<Self>) {
        self.sheet = sheet;
        self.editing = None;
        self.saved.clear();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.select_first(cx);
        cx.notify();
    }

    fn select_first(&mut self, cx: &mut Context<Self>) {
        let some = !self.sheet.rows.is_empty() && self.visible().next().is_some();
        self.areas = if some { vec![Area::default()] } else { vec![] };
        cx.emit(GridEvent::Selected);
    }

    fn visible(&self) -> impl Iterator<Item = &GridColumn> {
        self.columns.iter().filter(|column| !column.hidden)
    }

    /// The column of the sheet at a visible place.
    fn index(&self, place: usize) -> Option<usize> {
        self.visible().nth(place).map(|column| column.index)
    }

    fn last(&self) -> Option<Place> {
        let columns = self.visible().count();
        Some((
            self.sheet.rows.len().checked_sub(1)?,
            columns.checked_sub(1)?,
        ))
    }

    /// The selected rows and columns of the sheet.
    pub fn selection(&self) -> (Vec<usize>, Vec<usize>) {
        let rows: BTreeSet<_> = self.areas.iter().flat_map(Area::rows).collect();
        let places: BTreeSet<_> = self.areas.iter().flat_map(Area::columns).collect();
        let visible: Vec<_> = self.visible().map(|column| column.index).collect();
        let columns = places
            .into_iter()
            .filter_map(|place| visible.get(place).copied());
        (rows.into_iter().collect(), columns.collect())
    }

    /// The row and the column of the sheet that the last selection starts with.
    pub fn active(&self) -> Option<(usize, usize)> {
        let area = self.areas.last()?;
        Some((*area.rows().start(), self.index(*area.columns().start())?))
    }

    pub fn cells(&self) -> Cells {
        let (rows, columns) = self.selection();
        let first = columns.first();
        let values = |row: &usize| {
            let values = &self.sheet.rows[*row].values;
            columns
                .iter()
                .map(|column| values[*column].clone())
                .collect()
        };
        Cells {
            names: columns
                .iter()
                .map(|column| self.sheet.columns[*column].name.clone())
                .collect(),
            numeric: first
                .is_some_and(|column| cell::is_numeric(&self.sheet.columns[*column].data_type)),
            rows: rows.iter().map(values).collect(),
        }
    }

    pub fn copy(&self, format: Format, cx: &mut Context<Self>) {
        if !self.areas.is_empty() {
            let text = copy::copy(&self.cells(), format);
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub fn can_edit(&self, row: usize, column: usize) -> bool {
        let row = &self.sheet.rows[row];
        let key = self.sheet.keys.contains(&column);
        let allowed = match row.saved {
            Some(_) => self.editable && (!key || self.editable_keys),
            None => self.insertable,
        };
        allowed && !row.deleted && !self.sheet.columns[column].generated
    }

    /// Changes the cells that can be edited.
    pub fn set(&mut self, edits: Vec<Edit>, cx: &mut Context<Self>) {
        let edits = edits
            .into_iter()
            .filter(|(row, column, _)| self.can_edit(*row, *column));
        let edits = edits.collect();
        self.sheet.set(edits);
        self.edited(cx);
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        self.saved.clear();
        // Rows may be gone.
        let last = self.last();
        self.areas.retain_mut(|area| {
            let Some((row, _)) = last else {
                return false;
            };
            area.anchor.0 = area.anchor.0.min(row);
            area.head.0 = area.head.0.min(row);
            true
        });
        cx.emit(GridEvent::Edited);
        cx.notify();
    }

    pub fn set_null(&mut self, cx: &mut Context<Self>) {
        let mut edits = Vec::new();
        for area in &self.areas {
            for row in area.rows() {
                let columns = area.columns().filter_map(|place| self.index(place));
                edits.extend(columns.map(|column| (row, column, Value::Null)));
            }
        }
        self.set(edits, cx);
    }

    /// Adds rows at the top and goes to the first.
    pub fn add_rows(&mut self, rows: Vec<Vec<Option<Value>>>, cx: &mut Context<Self>) {
        if !self.insertable || self.sheet.columns.is_empty() || rows.is_empty() {
            return;
        }
        self.editing = None;
        let count = rows.len();
        self.sheet.add(rows);
        self.areas = vec![Area {
            anchor: (0, 0),
            head: (count - 1, 0),
        }];
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.emit(GridEvent::Selected);
        self.edited(cx);
    }

    pub fn clone_rows(&mut self, cx: &mut Context<Self>) {
        let (rows, _) = self.selection();
        self.add_rows(self.sheet.copies(&rows), cx);
    }

    /// Whether a cell or a row is selected.
    pub fn has_selection(&self) -> bool {
        !self.areas.is_empty()
    }

    pub fn delete_rows(&mut self, cx: &mut Context<Self>) {
        let (rows, _) = self.selection();
        if !self.insertable {
            return;
        }
        // Without a key, a saved row cannot be found again.
        let known = |row: &usize| !self.sheet.keys.is_empty() || self.is_new(*row);
        if !rows.iter().all(known) {
            let text = "Can't delete row -- couldn't figure out primary key";
            cx.emit(GridEvent::Problem(text.into()));
            return;
        }
        self.sheet.delete(&rows);
        self.edited(cx);
    }

    pub fn is_new(&self, row: usize) -> bool {
        self.sheet.rows[row].saved.is_none()
    }

    pub fn undo(&mut self, back: bool, cx: &mut Context<Self>) {
        let done = match back {
            true => self.sheet.undo(),
            false => self.sheet.redo(),
        };
        if done {
            self.edited(cx);
        }
    }

    /// Fills cells from the clipboard. One value fills the whole selection, and
    /// a smaller table is repeated.
    pub fn paste(&mut self, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        let (Some(text), Some(area)) = (text, self.areas.last().copied()) else {
            return;
        };
        if !self.insertable {
            return;
        }
        let table = copy::read(&text);
        let width = table.iter().map(Vec::len).max().unwrap_or(0);
        let (top, left) = (*area.rows().start(), *area.columns().start());
        let rows = area.rows().count().max(table.len());
        let columns = area.columns().count().max(width);
        let mut edits = Vec::new();
        let mut problem = None;
        for row in (0..rows).take(self.sheet.rows.len() - top) {
            let line = &table[row % table.len()];
            for place in 0..columns {
                let (Some(text), Some(column)) =
                    (line.get(place % width), self.index(left + place))
                else {
                    continue;
                };
                let row = top + row;
                if !self.can_edit(row, column) {
                    continue;
                }
                let before = &self.sheet.rows[row].values[column];
                match cell::parse(text, &self.sheet.columns[column], before) {
                    Ok(value) => edits.push((row, column, value)),
                    Err(error) => problem = Some(error),
                }
            }
        }
        if let Some(problem) = problem {
            cx.emit(GridEvent::Problem(problem));
        }
        self.set(edits, cx);
    }

    /// Repeats the values of one area in a larger one.
    fn fill(&mut self, from: Area, to: Area, cx: &mut Context<Self>) {
        let (top, left) = (*from.rows().start(), *from.columns().start());
        let (height, width) = (from.rows().count(), from.columns().count());
        let source = |at: usize, start: usize, count: usize| {
            start + (at as isize - start as isize).rem_euclid(count as isize) as usize
        };
        let mut edits = Vec::new();
        let mut problem = None;
        for row in to.rows() {
            for place in to.columns().filter(|place| !from.has((row, *place))) {
                let (Some(column), Some(from)) =
                    (self.index(place), self.index(source(place, left, width)))
                else {
                    continue;
                };
                if !self.can_edit(row, column) {
                    continue;
                }
                let value = &self.sheet.rows[source(row, top, height)].values[from];
                if from == column || value.is_null() {
                    edits.push((row, column, value.clone()));
                    continue;
                }
                let before = &self.sheet.rows[row].values[column];
                match cell::parse(&cell::text(value), &self.sheet.columns[column], before) {
                    Ok(value) => edits.push((row, column, value)),
                    Err(error) => problem = Some(error),
                }
            }
        }
        if let Some(problem) = problem {
            cx.emit(GridEvent::Problem(problem));
        }
        self.set(edits, cx);
    }

    /// Adds a row for each line of the clipboard, from the first visible column.
    pub fn paste_rows(&mut self, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        let Some(text) = text else {
            return;
        };
        let visible: Vec<_> = self.visible().map(|column| column.index).collect();
        let mut rows = Vec::new();
        for line in copy::read(&text) {
            if line.iter().all(String::is_empty) {
                continue;
            }
            let mut row = vec![None; self.sheet.columns.len()];
            for (text, index) in line.iter().zip(&visible) {
                let column = &self.sheet.columns[*index];
                if column.generated {
                    continue;
                }
                match cell::parse(text, column, &Value::Null) {
                    Ok(value) => row[*index] = Some(value),
                    Err(error) => {
                        cx.emit(GridEvent::Problem(error));
                        return;
                    }
                }
            }
            rows.push(row);
        }
        self.add_rows(rows, cx);
    }

    pub fn discard(&mut self, cx: &mut Context<Self>) {
        self.editing = None;
        self.sheet.discard();
        self.edited(cx);
    }

    /// Shows the cells as saved for a second.
    pub fn show_saved(&mut self, cells: Vec<(u64, usize)>, cx: &mut Context<Self>) {
        self.edited(cx);
        self.saved = cells;
        cx.spawn(async move |this, cx| {
            let second = std::time::Duration::from_secs(1);
            cx.background_executor().timer(second).await;
            this.update(cx, |this, cx| {
                this.saved.clear();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn hide(&mut self, index: usize, hidden: bool, cx: &mut Context<Self>) {
        for column in &mut self.columns {
            if column.index == index {
                column.hidden = hidden;
            }
        }
        self.editing = None;
        self.select_first(cx);
        cx.emit(GridEvent::Layout);
        cx.notify();
    }

    /// Hides these columns of the sheet, and shows all others.
    pub fn set_hidden(&mut self, hidden: &[usize], cx: &mut Context<Self>) {
        for column in &mut self.columns {
            column.hidden = hidden.contains(&column.index);
        }
        self.editing = None;
        self.select_first(cx);
        cx.emit(GridEvent::Layout);
        cx.notify();
    }

    /// The width that shows the name and the loaded values of a column.
    fn fitting(&self, column: usize, max: f32, window: &Window) -> f32 {
        let font = window.text_style().font();
        let bold = Font {
            weight: FontWeight::BOLD,
            ..font.clone()
        };
        let measure = |text: String, font: &Font, size: f32| {
            let run = TextRun {
                len: text.len(),
                font: font.clone(),
                color: Hsla::default(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let text = text.replace(['\n', '\r'], " ");
            let line = window
                .text_system()
                .shape_line(text.into(), px(size), &[run], None);
            f32::from(line.width)
        };
        let info = &self.sheet.columns[column];
        let shown = self.columns.iter().find(|shown| shown.index == column);
        let marked = shown.is_some_and(|shown| shown.mark != Mark::None);
        // Next to the name: the sort button, the type and the key icon.
        let mut header = measure(info.name.clone(), &bold, 12.) + 43.;
        if self.types && !info.data_type.is_empty() {
            header += measure(info.data_type.clone(), &font, 11.) + 6.;
        }
        if marked {
            header += 20.;
        }
        let values = self.sheet.rows.iter().map(|row| {
            let text = cell::preview(&row.values[column]);
            // No need to measure what is too wide anyway.
            let text: String = text.chars().take(200).collect();
            measure(text, &font, 12.) + 2. * PADDING + 3.
        });
        let width = values.fold(header, f32::max);
        width.ceil().clamp(self.widths.min, max)
    }

    /// Makes columns as wide as their content, or all if none is given.
    pub fn fit(&mut self, only: Option<usize>, max: f32, window: &Window, cx: &mut Context<Self>) {
        for place in 0..self.columns.len() {
            let index = self.columns[place].index;
            if only.is_none_or(|only| only == index) {
                self.columns[place].width = self.fitting(index, max, window);
            }
        }
        cx.notify();
    }

    /// The same for columns that have no width yet.
    pub fn fit_new(&mut self, window: &Window) {
        for place in 0..self.columns.len() {
            if self.columns[place].width <= 0. {
                let max = self.widths.max_initial;
                self.columns[place].width = self.fitting(self.columns[place].index, max, window);
            }
        }
    }

    /// Ends editing a cell and keeps its value.
    pub fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_editor(true, window, cx);
    }

    pub fn resize_all(&mut self, width: f32, cx: &mut Context<Self>) {
        for column in &mut self.columns {
            column.width = width;
        }
        cx.emit(GridEvent::Layout);
        cx.notify();
    }

    pub fn width_of(&self, index: usize) -> f32 {
        let column = self.columns.iter().find(|column| column.index == index);
        column.map_or(self.widths.min, |column| column.width)
    }

    fn move_column(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let all: Vec<_> = (0..self.columns.len())
            .filter(|at| !self.columns[*at].hidden)
            .collect();
        let (Some(from), Some(to)) = (all.get(from).copied(), all.get(to).copied()) else {
            return;
        };
        let column = self.columns.remove(from);
        self.columns.insert(to, column);
        self.editing = None;
        self.select_first(cx);
        cx.emit(GridEvent::Layout);
        cx.notify();
    }

    /// Where each visible column starts, and where the last one ends.
    fn edges(&self) -> Vec<f32> {
        let mut edges = vec![NUMBERS];
        for column in self.visible() {
            edges.push(edges[edges.len() - 1] + column.width);
        }
        edges
    }

    fn reveal(&mut self, (row, place): Place, window: &Window) {
        self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        let edges = self.edges();
        let zoom = zoom(window);
        if let (Some(start), Some(end)) = (edges.get(place), edges.get(place + 1)) {
            let view = self.sideways.0.view.get().size.width;
            let offset = self.sideways.0.offset.get();
            let (start, end) = (px((start - NUMBERS) * zoom), px(end * zoom));
            if end - offset > view {
                self.sideways.set(end - view);
            }
            // The start matters more if not all of it fits.
            if start < self.sideways.0.offset.get() {
                self.sideways.set(start);
            }
        }
    }

    /// Selects nothing.
    pub fn deselect(&mut self, cx: &mut Context<Self>) {
        if !self.areas.is_empty() {
            self.drag = None;
            self.areas.clear();
            cx.emit(GridEvent::Selected);
            cx.notify();
        }
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    fn select(&mut self, to: Place, extend: bool, add: bool, cx: &mut Context<Self>) {
        let Some((row, column)) = self.last() else {
            return;
        };
        let head = (to.0.min(row), to.1.min(column));
        let area = match (extend, self.areas.last()) {
            (true, Some(area)) => Area { head, ..*area },
            _ => Area { anchor: head, head },
        };
        self.put_area(area, extend, add, cx);
    }

    fn put_area(&mut self, area: Area, extend: bool, add: bool, cx: &mut Context<Self>) {
        // What is added a second time goes away.
        let old = self.areas.iter().position(|old| *old == area);
        if let Some(old) = old.filter(|_| add && !extend) {
            self.drag = None;
            self.areas.remove(old);
            cx.emit(GridEvent::Selected);
            cx.notify();
            return;
        }
        if self.areas.last() == Some(&area) && !add {
            self.areas = vec![area];
            cx.notify();
            return;
        }
        if extend {
            self.areas.pop();
        } else if !add {
            self.areas.clear();
        }
        self.areas.push(area);
        cx.emit(GridEvent::Selected);
        cx.notify();
    }

    fn select_rows(&mut self, row: usize, extend: bool, add: bool, cx: &mut Context<Self>) {
        let Some((_, last)) = self.last() else {
            return;
        };
        let from = match (extend, self.areas.last()) {
            (true, Some(area)) => area.anchor.0,
            _ => row,
        };
        let area = Area {
            anchor: (from, 0),
            head: (row, last),
        };
        self.put_area(area, extend, add, cx);
    }

    /// Clicking the only selected row or column again deselects it.
    fn is_only(&self, anchor: Place, head: Place) -> bool {
        self.areas == [Area { anchor, head }]
    }

    fn select_columns(&mut self, place: usize, extend: bool, add: bool, cx: &mut Context<Self>) {
        let Some((last, _)) = self.last() else {
            return;
        };
        let from = match (extend, self.areas.last()) {
            (true, Some(area)) => area.anchor.1,
            _ => place,
        };
        let area = Area {
            anchor: (0, from),
            head: (last, place),
        };
        self.put_area(area, extend, add, cx);
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        if let Some(head) = self.last() {
            let area = Area {
                anchor: (0, 0),
                head,
            };
            self.put_area(area, false, false, cx);
        }
    }

    /// The row and the visible column at a point. The column is `None` over the
    /// row numbers. Outside, it is the closest one.
    fn hit(&self, at: Point<Pixels>, window: &Window) -> Option<(usize, Option<usize>)> {
        let view = self.sideways.0.view.get();
        let zoom = zoom(window);
        let last = self.last()?;
        let y = f32::from(at.y - view.top() - self.scroll.offset().y) / zoom;
        let row = ((y / ROW).max(0.) as usize).min(last.0);
        let x = f32::from(at.x - view.left()) / zoom;
        if x < NUMBERS {
            return Some((row, None));
        }
        let x = x + f32::from(self.sideways.0.offset.get()) / zoom;
        let edges = self.edges();
        let place = edges[1..].iter().position(|end| x < *end);
        Some((row, Some(place.unwrap_or(last.1))))
    }

    /// Whether a point is on a row and not in the empty space around them.
    fn on_rows(&self, at: Point<Pixels>, window: &Window) -> bool {
        let view = self.sideways.0.view.get();
        let zoom = zoom(window);
        let end = self.edges().last().copied().unwrap_or(0.) * zoom;
        let bottom = self.sheet.rows.len() as f32 * ROW * zoom;
        at.y - view.top() - self.scroll.offset().y < px(bottom)
            && at.x - view.left() + self.sideways.0.offset.get() < px(end)
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_editor(window, cx);
        self.focus.focus(window, cx);
        window.prevent_default();
        let hit = self.hit(event.position, window);
        let Some((row, place)) = hit.filter(|_| self.on_rows(event.position, window)) else {
            if event.button == MouseButton::Right {
                cx.emit(GridEvent::Menu(Target::Empty, event.position));
            } else {
                self.deselect(cx);
            }
            return;
        };
        let extend = event.modifiers.shift;
        let add = event.modifiers.secondary(cx);
        if event.button == MouseButton::Right {
            let at = (row, place.unwrap_or(0));
            let last = self.last().map_or(0, |last| last.1);
            let inside = |area: &Area| match place {
                Some(_) => area.has(at),
                None => area.has((row, 0)) && area.has((row, last)),
            };
            // Keeps a selection that is clicked.
            if !self.areas.iter().any(inside) {
                match place {
                    Some(_) => self.select(at, false, false, cx),
                    None => self.select_rows(row, false, false, cx),
                }
            }
            let target = if place.is_some() {
                Target::Cell
            } else {
                Target::Row
            };
            cx.emit(GridEvent::Menu(target, event.position));
            return;
        }
        match place {
            Some(place) => {
                self.drag = Some(Drag::Cells);
                self.select((row, place), extend, add, cx);
                if event.click_count == 2 && !extend {
                    self.drag = None;
                    self.edit(None, window, cx);
                }
            }
            None if !extend
                && !add
                && self
                    .last()
                    .is_some_and(|last| self.is_only((row, 0), (row, last.1))) =>
            {
                self.deselect(cx);
            }
            None => {
                self.drag = Some(Drag::Rows);
                self.select_rows(row, extend, add, cx);
            }
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.end_drag(cx);
            return;
        }
        match drag {
            Drag::Resize(place, from, width) => {
                let moved = f32::from(event.position.x - from) / zoom(window);
                let Widths { min, max, .. } = self.widths;
                let mut visible = self.columns.iter_mut().filter(|column| !column.hidden);
                if let Some(column) = visible.nth(place) {
                    column.width = (width + moved).clamp(min, max);
                }
                cx.notify();
            }
            Drag::Fill(from) => {
                if let Some((row, Some(place))) = self.hit(event.position, window) {
                    let area = from.grown((row, place));
                    if self.areas.last() != Some(&area) {
                        self.areas = vec![area];
                        self.reveal((row, place), window);
                        cx.notify();
                    }
                }
            }
            Drag::Cells | Drag::Rows => {
                let Some((row, place)) = self.hit(event.position, window) else {
                    return;
                };
                if self.areas.last().is_some_and(|area| {
                    area.head.0 == row && (matches!(drag, Drag::Rows) || place == Some(area.head.1))
                }) {
                    return;
                }
                match drag {
                    Drag::Rows => self.select_rows(row, true, false, cx),
                    _ => self.select((row, place.unwrap_or(0)), true, false, cx),
                }
                let head = self.areas.last().map(|area| area.head);
                if let Some(head) = head {
                    self.reveal(head, window);
                }
            }
        }
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Resize(..)) => cx.emit(GridEvent::Layout),
            Some(Drag::Fill(from)) => {
                if let Some(to) = self.areas.last().copied() {
                    self.fill(from, to, cx);
                    cx.emit(GridEvent::Selected);
                }
            }
            _ => {}
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let modifiers = key.modifiers;
        if let Some(editing) = &mut self.editing {
            // The inputs handle their keys themselves.
            if let Editor::List(values, at) = &mut editing.editor {
                let count = values.len();
                match key.key.as_str() {
                    "up" => *at = (*at + count - 1) % count,
                    "down" => *at = (*at + 1) % count,
                    "enter" => {
                        self.end_editor(true, window, cx);
                    }
                    "tab" => {
                        self.end_editor(true, window, cx);
                        self.step(0, if modifiers.shift { -1 } else { 1 }, window, cx);
                    }
                    _ => return,
                }
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }
        let Some(last) = self.last() else {
            return;
        };
        let Some(area) = self.areas.last().copied() else {
            // The arrow keys start again at the first cell.
            if matches!(key.key.as_str(), "up" | "down" | "left" | "right") {
                self.select((0, 0), false, false, cx);
                self.reveal((0, 0), window);
                cx.stop_propagation();
            }
            return;
        };
        let (row, column) = area.head;
        let far = modifiers.secondary(cx);
        let page = {
            let height = f32::from(self.sideways.0.view.get().size.height);
            ((height / zoom(window) / ROW) as usize)
                .saturating_sub(1)
                .max(1)
        };
        let to = match key.key.as_str() {
            "up" => (if far { 0 } else { row.saturating_sub(1) }, column),
            "down" => (if far { last.0 } else { row + 1 }, column),
            "left" => (row, if far { 0 } else { column.saturating_sub(1) }),
            "right" => (row, if far { last.1 } else { column + 1 }),
            "home" => (if far { 0 } else { row }, 0),
            "end" => (if far { last.0 } else { row }, last.1),
            "pageup" if !far => (row.saturating_sub(page), column),
            "pagedown" if !far => (row + page, column),
            "tab" => {
                self.step(0, if modifiers.shift { -1 } else { 1 }, window, cx);
                cx.stop_propagation();
                return;
            }
            "enter" | "f2" if !modifiers.modified() => {
                self.edit(None, window, cx);
                cx.stop_propagation();
                return;
            }
            _ => {
                // Typing replaces the value.
                let typed = key.key_char.as_ref().filter(|text| {
                    let plain = !modifiers.control && !modifiers.platform;
                    plain && !text.chars().any(char::is_control)
                });
                if let Some(text) = typed {
                    self.edit(Some(text.clone()), window, cx);
                    cx.stop_propagation();
                }
                return;
            }
        };
        self.select(to, modifiers.shift, false, cx);
        if let Some(area) = self.areas.last() {
            self.reveal(area.head, window);
        }
        cx.stop_propagation();
    }

    /// Goes to another cell from where the selection starts.
    fn step(&mut self, rows: isize, columns: isize, window: &Window, cx: &mut Context<Self>) {
        if let Some(area) = self.areas.last() {
            let (row, column) = area.anchor;
            let to = (
                row.saturating_add_signed(rows),
                column.saturating_add_signed(columns),
            );
            self.select(to, false, false, cx);
            if let Some(area) = self.areas.last() {
                self.reveal(area.head, window);
            }
        }
    }

    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// Opens the editor of the selected cell, with its value or with new text.
    fn edit(&mut self, typed: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.areas.last().map(|area| area.anchor);
        let Some((row, place)) = place else {
            return;
        };
        let Some(column) = self.index(place) else {
            return;
        };
        if !self.can_edit(row, column) {
            return;
        }
        self.select((row, place), false, false, cx);
        self.reveal((row, place), window);
        let info = &self.sheet.columns[column];
        let id = self.sheet.rows[row].id;
        let value = &self.sheet.rows[row].values[column];
        let choices = match &info.enum_values {
            Some(values) if !values.is_empty() => {
                Some(values.iter().map(|value| value.as_str().into()).collect())
            }
            _ if cell::is_bool(&info.data_type) => {
                // Databases without a type for it store a number.
                let number = matches!(value, Value::Int(_) | Value::UInt(_));
                Some(match number {
                    true => vec![0.into(), 1.into()],
                    false => vec![Value::Bool(false), Value::Bool(true)],
                })
            }
            _ => None,
        };
        let text = typed.clone().unwrap_or_else(|| cell::text(value));
        let null = value.is_null() && typed.is_none();
        let (editor, events) = if let Some(mut values) = choices {
            if info.nullable {
                values.push(Value::Null);
            }
            let at = values.iter().position(|choice| choice == value);
            (Editor::List(values, at.unwrap_or(0)), None)
        } else if cell::is_long_text(&info.data_type) || text.contains('\n') {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(1, 8)
                    .submit_on_enter(true)
                    .default_value(text)
            });
            let events = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
                match event {
                    // Alone, Enter ends the editor. With another key, it adds a line.
                    InputEvent::PressEnter {
                        secondary: true, ..
                    } => {
                        input.update(cx, |input, cx| input.insert("\n", window, cx));
                    }
                    InputEvent::PressEnter { .. } => this.end_editor(true, window, cx),
                    _ => {}
                }
            });
            input.update(cx, |input, cx| {
                input.focus(window, cx);
                match typed.is_none() {
                    true => input.select_all(window, cx),
                    false => {
                        let end = input.value().len();
                        input.set_selected_range(end..end, cx);
                    }
                }
            });
            (Editor::Lines(input), Some(events))
        } else {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(if null { "(NULL)" } else { "(EMPTY)" })
                    .default_value(text)
            });
            let events =
                cx.subscribe_in(
                    &input,
                    window,
                    |this, input, event, window, cx| match event {
                        InputEvent::PressEnter { .. } => this.end_editor(true, window, cx),
                        InputEvent::Change if !input.read(cx).value().is_empty() => {
                            this.set_input_null(false, window, cx);
                        }
                        _ => {}
                    },
                );
            input.update(cx, |input, cx| {
                input.focus(window, cx);
                match typed.is_none() {
                    true => input.select_all(window, cx),
                    false => {
                        let end = input.value().len();
                        input.set_selected_range(end..end, cx);
                    }
                }
            });
            (Editor::Line(input, null), Some(events))
        };
        self.editing = Some(Editing {
            row: id,
            column,
            editor,
            _events: events,
        });
        cx.notify();
    }

    fn set_input_null(&mut self, null: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Editing {
            editor: Editor::Line(input, was),
            ..
        }) = &mut self.editing
            && *was != null
        {
            *was = null;
            let text = if null { "(NULL)" } else { "(EMPTY)" };
            input.update(cx, |input, cx| input.set_placeholder(text, window, cx));
            cx.notify();
        }
    }

    /// Closes the editor after a click somewhere else. One line is only kept
    /// with Enter, Tab or an arrow key.
    fn leave_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editing) = &self.editing {
            let keep = matches!(editing.editor, Editor::Lines(_));
            self.end_editor(keep, window, cx);
        }
    }

    fn end_editor(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else {
            return;
        };
        self.focus.focus(window, cx);
        cx.notify();
        let row = self.sheet.rows.iter().position(|row| row.id == editing.row);
        let Some(row) = row.filter(|_| keep) else {
            return;
        };
        let column = editing.column;
        let before = &self.sheet.rows[row].values[column];
        let info = &self.sheet.columns[column];
        let value = match editing.editor {
            Editor::List(values, at) => Ok(values[at].clone()),
            Editor::Line(_, true) => Ok(Value::Null),
            Editor::Line(input, false) => cell::parse(&input.read(cx).value(), info, before),
            Editor::Lines(input) => {
                let text = input.read(cx).value();
                match text.is_empty() && before.is_null() {
                    true => Ok(Value::Null),
                    false => cell::parse(&text, info, before),
                }
            }
        };
        match value {
            Ok(value) if value != *before => self.set(vec![(row, column, value)], cx),
            Ok(_) => {}
            Err(problem) => cx.emit(GridEvent::Problem(problem)),
        }
    }

    fn end_and_step(
        &mut self,
        rows: isize,
        columns: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_editor(true, window, cx);
        self.step(rows, columns, window, cx);
    }

    fn editing_backspace(
        &mut self,
        _: &EditBackspace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(Editing {
            editor: Editor::Line(input, false),
            column,
            ..
        }) = &self.editing
            && input.read(cx).value().is_empty()
            && self.sheet.columns[*column].nullable
        {
            self.set_input_null(true, window, cx);
        } else {
            cx.propagate();
        }
    }

    fn render_header(&self, zoom: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme(cx);
        let line = Hsla::from(theme.palette.gray.solid(6));
        let muted = Hsla::from(theme.palette.gray.solid(10));
        let hover = Hsla::from(theme.table_cell_bg_hover);
        let offset = f32::from(self.sideways.0.offset.get()) / zoom;
        let edges = self.edges();
        let last = self.last();
        let cells = self
            .shown(zoom)
            .into_iter()
            .filter_map(|place| Some((place, self.visible().nth(place)?)))
            .map(|(place, column)| {
                let info = &self.sheet.columns[column.index];
                let name = SharedString::from(info.name.clone());
                let whole = |area: &Area| {
                    area.columns().contains(&place)
                        && last.is_some_and(|last| {
                            *area.rows().start() == 0 && *area.rows().end() == last.0
                        })
                };
                let selected = self.areas.iter().any(whole);
                let touched = self
                    .areas
                    .iter()
                    .any(|area| area.columns().contains(&place));
                let (bg, fg) = match (selected, touched) {
                    (true, _) => (
                        Some(theme.table_header_selected_bg),
                        theme.table_header_selected_fg,
                    ),
                    (_, true) => (
                        Some(theme.table_header_highlight_bg),
                        theme.table_header_highlight_fg,
                    ),
                    _ => (None, theme.table_fg),
                };
                let mark = match column.mark {
                    Mark::None => None,
                    Mark::Primary => Some((icons::VPN_KEY, theme.palette.yellow.solid(11))),
                    Mark::Foreign => Some((icons::VPN_KEY, theme.palette.primary.solid(9))),
                    Mark::Generated => Some((icons::BOLT, theme.palette.gray.alpha(8))),
                };
                let sort = self.sort.filter(|(index, _)| *index == column.index);
                let index = column.index;
                let arrow = column.sortable.then(|| {
                    let (glyph, color) = match sort {
                        Some((_, Direction::Asc)) => (icons::ARROW_DROP_UP, theme.table_fg),
                        Some((_, Direction::Desc)) => (icons::ARROW_DROP_DOWN, theme.table_fg),
                        None => (icons::UNFOLD_MORE, theme.palette.gray.solid(8)),
                    };
                    let color = if selected { fg } else { color };
                    div()
                        .id(("sort", place))
                        .role(Role::Button)
                        .aria_label(format!("Sort by {name}"))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(z(24.))
                        .rounded_full()
                        .hover(move |style| style.bg(hover))
                        .cursor_pointer()
                        .text_color(Hsla::from(color))
                        .child(icon(glyph).text_size(z(if sort.is_some() { 18. } else { 13. })))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(GridEvent::Sort(index));
                        }))
                        .seen()
                });
                let dragged = DraggedColumn {
                    grid: cx.entity_id(),
                    place,
                    name: name.clone(),
                };
                let grid = cx.entity_id();
                let target = Hsla::from(theme.table_resize_guide_bg);
                let handle = div()
                    .id(("resize-column", place))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(z(6.))
                    .cursor_col_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if event.click_count == 2 {
                                let max = this.widths.max;
                                this.fit(Some(index), max, window, cx);
                                cx.emit(GridEvent::Layout);
                                return;
                            }
                            let width = this.width_of(index);
                            this.drag = Some(Drag::Resize(place, event.position.x, width));
                        }),
                    )
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .seen();
                div()
                    .id(("column", place))
                    .role(Role::ColumnHeader)
                    .aria_label(name.clone())
                    .absolute()
                    .top_0()
                    .left(z(edges[place] - offset))
                    .w(z(column.width))
                    .h_full()
                    .flex()
                    .items_center()
                    .pl(z(PADDING))
                    .pr(z(4.))
                    .border_r_1()
                    .border_color(line)
                    .text_color(Hsla::from(fg))
                    .map(|this| match bg {
                        Some(bg) => this.bg(Hsla::from(bg)),
                        None => this.hover(move |style| style.bg(hover)),
                    })
                    .cursor_grab()
                    .children(mark.map(|(glyph, color)| {
                        let color = if selected { fg } else { color };
                        icon(glyph)
                            .text_size(z(13.))
                            .mr(z(7.))
                            .text_color(Hsla::from(color))
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .child(
                                div()
                                    .min_w(px(0.))
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name),
                            )
                            .when(self.types, |this| {
                                this.child(
                                    div()
                                        .flex_none()
                                        .ml(z(6.))
                                        .text_size(z(11.))
                                        .when(!selected, |this| this.text_color(muted))
                                        .child(info.data_type.clone()),
                                )
                            }),
                    )
                    .children(arrow)
                    .child(handle)
                    .tooltip(tooltip(column.tooltip.clone()))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            this.leave_editor(window, cx);
                            this.focus.focus(window, cx);
                            if !this.areas.iter().any(|area| {
                                area.columns().contains(&place)
                                    && this.last().is_some_and(|last| *area.rows().end() == last.0)
                                    && *area.rows().start() == 0
                            }) {
                                this.select_columns(place, false, false, cx);
                            }
                            cx.emit(GridEvent::Menu(Target::Column, event.position));
                        }),
                    )
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.leave_editor(window, cx);
                        this.focus.focus(window, cx);
                        let modifiers = event.modifiers();
                        let (extend, add) = (modifiers.shift, modifiers.secondary(cx));
                        let last = this.last().map_or(0, |last| last.0);
                        match !extend && !add && this.is_only((0, place), (last, place)) {
                            true => this.deselect(cx),
                            false => this.select_columns(place, extend, add, cx),
                        }
                    }))
                    .on_drag(dragged, |column, _, _, cx| cx.new(|_| column.clone()))
                    .drag_over::<DraggedColumn>(move |style, column, _, _| {
                        match column.grid == grid {
                            true => style.border_color(target),
                            false => style,
                        }
                    })
                    .on_drop(cx.listener(move |this, column: &DraggedColumn, _, cx| {
                        if column.grid == cx.entity_id() {
                            this.move_column(column.place, place, cx);
                        }
                    }))
                    .seen()
            });
        let cells: Vec<_> = cells.collect();
        let corner = div()
            .id("grid-corner")
            .aria_label("Select all")
            .absolute()
            .top_0()
            .left_0()
            .w(z(NUMBERS))
            .h_full()
            .bg(Hsla::from(theme.palette.gray.solid(2)))
            .border_r_1()
            .border_color(line)
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| {
                this.leave_editor(window, cx);
                this.focus.focus(window, cx);
                this.select_all(cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.leave_editor(window, cx);
                    this.focus.focus(window, cx);
                    this.select_all(cx);
                    cx.emit(GridEvent::Menu(Target::Corner, event.position));
                }),
            )
            .seen();
        div()
            .relative()
            .flex_none()
            .h(z(HEADER))
            .overflow_hidden()
            .border_b_1()
            .border_color(line)
            .bg(Hsla::from(theme.palette.gray.solid(2)))
            .text_size(z(12.))
            .children(cells)
            .child(corner)
            .into_any_element()
    }

    /// The places of the columns that are in view.
    fn shown(&self, zoom: f32) -> Range<usize> {
        let edges = self.edges();
        let start = f32::from(self.sideways.0.offset.get()) / zoom + NUMBERS;
        let width = f32::from(self.sideways.0.view.get().size.width) / zoom;
        // Not measured before the first frame.
        let width = if width > 0. { width } else { 4000. };
        let end = start - NUMBERS + width;
        let first = edges[1..].iter().take_while(|edge| **edge <= start).count();
        let count = edges[..edges.len() - 1]
            .iter()
            .take_while(|edge| **edge < end)
            .count();
        first..count.max(first)
    }

    fn render_row(&self, row: usize, zoom: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme(cx);
        let line = Hsla::from(theme.palette.gray.solid(6));
        let hover = Hsla::from(theme.table_cell_bg_hover);
        let muted = Hsla::from(theme.palette.gray.solid(10));
        let offset = f32::from(self.sideways.0.offset.get()) / zoom;
        let edges = self.edges();
        let content = &self.sheet.rows[row];
        let pending = content.deleted || content.saved.is_none();
        let failed = self.sheet.failed;
        let bg = match (content.deleted, content.saved.is_none()) {
            _ if pending && failed => theme.table_row_error_bg,
            (true, _) => theme.table_row_deleted_bg,
            (_, true) => theme.table_row_added_bg,
            _ if row.is_multiple_of(2) => theme.table_row_odd_bg,
            _ => theme.table_row_even_bg,
        };
        let group = SharedString::from(format!("grid-row-{row}"));
        let last = self.last().map_or(0, |last| last.1);
        let count = last + 1;
        let single = matches!(self.areas.as_slice(), [area] if area.anchor == area.head);
        let shown = self.shown(zoom);
        let columns = self.visible().enumerate();
        let columns = columns.skip(shown.start).take(shown.len());
        let cells = columns.map(|(place, column)| {
            let index = column.index;
            let value = &content.values[index];
            let edited = self.sheet.is_edited(row, index);
            let areas = self.areas.iter().filter(|area| area.has((row, place)));
            let areas: Vec<_> = areas.collect();
            let can_edit = self.can_edit(row, index);
            let saved = self.saved.contains(&(content.id, index));
            let bg = if edited && failed {
                Some(theme.table_row_error_bg)
            } else if saved {
                Some(theme.table_row_added_bg)
            } else if edited {
                Some(theme.table_cell_edited_bg)
            } else if !areas.is_empty() && !single {
                Some(theme.table_cell_selected_bg)
            } else {
                None
            };
            let shown = SharedString::from(cell::preview(value));
            let empty = value.is_null() || value.as_str() == Some("");
            let fg = match value {
                _ if empty => theme.table_cell_readonly_fg,
                Value::Bytes(_) => theme.table_cell_binary_fg,
                _ => theme.table_cell_fg,
            };
            let key = matches!(column.mark, Mark::Primary | Mark::Foreign);
            let link = column.link.as_ref();
            let link = link.filter(|_| !value.is_null() && content.saved.is_some());
            let link = link.map(|target| {
                let name = format!("View record in {target}");
                div()
                    .id(("open-key", row * count + place))
                    .role(Role::Button)
                    .aria_label(name.clone())
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(z(20.))
                    .rounded(z(4.))
                    .text_color(muted)
                    .cursor_pointer()
                    .invisible()
                    .group_hover(group.clone(), |style| style.visible())
                    .hover(move |style| style.bg(hover))
                    .child(icon(icons::LAUNCH).text_size(z(14.)))
                    .tooltip(tooltip(name))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(GridEvent::OpenKey(row, index));
                    }))
                    .seen()
            });
            let border = Hsla::from(theme.table_range_border);
            let frames = areas.iter().map(|area| {
                let (rows, columns) = (area.rows(), area.columns());
                div()
                    .absolute()
                    .inset_0()
                    .border_color(border)
                    .when(row == *rows.start(), |this| this.border_t_1())
                    .when(row == *rows.end(), |this| this.border_b_1())
                    .when(place == *columns.start(), |this| this.border_l_1())
                    .when(place == *columns.end(), |this| this.border_r_1())
            });
            let corner = (self.insertable || self.editable)
                && self.editing.is_none()
                && (self.areas.last()).is_some_and(|area| {
                    (*area.rows().end(), *area.columns().end()) == (row, place)
                });
            let handle = corner.then(|| {
                div()
                    .id("fill-handle")
                    .aria_label("Fill")
                    .absolute()
                    .right(px(0.))
                    .bottom(px(0.))
                    .size(z(6.))
                    .rounded_full()
                    .bg(border)
                    .cursor(CursorStyle::Crosshair)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            let area = this.areas.last().copied();
                            this.drag = area.map(Drag::Fill);
                        }),
                    )
                    .seen()
            });
            let hint = cell::tooltip(value, key);
            div()
                .id(("cell", row * count + place))
                .role(Role::Cell)
                .aria_label(shown.clone())
                .aria_selected(!areas.is_empty())
                .absolute()
                .top_0()
                .left(z(edges[place] - offset))
                .w(z(column.width))
                .h_full()
                .flex()
                .items_center()
                .px(z(PADDING))
                .border_r_1()
                .border_color(line)
                .text_color(Hsla::from(fg))
                .when(column.right, |this| this.justify_end())
                .when(can_edit, |this| this.cursor_pointer())
                .map(|this| match bg {
                    Some(bg) => this.bg(Hsla::from(bg)),
                    None => this.hover(move |style| style.bg(hover)),
                })
                .child(div().min_w(px(0.)).truncate().child(shown))
                .when(link.is_some() && !column.right, |this| {
                    this.child(div().flex_1())
                })
                .children(link)
                .children(frames)
                .children(handle)
                .tooltip(tooltip(hint))
                .seen()
        });
        let cells: Vec<_> = cells.collect();
        let touched = self.areas.iter().any(|area| area.rows().contains(&row));
        let whole = |area: &Area| area.has((row, 0)) && area.has((row, last));
        let selected = self.areas.iter().any(whole);
        let (over, fg) = match (selected, touched) {
            (true, _) => (
                Some(theme.table_header_selected_bg),
                theme.table_header_selected_fg,
            ),
            (_, true) => (
                Some(theme.table_header_highlight_bg),
                theme.table_header_highlight_fg,
            ),
            _ => (None, theme.table_fg),
        };
        let number = div()
            .id(("row-number", row))
            .role(Role::RowHeader)
            .aria_label(format!("Row {}", self.first_row + row + 1))
            .absolute()
            .top_0()
            .left_0()
            .w(z(NUMBERS))
            .h_full()
            .bg(Hsla::from(theme.table_bg))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size_full()
                    .border_r_1()
                    .border_b_1()
                    .border_color(line)
                    .text_size(z(12.))
                    .text_color(Hsla::from(fg))
                    .when(selected, |this| this.font_weight(FontWeight::BOLD))
                    .map(|this| match over {
                        Some(over) => this.bg(Hsla::from(over)),
                        None => this.hover(move |style| style.bg(hover)),
                    })
                    .child((self.first_row + row + 1).to_string()),
            )
            .seen();
        div()
            .group(group)
            .relative()
            .h(z(ROW))
            .w_full()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .h_full()
                    // Ends with the last column.
                    .w(z(edges[edges.len() - 1] - offset))
                    .border_b_1()
                    .border_color(line)
                    .bg(Hsla::from(bg)),
            )
            .children(cells)
            .child(number)
            .into_any_element()
    }

    fn render_editor(&self, zoom: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editing = self.editing.as_ref()?;
        let row = self
            .sheet
            .rows
            .iter()
            .position(|row| row.id == editing.row)?;
        let visible = self.visible();
        let (place, column) = visible
            .enumerate()
            .find(|(_, column)| column.index == editing.column)?;
        let right = column.right;
        let theme = theme(cx);
        let edges = self.edges();
        let offset = f32::from(self.sideways.0.offset.get()) / zoom;
        let top = row as f32 * ROW + f32::from(self.scroll.offset().y) / zoom;
        let width = edges[place + 1] - edges[place];
        let frame = div()
            .id("cell-editor")
            .key_context("GridEditor")
            .absolute()
            .top(z(top))
            .left(z(edges[place] - offset))
            .occlude()
            .text_size(z(12.))
            .text_color(Hsla::from(theme.table_cell_fg))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| {
                this.end_editor(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &EditNext, window, cx| {
                this.end_and_step(0, 1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &EditPrevious, window, cx| {
                this.end_and_step(0, -1, window, cx);
            }));
        let line = Hsla::from(theme.table_range_border);
        Some(match &editing.editor {
            Editor::Line(input, null) => {
                let nullable = self.sheet.columns[editing.column].nullable;
                let clear = (nullable && !null).then(|| {
                    icon_button("nullify", icons::CANCEL, "Nullify Value", 12., cx)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(Editing {
                                editor: Editor::Line(input, _),
                                ..
                            }) = &this.editing
                            {
                                let input = input.clone();
                                input.update(cx, |input, cx| {
                                    input.set_value("", window, cx);
                                    input.focus(window, cx);
                                });
                            }
                            this.set_input_null(true, window, cx);
                        }))
                        .seen()
                });
                frame
                    .on_action(cx.listener(|this, _: &SelectUp, window, cx| {
                        this.end_and_step(-1, 0, window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &SelectDown, window, cx| {
                        this.end_and_step(1, 0, window, cx);
                    }))
                    .on_action(cx.listener(Self::editing_backspace))
                    .flex()
                    .items_center()
                    .w(z(width))
                    .h(z(ROW))
                    // The button is on the side where the text doesn't start.
                    .when(right, |this| this.flex_row_reverse())
                    .when(clear.is_some(), |this| match right {
                        true => this.pl(z(2.)),
                        false => this.pr(z(4.)),
                    })
                    .bg(Hsla::from(theme.table_bg))
                    .border_1()
                    .border_color(line)
                    .child(
                        Input::new(input)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false)
                            .flex_1()
                            // The border takes the rest, so that the text stays in place.
                            .px(z(PADDING - 1.))
                            .when(clear.is_some(), |this| match right {
                                true => this.pl(z(2.)),
                                false => this.pr(z(2.)),
                            })
                            .when(right, |this| this.text_right())
                            .text_color(Hsla::from(theme.table_cell_fg))
                            .text_size(z(12.)),
                    )
                    .children(clear)
                    .seen()
            }
            Editor::Lines(input) => frame
                .w(z(width.max(240.)))
                .min_h(z(ROW))
                .py(z(4.))
                .bg(Hsla::from(theme.table_bg))
                .border_1()
                .border_color(line)
                .shadow_md()
                .child(
                    Textarea::new(input)
                        .appearance(false)
                        .bordered(false)
                        .px(z(6.))
                        .text_size(z(12.)),
                )
                .seen(),
            Editor::List(values, at) => {
                let hover = Hsla::from(theme.table_cell_bg_hover);
                let rows = values.iter().enumerate().map(|(index, value)| {
                    let label = SharedString::from(cell::preview(value));
                    let active = index == *at;
                    div()
                        .id(("cell-choice", index))
                        .role(Role::ListBoxOption)
                        .aria_label(label.clone())
                        .aria_selected(active)
                        .flex()
                        .items_center()
                        .h(z(26.))
                        .px(z(8.))
                        .cursor_pointer()
                        .map(|this| match active {
                            true => this
                                .bg(Hsla::from(theme.palette.blue.solid(9)))
                                .text_color(white()),
                            false => this.hover(move |style| style.bg(hover)),
                        })
                        .child(label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(Editing {
                                editor: Editor::List(_, at),
                                ..
                            }) = &mut this.editing
                            {
                                *at = index;
                            }
                            this.end_editor(true, window, cx);
                        }))
                        .seen()
                });
                let rows: Vec<_> = rows.collect();
                // Goes over the edge of the grid if there is no space below.
                let list = div()
                    .id("cell-choices")
                    .occlude()
                    .min_w(z(width))
                    .max_h(z(260.))
                    .overflow_y_scroll()
                    .rounded(z(2.))
                    .bg(Hsla::from(theme.panel_bg))
                    .text_color(Hsla::from(theme.panel_fg))
                    .shadow_lg()
                    .children(rows)
                    .seen();
                frame
                    .w(z(width))
                    .h(z(ROW))
                    .border_1()
                    .border_color(Hsla::from(theme.table_range_border))
                    .child(div().h_full())
                    .child(
                        deferred(anchored().snap_to_window_with_margin(px(4.)).child(list))
                            .with_priority(1),
                    )
                    .seen()
            }
        })
    }
}

impl Render for Grid {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        let zoom = zoom(window);
        let end = self.edges().last().copied().unwrap_or(0.);
        self.sideways.0.content.set(px(end * zoom));
        // The window may have become larger.
        self.sideways.set(self.sideways.0.offset.get());
        let view = self.sideways.clone();
        let measure = canvas(
            move |bounds, window, _| {
                let first = view.0.view.get().size != bounds.size;
                view.0.view.set(bounds);
                if first {
                    // Which columns are in view depends on it.
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let rows = uniform_list(
            "grid-rows",
            self.sheet.rows.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .map(|row| this.render_row(row, zoom, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        let note = if self.loading {
            Some("Loading...")
        } else if self.sheet.rows.is_empty() {
            Some("No Data")
        } else {
            None
        };
        let note = note.map(|note| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .text_color(Hsla::from(theme.palette.gray.solid(10)))
                .child(
                    div()
                        .id("grid-note")
                        .aria_label(note)
                        .px(r(0.8))
                        .py(r(0.4))
                        .rounded(z(8.))
                        .when(self.loading, |this| this.bg(Hsla::from(theme.table_bg)))
                        .child(note)
                        .seen(),
                )
        });
        let sideways = self.sideways.clone();
        let body = div()
            .id("grid-body")
            .relative()
            .flex_1()
            .min_h(px(0.))
            .overflow_hidden()
            .child(measure)
            .child(rows)
            .children(self.render_editor(zoom, cx))
            .children(note)
            .child(Scrollbar::vertical(&self.scroll).id("grid-scroll-down"))
            .child(Scrollbar::horizontal(&self.sideways).id("grid-scroll-side"))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
            .on_scroll(cx.listener(move |_, event: &ScrollEvent, window, cx| {
                let delta = event.delta.pixel_delta(window.line_height());
                // Shift turns a wheel that only goes up and down.
                let x = match event.modifiers.shift && delta.x.is_zero() {
                    true => delta.y,
                    false => delta.x,
                };
                if !x.is_zero() && (x.abs() > delta.y.abs() || event.modifiers.shift) {
                    sideways.set(sideways.0.offset.get() - x);
                    cx.notify();
                }
            }));
        div()
            .id("grid")
            .role(Role::Grid)
            .key_context("Grid")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .bg(Hsla::from(theme.table_bg))
            .text_color(Hsla::from(theme.table_fg))
            .text_size(metrics_size())
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.end_drag(cx)),
            )
            .on_action(cx.listener(|this, _: &input::Copy, _, cx| {
                if !this.is_editing() {
                    this.copy(Format::Plain, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &input::SelectAll, _, cx| {
                if !this.is_editing() {
                    this.select_all(cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &Cancel, window, cx| match this.is_editing() {
                    true => this.end_editor(false, window, cx),
                    false => cx.propagate(),
                }),
            )
            .when(self.insertable, |this| {
                this.on_action(cx.listener(|this, _: &input::Paste, _, cx| {
                    if !this.is_editing() {
                        this.paste(cx)
                    }
                }))
                .on_action(cx.listener(|this, _: &input::Undo, _, cx| {
                    if !this.is_editing() {
                        this.undo(true, cx)
                    }
                }))
                .on_action(cx.listener(|this, _: &input::Redo, _, cx| {
                    if !this.is_editing() {
                        this.undo(false, cx)
                    }
                }))
                .on_action(cx.listener(|this, _: &CloneRows, _, cx| {
                    if !this.is_editing() {
                        this.clone_rows(cx)
                    }
                }))
                .on_action(cx.listener(|this, _: &DeleteRows, _, cx| {
                    if !this.is_editing() {
                        this.delete_rows(cx)
                    }
                }))
                .on_action(
                    cx.listener(|this, _: &SetNull, _, cx| match this.is_editing() {
                        true => cx.propagate(),
                        false => this.set_null(cx),
                    }),
                )
            })
            .child(self.render_header(zoom, cx))
            .child(body)
            .seen()
    }
}

fn metrics_size() -> Rems {
    z(f32::from(metrics::GRID_FONT_SIZE))
}
