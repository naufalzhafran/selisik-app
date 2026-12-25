//! A list whose rows are edited in place, such as the columns of a table.
//!
//! Unlike the data grid, it fills the width, and its cells can offer choices.

use crate::cell;
use crate::copy::Cells;
use crate::sheet::Sheet;
use crate::{Cancel, EditBackspace, EditNext, EditPrevious, SelectDown, SelectUp};
use gpui_kit::component::input::{self, Input, InputEvent, InputState};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_db::{Column, Row as Values, Value};
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};
use std::collections::BTreeSet;
use std::ops::Range;
use std::rc::Rc;

const ROW: f32 = 38.;
const GAP: f32 = 3.;
const SIDE: f32 = 36.;

/// The choices for a cell, given the values of its row.
pub(crate) type Options = Rc<dyn Fn(&[Value]) -> Vec<String>>;

#[derive(Clone)]
pub(crate) enum Kind {
    Text,
    /// Text that can also be NULL.
    Nullable,
    Check,
    /// One of the choices.
    Choice(Options),
    /// Text, with choices to fill in.
    Suggest(Options),
    /// The same for several, divided by commas.
    Several(Options),
}

#[derive(Clone)]
pub(crate) struct FieldColumn {
    pub title: &'static str,
    pub kind: Kind,
    pub hint: Option<&'static str>,
    /// The least width, and the share of what is left.
    pub width: f32,
    pub grow: f32,
    /// Whether it can be changed in rows that exist, and in new ones.
    pub existing: bool,
    pub new: bool,
}

impl FieldColumn {
    pub fn new(title: &'static str, kind: Kind) -> Self {
        let (width, grow) = match kind {
            Kind::Check => (70., 0.),
            _ => (120., 1.),
        };
        Self {
            title,
            kind,
            hint: None,
            width,
            grow,
            existing: true,
            new: true,
        }
    }

    pub fn hint(mut self, hint: &'static str) -> Self {
        self.hint = Some(hint);
        self
    }

    pub fn wide(mut self) -> Self {
        (self.width, self.grow) = (180., 2.);
        self
    }

    /// Only in new rows.
    pub fn new_only(mut self) -> Self {
        self.existing = false;
        self
    }

    pub fn read_only(mut self) -> Self {
        (self.existing, self.new) = (false, false);
        self
    }

    pub fn when_editable(mut self, editable: bool) -> Self {
        self.existing &= editable;
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FieldEvent {
    /// Something changed.
    Edited,
    /// The cell of a row and a column was changed by the user.
    Changed(usize, usize),
}

struct Editing {
    row: u64,
    column: usize,
    /// `None` for a list to choose from.
    input: Option<Entity<InputState>>,
    null: bool,
    /// The choice that the arrow keys went to.
    at: Option<usize>,
    /// Whether text was typed, so that choices are filtered by it.
    typed: bool,
    _events: Option<Subscription>,
}

/// A row that is being moved.
#[derive(Clone)]
struct DraggedRow {
    owner: EntityId,
    row: usize,
    name: SharedString,
}

impl Render for DraggedRow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        div()
            .px(r(0.8))
            .py(r(0.4))
            .rounded(z(6.))
            .bg(Hsla::from(theme.panel_bg))
            .text_color(Hsla::from(theme.panel_fg))
            .shadow_md()
            .child(self.name.clone())
    }
}

pub(crate) struct Fields {
    pub focus: FocusHandle,
    pub sheet: Sheet,
    pub columns: Vec<FieldColumn>,
    /// Whether rows can be changed, added and removed.
    pub editable: bool,
    pub removable: bool,
    pub movable: bool,
    /// Ids of rows that cannot be changed.
    pub locked: BTreeSet<u64>,
    /// Shown when there are no rows.
    pub empty: &'static str,
    /// What the trash button says.
    pub remove: &'static str,
    filter: String,
    editing: Option<Editing>,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<FieldEvent> for Fields {}

impl Focusable for Fields {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Fields {
    pub fn new(columns: Vec<FieldColumn>, empty: &'static str, cx: &mut Context<Self>) -> Self {
        let mut fields = Self {
            focus: cx.focus_handle(),
            sheet: Sheet::default(),
            columns,
            editable: false,
            removable: false,
            movable: false,
            locked: BTreeSet::new(),
            empty,
            remove: "Delete",
            filter: String::new(),
            editing: None,
            scroll: UniformListScrollHandle::new(),
        };
        fields.set_rows(vec![], cx);
        fields
    }

    pub fn set_rows(&mut self, rows: Vec<Values>, cx: &mut Context<Self>) {
        let columns = self.columns.iter().map(|column| Column {
            name: column.title.into(),
            ..Column::default()
        });
        self.sheet = Sheet::new(columns.collect(), vec![], rows);
        self.editing = None;
        self.locked.clear();
        cx.notify();
    }

    /// How many changes wait to be saved.
    pub fn pending(&self) -> usize {
        let moved = self.movable && self.sheet.reordered();
        self.sheet.pending() + usize::from(moved)
    }

    fn matches(&self, row: usize) -> bool {
        let row = &self.sheet.rows[row];
        let mut texts = row.values.iter().map(cell::text);
        // What was just added stays in view.
        self.filter.is_empty()
            || row.saved.is_none()
            || texts.any(|text| text.to_lowercase().contains(&self.filter))
    }

    fn shown(&self) -> Vec<usize> {
        let rows = 0..self.sheet.rows.len();
        rows.filter(|row| self.matches(*row)).collect()
    }

    pub fn set_filter(&mut self, filter: &str, cx: &mut Context<Self>) {
        self.filter = filter.trim().to_lowercase();
        cx.notify();
    }

    /// How many rows match the filter, if there is one.
    pub fn matching(&self) -> Option<(usize, usize)> {
        let all = self.sheet.rows.len();
        (!self.filter.is_empty()).then(|| (self.shown().len(), all))
    }

    /// The rows that are shown, for the clipboard.
    pub fn cells(&self) -> Cells {
        let rows = self.shown().into_iter();
        Cells {
            names: self.columns.iter().map(|c| c.title.to_string()).collect(),
            numeric: false,
            rows: rows
                .map(|row| self.sheet.rows[row].values.clone())
                .collect(),
        }
    }

    fn can_edit(&self, row: usize, column: usize) -> bool {
        let (row, column) = (&self.sheet.rows[row], &self.columns[column]);
        let allowed = match row.saved {
            Some(_) => column.existing && !self.locked.contains(&row.id),
            None => column.new,
        };
        self.editable && allowed && !row.deleted
    }

    pub fn add(&mut self, values: Values, window: &mut Window, cx: &mut Context<Self>) {
        self.finish(window, cx);
        self.sheet.append(values);
        let last = self.shown().len() - 1;
        self.scroll.scroll_to_item(last, ScrollStrategy::Bottom);
        cx.emit(FieldEvent::Edited);
        cx.notify();
    }

    /// Changes one cell, as part of a change by the user.
    pub fn put(&mut self, row: usize, column: usize, value: Value, cx: &mut Context<Self>) {
        self.sheet.set(vec![(row, column, value)]);
        cx.emit(FieldEvent::Edited);
        cx.notify();
    }

    fn change(&mut self, row: usize, column: usize, value: Value, cx: &mut Context<Self>) {
        if self.sheet.rows[row].values[column] != value {
            self.put(row, column, value, cx);
            cx.emit(FieldEvent::Changed(row, column));
        }
    }

    pub fn discard(&mut self, cx: &mut Context<Self>) {
        self.editing = None;
        self.sheet.discard();
        cx.emit(FieldEvent::Edited);
        cx.notify();
    }

    fn undo(&mut self, back: bool, cx: &mut Context<Self>) {
        self.editing = None;
        let done = match back {
            true => self.sheet.undo(),
            false => self.sheet.redo(),
        };
        if done {
            cx.emit(FieldEvent::Edited);
            cx.notify();
        }
    }

    fn remove_row(&mut self, row: usize, cx: &mut Context<Self>) {
        self.editing = None;
        match self.sheet.rows[row].deleted {
            true => self.sheet.keep(row),
            false => self.sheet.delete(&[row]),
        }
        cx.emit(FieldEvent::Edited);
        cx.notify();
    }

    fn move_row(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        // New columns are always added after the others.
        let saved = |row: &usize| self.sheet.rows[*row].saved.is_some();
        if saved(&from) == saved(&to) {
            self.sheet.move_row(from, to);
            cx.emit(FieldEvent::Edited);
            cx.notify();
        }
    }

    fn options(&self, row: usize, column: usize) -> Vec<String> {
        match &self.columns[column].kind {
            Kind::Choice(options) | Kind::Suggest(options) | Kind::Several(options) => {
                options(&self.sheet.rows[row].values)
            }
            _ => vec![],
        }
    }

    fn edit(&mut self, row: usize, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.finish(window, cx);
        if row >= self.sheet.rows.len() || !self.can_edit(row, column) {
            return;
        }
        let value = self.sheet.rows[row].values[column].clone();
        let kind = self.columns[column].kind.clone();
        if let Kind::Check = kind {
            let on = value == Value::Bool(true);
            self.change(row, column, Value::Bool(!on), cx);
            return;
        }
        let null = value.is_null();
        let choice = matches!(kind, Kind::Choice(_));
        let (input, events) = if choice {
            self.focus.focus(window, cx);
            (None, None)
        } else {
            let text = cell::text(&value);
            let input = cx.new(|cx| {
                let input = InputState::new(window, cx).default_value(text);
                match kind {
                    Kind::Nullable if null => input.placeholder("(NULL)"),
                    _ => input,
                }
            });
            let events =
                cx.subscribe_in(
                    &input,
                    window,
                    |this, input, event, window, cx| match event {
                        InputEvent::PressEnter { .. } => this.accept(window, cx),
                        InputEvent::Change => {
                            let some = !input.read(cx).value().is_empty();
                            if let Some(editing) = &mut this.editing {
                                editing.null &= !some;
                                editing.typed = true;
                                editing.at = None;
                            }
                            cx.notify();
                        }
                        InputEvent::Blur => {
                            let own = this.editing.as_ref().and_then(|e| e.input.as_ref());
                            if own == Some(input) {
                                this.end(true, window, cx);
                            }
                        }
                        _ => {}
                    },
                );
            input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
            (Some(input), Some(events))
        };
        let at = choice.then(|| {
            let text = cell::text(&value);
            let options = self.options(row, column);
            options.iter().position(|option| *option == text)
        });
        self.editing = Some(Editing {
            row: self.sheet.rows[row].id,
            column,
            input,
            null,
            at: at.flatten(),
            typed: false,
            _events: events,
        });
        cx.notify();
    }

    fn place(&self) -> Option<(usize, usize)> {
        let editing = self.editing.as_ref()?;
        let mut rows = self.sheet.rows.iter();
        let row = rows.position(|row| row.id == editing.row)?;
        Some((row, editing.column))
    }

    /// The choices that match what was typed.
    fn choices(&self, cx: &App) -> Vec<String> {
        let (Some((row, column)), Some(editing)) = (self.place(), &self.editing) else {
            return vec![];
        };
        let mut options = self.options(row, column);
        if let (Some(input), true) = (&editing.input, editing.typed) {
            let text = input.read(cx).value().to_lowercase();
            let part = match self.columns[column].kind {
                Kind::Several(_) => text.rsplit(',').next().unwrap_or_default(),
                _ => &text,
            };
            options.retain(|option| option.to_lowercase().contains(part.trim()));
        }
        options
    }

    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.editing.as_ref().and_then(|editing| editing.at) {
            Some(at) => self.choose(at, window, cx),
            None => self.end(true, window, cx),
        }
    }

    fn choose(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(option), Some((row, column))) =
            (self.choices(cx).into_iter().nth(at), self.place())
        else {
            return;
        };
        if let Kind::Several(_) = self.columns[column].kind {
            // The list stays open for the next one.
            if let Some(editing) = &mut self.editing
                && let Some(input) = &editing.input
            {
                let text = input.read(cx).value().to_string();
                let kept = match (editing.typed, text.rfind(',')) {
                    (true, Some(comma)) => &text[..comma],
                    (true, None) => "",
                    (false, _) => &text,
                };
                let kept = kept.trim().trim_end_matches(',');
                let text = match kept.is_empty() {
                    true => option,
                    false => format!("{kept}, {option}"),
                };
                input.clone().update(cx, |input, cx| {
                    let end = text.len();
                    input.set_value(text, window, cx);
                    input.set_selected_range(end..end, cx);
                });
                (editing.typed, editing.at, editing.null) = (false, None, false);
            }
            cx.notify();
            return;
        }
        self.editing = None;
        self.focus.focus(window, cx);
        self.change(row, column, Value::Text(option), cx);
        cx.notify();
    }

    /// Keeps what is typed, as if Enter was pressed.
    pub fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end(true, window, cx);
    }

    fn end(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.place();
        let Some(editing) = self.editing.take() else {
            return;
        };
        cx.notify();
        let Some(input) = editing.input else {
            return;
        };
        if input.read(cx).focus_handle(cx).is_focused(window) {
            self.focus.focus(window, cx);
        }
        if let Some((row, column)) = place.filter(|_| keep) {
            let text = input.read(cx).value().to_string();
            let nullable = matches!(self.columns[column].kind, Kind::Nullable);
            // An empty text is never meant, but NULL is.
            let value = match text.trim().is_empty() {
                true if nullable => Value::Null,
                _ => Value::Text(text),
            };
            self.change(row, column, value, cx);
        }
    }

    /// Goes to the next cell that can be edited, in this row or another.
    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((row, column)) = self.place() else {
            return;
        };
        self.end(true, window, cx);
        let shown = self.shown();
        let count = self.columns.len();
        let Some(place) = shown.iter().position(|other| *other == row) else {
            return;
        };
        let mut cell = place * count + column;
        loop {
            cell = match forward {
                true => cell + 1,
                false => match cell.checked_sub(1) {
                    Some(cell) => cell,
                    None => return,
                },
            };
            let Some(row) = shown.get(cell / count) else {
                return;
            };
            let column = cell % count;
            let check = matches!(self.columns[column].kind, Kind::Check);
            if !check && self.can_edit(*row, column) {
                self.scroll
                    .scroll_to_item(cell / count, ScrollStrategy::Nearest);
                self.edit(*row, column, window, cx);
                return;
            }
        }
    }

    fn point(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = self.choices(cx).len();
        if let Some(editing) = self.editing.as_mut().filter(|_| count > 0) {
            editing.at = Some(match (editing.at, down) {
                (None, true) => 0,
                (None, false) => count - 1,
                (Some(at), true) => (at + 1) % count,
                (Some(at), false) => (at + count - 1) % count,
            });
            cx.notify();
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A list to choose from has no field that would take the keys.
        if self.editing.as_ref().is_none_or(|e| e.input.is_some()) {
            return;
        }
        match event.keystroke.key.as_str() {
            "up" => self.point(false, cx),
            "down" => self.point(true, cx),
            "enter" => self.accept(window, cx),
            "tab" => self.step(!event.keystroke.modifiers.shift, window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The width of a cell.
    fn sized(column: &FieldColumn, cell: Stateful<Div>) -> Stateful<Div> {
        let cell = cell.min_w(z(column.width));
        match column.grow > 0. {
            true => cell.flex_basis(z(column.width)).flex_grow(column.grow),
            false => cell.flex_none().w(z(column.width)),
        }
    }

    fn render_header(&self, cx: &App) -> AnyElement {
        let theme = theme(cx);
        let edge = Hsla::from(theme.palette.gray.solid(6));
        let cells = self.columns.iter().enumerate().map(|(index, column)| {
            let cell = div()
                .id(("field-title", index))
                .aria_label(column.title)
                .flex()
                .items_center()
                .gap(r(0.3))
                .h_full()
                .px(z(11.2))
                .when(index > 0, |this| this.border_l_1().border_color(edge))
                .child(div().min_w(px(0.)).truncate().child(column.title));
            let cell = Self::sized(column, cell);
            match column.hint {
                Some(hint) => cell
                    .child(icon(icons::INFO_OUTLINE).text_size(z(13.)))
                    .tooltip(tooltip(hint))
                    .seen(),
                None => cell.seen(),
            }
        });
        let cells: Vec<_> = cells.collect();
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(z(32.))
            .text_size(z(11.7))
            .font_weight(FontWeight::BOLD)
            .text_color(Hsla::from(theme.palette.gray.solid(10)))
            .when(self.movable, |this| {
                this.child(div().flex_none().w(z(SIDE - 8.)))
            })
            .children(cells)
            .when(self.removable, |this| {
                let side = div().flex_none().h_full().w(z(SIDE));
                this.child(side.border_l_1().border_color(edge))
            })
            .into_any_element()
    }

    fn render_row(&self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme(cx);
        let content = &self.sheet.rows[row];
        let new = content.saved.is_none();
        let failed = self.sheet.failed;
        let bg = match (content.deleted, new) {
            _ if failed && (new || content.deleted) => theme.table_row_error_bg,
            (true, _) => theme.table_row_deleted_bg,
            (_, true) => theme.table_row_added_bg,
            _ if row.is_multiple_of(2) => theme.table_row_even_bg,
            _ => theme.table_row_odd_bg,
        };
        let muted = Hsla::from(theme.palette.gray.solid(10));
        let hover = Hsla::from(theme.table_cell_bg_hover);
        let line = Hsla::from(theme.palette.primary.solid(9));
        let edge = Hsla::from(theme.palette.gray.solid(6));
        let count = self.columns.len();
        let cells = (0..count).map(|column| self.render_cell(row, column, cx));
        let cells: Vec<_> = cells.collect();
        let handle = self.movable.then(|| {
            let dragged = DraggedRow {
                owner: cx.entity_id(),
                row,
                name: cell::text(&content.values[0]).into(),
            };
            div()
                .id(("field-handle", row))
                .aria_label("Move")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(z(SIDE - 8.))
                .h_full()
                .cursor_grab()
                .text_color(muted)
                .child(icon(icons::DRAG_HANDLE).text_size(z(16.)))
                .on_drag(dragged, |row, _, _, cx| cx.new(|_| row.clone()))
                .seen()
        });
        let remove = self.removable.then(|| {
            let (glyph, name) = match content.deleted {
                true => (icons::REPLAY, "Undo"),
                false => (icons::CLOSE, self.remove),
            };
            let can = self.editable;
            div()
                .id(("field-remove", row))
                .role(Role::Button)
                .aria_label(format!("{name} row {}", row + 1))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(z(SIDE))
                .h_full()
                .border_l_1()
                .border_color(edge)
                .text_color(muted)
                .child(icon(glyph).text_size(z(18.)))
                .when(!can, |this| this.opacity(0.4))
                .when(can, |this| {
                    this.cursor_pointer()
                        .hover(move |style| style.bg(hover))
                        .tooltip(tooltip(name))
                        .on_click(cx.listener(move |this, _, _, cx| this.remove_row(row, cx)))
                })
                .seen()
        });
        let own = cx.entity_id();
        div()
            .h(z(ROW + GAP))
            .w_full()
            .py(z(GAP / 2.))
            .child(
                div()
                    .id(("field-row", row))
                    .flex()
                    .items_center()
                    .size_full()
                    .rounded(z(5.))
                    .overflow_hidden()
                    .border_b_1()
                    .border_color(edge)
                    .bg(Hsla::from(bg))
                    .children(handle)
                    .children(cells)
                    .children(remove)
                    .when(self.movable, |this| {
                        this.drag_over::<DraggedRow>(move |style, dragged, _, _| {
                            match dragged.owner == own {
                                true => style.border_color(line),
                                false => style,
                            }
                        })
                        .on_drop(cx.listener(
                            move |this, dragged: &DraggedRow, _, cx| {
                                if dragged.owner == cx.entity_id() {
                                    this.move_row(dragged.row, row, cx);
                                }
                            },
                        ))
                    }),
            )
            .into_any_element()
    }

    fn render_cell(&self, row: usize, column: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme(cx);
        let id = row * self.columns.len() + column;
        let info = &self.columns[column];
        let value = &self.sheet.rows[row].values[column];
        let can_edit = self.can_edit(row, column);
        let editing = self.place() == Some((row, column));
        let cell = div()
            .id(("field", id))
            .role(Role::Cell)
            .flex()
            .items_center()
            .h_full()
            .text_size(z(13.));
        let edge = Hsla::from(theme.palette.gray.solid(6));
        let cell =
            Self::sized(info, cell).when(column > 0, |this| this.border_l_1().border_color(edge));
        if let Some(editing) = self.editing.as_ref().filter(|_| editing) {
            return self.render_editor(cell, editing, cx);
        }
        let muted = Hsla::from(theme.palette.gray.solid(10));
        let hover = Hsla::from(theme.table_cell_bg_hover);
        let edited = self.sheet.is_edited(row, column);
        let shown = match (&info.kind, value) {
            (Kind::Check, value) => (*value == Value::Bool(true)).to_string(),
            // Only what can be NULL says so.
            (Kind::Nullable, Value::Null) => "(NULL)".into(),
            (_, Value::Null) => String::new(),
            (_, value) => cell::text(value).replace('\n', " "),
        };
        let shown = SharedString::from(shown);
        let label = match info.kind {
            Kind::Check => format!("{} {shown}", info.title).into(),
            _ => shown.clone(),
        };
        let content = match info.kind {
            Kind::Check => {
                let on = *value == Value::Bool(true);
                match can_edit {
                    true => check(on, cx),
                    false if on => icon(icons::CHECK).text_size(z(18.)),
                    false => check(false, cx).opacity(0.6),
                }
            }
            _ => div().min_w(px(0.)).truncate().child(shown.clone()),
        };
        let long = shown.len() > 24;
        let dim = value.is_null() || !can_edit;
        let bg = match self.sheet.failed {
            true => theme.table_row_error_bg,
            false => theme.table_cell_edited_bg,
        };
        cell.aria_label(label)
            .px(z(11.2))
            .overflow_hidden()
            .when(dim, |this| this.text_color(muted))
            .when(edited, |this| this.bg(Hsla::from(bg)))
            .child(content)
            .when(long, |this| this.tooltip(tooltip(shown)))
            .when(can_edit, |this| {
                this.cursor_pointer()
                    .when(!edited, |this| this.hover(move |style| style.bg(hover)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.edit(row, column, window, cx);
                    }))
            })
            .seen()
    }

    fn render_editor(
        &self,
        cell: Stateful<Div>,
        editing: &Editing,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme(cx);
        let kind = &self.columns[editing.column].kind;
        let offers = matches!(kind, Kind::Choice(_) | Kind::Suggest(_) | Kind::Several(_));
        let choices = if offers { self.choices(cx) } else { vec![] };
        let hover = Hsla::from(theme.table_cell_bg_hover);
        let muted = Hsla::from(theme.palette.gray.solid(10));
        let none = choices.is_empty() && matches!(kind, Kind::Choice(_));
        let rows = choices.into_iter().enumerate().map(|(index, option)| {
            let active = editing.at == Some(index);
            let label = SharedString::from(option);
            div()
                .id(("field-choice", index))
                .role(Role::ListBoxOption)
                .aria_label(label.clone())
                .aria_selected(active)
                .flex()
                .flex_none()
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
                    this.choose(index, window, cx);
                }))
                .seen()
        });
        let rows: Vec<_> = rows.collect();
        let list = (none || !rows.is_empty()).then(|| {
            let list = div()
                .id("field-choices")
                .occlude()
                .min_w(z(180.))
                .max_h(z(260.))
                .overflow_y_scroll()
                .rounded(z(4.))
                .bg(Hsla::from(theme.panel_bg))
                .text_color(Hsla::from(theme.panel_fg))
                .shadow_lg()
                // The field keeps the focus.
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                    let choice = this.editing.as_ref().is_some_and(|e| e.input.is_none());
                    if choice {
                        this.end(false, window, cx);
                    }
                }))
                .when(none, |this| {
                    this.child(div().p(z(8.)).text_color(muted).child("No options"))
                })
                .children(rows)
                .seen();
            div().absolute().left_0().top_full().child(
                deferred(anchored().snap_to_window_with_margin(px(4.)).child(list))
                    .with_priority(1),
            )
        });
        let content = match &editing.input {
            Some(input) => Input::new(input)
                .appearance(false)
                .bordered(false)
                .focus_bordered(false)
                .flex_1()
                .px(z(11.2))
                .text_size(z(13.))
                .into_any_element(),
            None => {
                let value = self
                    .place()
                    .map(|(row, column)| cell::text(&self.sheet.rows[row].values[column]));
                div()
                    .flex_1()
                    .px(z(11.2))
                    .truncate()
                    .child(value.unwrap_or_default())
                    .into_any_element()
            }
        };
        let clear = (matches!(kind, Kind::Nullable) && !editing.null).then(|| {
            icon_button("nullify", icons::CANCEL, "Nullify Value", 12., cx)
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    if let Some((row, column)) = this.place() {
                        this.editing = None;
                        this.focus.focus(window, cx);
                        this.change(row, column, Value::Null, cx);
                        cx.notify();
                    }
                }))
                .seen()
        });
        cell.key_context("GridEditor")
            .relative()
            .rounded(z(4.))
            .border_1()
            .border_color(Hsla::from(theme.input_border_focus))
            .bg(Hsla::from(theme.table_bg))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| this.end(false, window, cx)))
            .on_action(cx.listener(|this, _: &EditNext, window, cx| this.step(true, window, cx)))
            .on_action(cx.listener(|this, _: &EditPrevious, window, cx| {
                this.step(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectUp, _, cx| this.point(false, cx)))
            .on_action(cx.listener(|this, _: &SelectDown, _, cx| this.point(true, cx)))
            .on_action(|_: &EditBackspace, _, cx| cx.propagate())
            .child(content)
            .children(clear)
            .children(list)
            .seen()
    }
}

/// The box of a checkbox, without a label.
fn check(on: bool, cx: &App) -> Div {
    let theme = theme(cx);
    let (bg, border) = match on {
        true => (theme.checkbox_checked_bg, theme.checkbox_checked_bg),
        false => (theme.checkbox_bg, theme.checkbox_border),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(z(18.))
        .rounded(z(5.))
        .border_2()
        .border_color(Hsla::from(border))
        .bg(Hsla::from(bg))
        .text_color(Hsla::from(theme.checkbox_checked_fg))
        .when(on, |this| this.child(icon(icons::CHECK).text_size(z(14.))))
}

impl Render for Fields {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = Rc::new(self.shown());
        let muted = Hsla::from(theme(cx).palette.gray.solid(10));
        let note = match (self.sheet.rows.is_empty(), shown.is_empty()) {
            (true, _) => Some(self.empty),
            (_, true) => Some("No matches"),
            _ => None,
        };
        let rows = uniform_list(
            "field-rows",
            shown.len(),
            cx.processor({
                let shown = shown.clone();
                move |this, range: Range<usize>, _, cx| {
                    range
                        .map(|place| this.render_row(shown[place], cx))
                        .collect::<Vec<_>>()
                }
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        div()
            .id("fields")
            .role(Role::Grid)
            .key_context("Fields Grid")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .on_key_down(cx.listener(Self::key_down))
            .on_action(
                cx.listener(|this, _: &Cancel, window, cx| match this.editing {
                    Some(_) => this.end(false, window, cx),
                    None => cx.propagate(),
                }),
            )
            .on_action(
                cx.listener(|this, _: &input::Undo, _, cx| match this.editing {
                    Some(_) => cx.propagate(),
                    None => this.undo(true, cx),
                }),
            )
            .on_action(
                cx.listener(|this, _: &input::Redo, _, cx| match this.editing {
                    Some(_) => cx.propagate(),
                    None => this.undo(false, cx),
                }),
            )
            .child(self.render_header(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .child(rows)
                    .children(note.map(|note| {
                        div()
                            .id("fields-note")
                            .aria_label(note)
                            .absolute()
                            .top(r(1.5))
                            .w_full()
                            .flex()
                            .justify_center()
                            .text_color(muted)
                            .child(note)
                            .seen()
                    }))
                    .child(Scrollbar::vertical(&self.scroll).id("fields-scroll")),
            )
            .seen()
    }
}
