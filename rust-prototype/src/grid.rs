//! The data grid: cell ranges, in-cell editing, copy, typed colors.
use crate::{
    palette::dark as p,
    theme::{ICONS, c, rem},
};
use gpui_kit::component::{
    Sizable as _, Size,
    input::{Input, InputEvent, InputState},
    table::{Column, DataTable, TableDelegate, TableState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;

pub const ROW_HEIGHT: f32 = 30.;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Real(f64),
    Text(SharedString),
}

impl Value {
    pub fn text(&self) -> SharedString {
        match self {
            Value::Null => "(NULL)".into(),
            Value::Int(v) => v.to_string().into(),
            Value::Real(v) => format!("{v:.2}").into(),
            Value::Text(v) => v.clone(),
        }
    }
    fn copy(&self) -> SharedString {
        if *self == Value::Null { "".into() } else { self.text() }
    }
}

pub struct ColumnInfo {
    pub name: &'static str,
    pub kind: &'static str,
    pub width: f32,
    pub primary: bool,
    pub foreign: bool,
}

pub type Pos = (usize, usize);

struct Editing {
    at: Pos,
    input: Entity<InputState>,
    _events: Subscription,
}

pub struct Data {
    pub columns: Vec<ColumnInfo>,
    pub rows: Vec<Vec<Value>>,
    pub edits: HashMap<Pos, Value>,
    pub anchor: Pos,
    pub head: Pos,
    dragging: bool,
    editing: Option<Editing>,
    focus: FocusHandle,
}

impl Data {
    pub fn value(&self, at: Pos) -> &Value {
        self.edits.get(&at).unwrap_or(&self.rows[at.0][at.1])
    }
    /// Selected rows and columns, both inclusive.
    pub fn range(&self) -> (Pos, Pos) {
        let (a, h) = (self.anchor, self.head);
        ((a.0.min(h.0), a.1.min(h.1)), (a.0.max(h.0), a.1.max(h.1)))
    }
    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }
    pub fn copy_text(&self) -> String {
        let (from, to) = self.range();
        (from.0..=to.0)
            .map(|r| {
                (from.1..=to.1)
                    .map(|col| self.value((r, col)).copy().to_string())
                    .collect::<Vec<_>>()
                    .join("\t")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

type Table = TableState<Data>;

fn select(table: &mut Table, head: Pos, extend: bool, cx: &mut Context<Table>) {
    let data = table.delegate_mut();
    let head = (head.0.min(data.rows.len() - 1), head.1.min(data.columns.len() - 1));
    data.head = head;
    if !extend {
        data.anchor = head;
    }
    cx.notify();
}

fn begin_edit(table: &mut Table, window: &mut Window, cx: &mut Context<Table>) {
    let at = table.delegate().head;
    if table.delegate().columns[at.1].primary {
        return;
    }
    let text = table.delegate().value(at).copy();
    let input = cx.new(|cx| InputState::new(window, cx).default_value(text));
    let events = cx.subscribe_in(&input, window, |table, _, event, window, cx| match event {
        InputEvent::PressEnter { .. } | InputEvent::Blur => end_edit(table, true, window, cx),
        _ => {}
    });
    input.update(cx, |input, cx| {
        input.focus(window, cx);
        input.select_all(window, cx);
    });
    table.delegate_mut().editing = Some(Editing { at, input, _events: events });
    cx.notify();
}

fn end_edit(table: &mut Table, save: bool, window: &mut Window, cx: &mut Context<Table>) {
    let data = table.delegate_mut();
    let Some(edit) = data.editing.take() else { return };
    if save {
        let text = edit.input.read(cx).value();
        let old = &data.rows[edit.at.0][edit.at.1];
        let new = match old {
            _ if text == old.copy() => old.clone(),
            Value::Int(_) => text.parse().map_or(Value::Text(text), Value::Int),
            Value::Real(_) => text.parse().map_or(Value::Text(text), Value::Real),
            _ => Value::Text(text),
        };
        if new == *old {
            data.edits.remove(&edit.at);
        } else {
            data.edits.insert(edit.at, new);
        }
    }
    data.focus.clone().focus(window, cx);
    cx.notify();
}

impl TableDelegate for Data {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len() + 1
    }
    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }
    fn column(&self, ix: usize, _: &App) -> Column {
        if ix == 0 {
            return Column::new("#", "").width(px(40.)).fixed_left().resizable(false).p_0();
        }
        let info = &self.columns[ix - 1];
        Column::new(info.name, info.name)
            .width(px(info.width))
            .min_width(px(40.))
            .max_width(px(1000.))
            .p_0()
    }

    fn render_th(&mut self, ix: usize, _: &mut Window, _: &mut Context<Table>) -> impl IntoElement {
        let cell = div().relative().size_full().flex().items_center();
        // The table keeps 8px free on the right for its own sort icon.
        let fill = div().absolute().top_0().bottom_0().left_0().right(px(-8.));
        if ix == 0 {
            return cell.child(fill.border_r_1().border_color(c(p::GRAY_6)));
        }
        let (from, to) = self.range();
        let info = &self.columns[ix - 1];
        cell.pl(px(8.))
            .gap(rem(0.3))
            .text_size(px(10.8))
            .font_weight(FontWeight::BOLD)
            .when((from.1..=to.1).contains(&(ix - 1)), |s| s.child(fill.bg(c(p::GRAY_A3))))
            .when(info.primary || info.foreign, |s| {
                let color = if info.primary { p::BLUE_11 } else { p::PRIMARY_9 };
                s.child(icon("vpn_key", 13., color))
            })
            .child(info.name)
            .child(
                div()
                    .text_size(px(9.7))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(c(p::GRAY_10))
                    .child(info.kind),
            )
            .child(div().flex_1())
            .child(icon("arrow_drop_up", 16., p::GRAY_A10))
    }

    fn render_td(
        &mut self,
        row: usize,
        ix: usize,
        _: &mut Window,
        cx: &mut Context<Table>,
    ) -> impl IntoElement {
        let (from, to) = self.range();
        let in_row = (from.0..=to.0).contains(&row);
        let base = div()
            .size_full()
            .flex()
            .items_center()
            .overflow_hidden()
            .border_r_1()
            .border_color(c(p::GRAY_6))
            .when(row % 2 == 0, |s| s.bg(c(p::GRAY_A2)));
        if ix == 0 {
            return base
                .justify_center()
                .text_size(px(9.6))
                .text_color(c(if in_row { p::GRAY_12 } else { p::GRAY_10 }))
                .when(in_row, |s| s.bg(c(p::GRAY_A3)))
                .child((row + 1).to_string())
                .into_any_element();
        }
        let at = (row, ix - 1);
        if let Some(edit) = self.editing.as_ref().filter(|e| e.at == at) {
            return base
                .bg(c(p::GRAY_A5))
                .border_b_1()
                .child(Input::new(&edit.input).appearance(false).with_size(Size::Small))
                .into_any_element();
        }
        let value = self.value(at);
        let color = if *value == Value::Null { p::GRAY_10 } else { p::GRAY_12 };
        let number = self.columns[at.1].kind != "varchar" && self.columns[at.1].kind != "text";
        let selected = in_row && (from.1..=to.1).contains(&at.1);
        let single = from == to;
        base.relative()
            .px(rem(0.8))
            .text_size(px(12.))
            .text_color(c(color))
            .when(number, |s| s.justify_end())
            .when(selected && !single, |s| s.bg(c(p::GRAY_A3)))
            .when(self.edits.contains_key(&at), |s| s.bg(c(p::YELLOW_A5)))
            .hover(|s| s.bg(c(p::GRAY_A3)))
            .child(div().truncate().child(value.text()))
            .when(selected, |s| {
                s.child(
                    div()
                        .absolute()
                        .inset_0()
                        .border_color(c(p::PRIMARY_9))
                        .when(row == from.0, |s| s.border_t_1())
                        .when(row == to.0, |s| s.border_b_1())
                        .when(at.1 == from.1, |s| s.border_l_1())
                        .when(at.1 == to.1, |s| s.border_r_1()),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |table, e: &MouseDownEvent, window, cx| {
                    end_edit(table, true, window, cx);
                    table.delegate().focus.clone().focus(window, cx);
                    window.prevent_default();
                    table.delegate_mut().dragging = true;
                    select(table, at, e.modifiers.shift, cx);
                    if e.click_count == 2 {
                        begin_edit(table, window, cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |table, e: &MouseMoveEvent, _, cx| {
                let data = table.delegate();
                if data.dragging && e.pressed_button == Some(MouseButton::Left) && data.head != at {
                    select(table, at, true, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|table, _, _, _| table.delegate_mut().dragging = false),
            )
            .into_any_element()
    }
}

pub fn icon(name: &'static str, size: f32, color: u32) -> Div {
    div()
        .flex_none()
        .font_family(ICONS)
        .font_weight(FontWeight::NORMAL)
        .text_size(px(size))
        .line_height(px(size))
        .text_color(c(color))
        .child(name)
}

pub struct Grid {
    pub table: Entity<Table>,
}

impl Grid {
    pub fn new(
        columns: Vec<ColumnInfo>,
        rows: Vec<Vec<Value>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let data = Data {
            columns,
            rows,
            edits: HashMap::new(),
            anchor: (0, 0),
            head: (0, 0),
            dragging: false,
            editing: None,
            focus: cx.focus_handle(),
        };
        let table = cx.new(|cx| {
            TableState::new(data, window, cx)
                .row_selectable(false)
                .col_selectable(false)
                .sortable(false)
        });
        cx.observe(&table, |_, _, cx| cx.notify()).detach();
        Self { table }
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &e.keystroke;
        let mods = key.modifiers;
        self.table.update(cx, |table, cx| {
            let data = table.delegate();
            if data.is_editing() {
                if key.key == "escape" {
                    end_edit(table, false, window, cx);
                    cx.stop_propagation();
                }
                return;
            }
            let (r, col) = data.head;
            let (last_r, last_c) = (data.rows.len() - 1, data.columns.len() - 1);
            let cmd = mods.secondary(cx);
            let to = match key.key.as_str() {
                "up" => (if cmd { 0 } else { r.saturating_sub(1) }, col),
                "down" => (if cmd { last_r } else { r + 1 }, col),
                "left" => (r, if cmd { 0 } else { col.saturating_sub(1) }),
                "right" | "tab" if !mods.shift || key.key == "right" => {
                    (r, if cmd { last_c } else { col + 1 })
                }
                "tab" => (r, col.saturating_sub(1)),
                "pageup" => (r.saturating_sub(20), col),
                "pagedown" => (r + 20, col),
                "enter" | "f2" => {
                    begin_edit(table, window, cx);
                    cx.stop_propagation();
                    return;
                }
                "a" if cmd => {
                    let data = table.delegate_mut();
                    data.anchor = (0, 0);
                    data.head = (last_r, last_c);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "c" if cmd => {
                    cx.write_to_clipboard(ClipboardItem::new_string(data.copy_text()));
                    cx.stop_propagation();
                    return;
                }
                _ => return,
            };
            select(table, to, mods.shift && key.key != "tab", cx);
            let (r, col) = table.delegate().head;
            table.scroll_to_row(r, cx);
            table.scroll_to_col(col + 1, cx);
            cx.stop_propagation();
        });
    }
}

impl Render for Grid {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus = self.table.read(cx).delegate().focus.clone();
        div()
            .id("grid")
            .size_full()
            .track_focus(&focus)
            .on_key_down(cx.listener(Self::key))
            .child(
                DataTable::new(&self.table)
                    .with_size(Size::Size(px(ROW_HEIGHT)))
                    .header_row_height(px(32.))
                    .fixed_cols_border(false)
                    .bordered(false),
            )
    }
}
