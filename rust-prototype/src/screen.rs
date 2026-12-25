//! The connected screen, measured from the current app's stylesheets.
use crate::{
    data,
    editor::{Schema, SqlEditor},
    grid::{Grid, icon},
    palette::dark as p,
    theme::{c, rem},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Table,
    Query,
}

pub struct Screen {
    pub tab: Tab,
    pub grid: Entity<Grid>,
    pub editor: Entity<SqlEditor>,
    rows: usize,
}

impl Screen {
    pub fn new(tab: Tab, rows: usize, vim: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let grid = cx.new(|cx| Grid::new(data::columns(), data::rows(rows), window, cx));
        cx.observe(&grid, |_, _, cx| cx.notify()).detach();
        let editor = cx.new(|cx| SqlEditor::new(data::SQL, Schema(data::schema()), vim, window, cx));
        Self { tab, grid, editor, rows }
    }

    fn titlebar(&self) -> impl IntoElement {
        row()
            .relative()
            .flex_none()
            .h(px(40.))
            .pl(px(80.))
            .pr(rem(0.4))
            .bg(c(p::GRAY_2))
            .border_b_1()
            .border_color(c(p::GRAY_6))
            .child(
                row()
                    .h(px(28.))
                    .gap(rem(0.45))
                    .pl(rem(0.5))
                    .pr(rem(0.6))
                    .rounded(px(8.))
                    .bg(c(p::GRAY_A3))
                    .border_1()
                    .border_color(c(p::GRAY_A4))
                    .text_size(rem(0.8))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(
                        div().size(px(14.)).rounded_full().bg(c(0x15db9533)).p(px(3.)).child(
                            div().size(px(8.)).rounded_full().bg(c(p::GREEN_9)),
                        ),
                    )
                    .child("sakila")
                    .child(
                        div()
                            .px(px(6.))
                            .rounded(px(4.))
                            .bg(c(p::GRAY_A4))
                            .text_size(rem(0.68))
                            .font_weight(FontWeight::MEDIUM)
                            .child("mysql"),
                    ),
            )
            .child(
                div().absolute().inset_0().flex().items_center().justify_center().child(
                    row()
                        .w(px(420.))
                        .h(px(28.))
                        .gap(rem(0.5))
                        .pl(rem(0.6))
                        .pr(rem(0.4))
                        .rounded(px(8.))
                        .bg(c(p::GRAY_A3))
                        .text_size(rem(0.8))
                        .child(icon("search", 16., p::GRAY_11))
                        .child(div().flex_1().child("Search tables, views and queries"))
                        .child(
                            div()
                                .px(px(6.))
                                .rounded(px(4.))
                                .bg(c(p::GRAY_A3))
                                .text_size(rem(0.7))
                                .child("⌘P"),
                        ),
                ),
            )
            .child(div().flex_1())
            .child(row().gap(rem(0.5)).mr(rem(0.75)).child(dock(true)).child(dock(false)))
    }

    fn sidebar(&self) -> impl IntoElement {
        let section = |name: &'static str, glyph: &'static str| {
            row()
                .h(px(28.))
                .px(rem(0.6))
                .gap(rem(0.35))
                .border_t_1()
                .border_color(c(p::GRAY_6))
                .text_size(rem(0.8))
                .font_weight(FontWeight::MEDIUM)
                .child(icon("chevron_right", 16., p::GRAY_11))
                .child(icon(glyph, 15., p::GRAY_11))
                .child(name)
        };
        col()
            .flex_none()
            .w(px(300.))
            .h_full()
            .bg(c(p::GRAY_2))
            .child(
                row().px(rem(0.8)).pt(rem(0.4)).child(
                    row()
                        .flex_1()
                        .h(px(26.))
                        .px(rem(0.6))
                        .border_1()
                        .border_color(c(p::GRAY_A6))
                        .rounded(px(4.))
                        .text_size(px(12.))
                        .text_color(c(p::GRAY_10))
                        .child(div().flex_1().child("Filter"))
                        .child(icon("filter_list", 14., p::GRAY_11)),
                ),
            )
            .child(
                row()
                    .px(rem(0.8))
                    .pt(rem(0.8))
                    .pb(rem(0.4))
                    .text_size(rem(0.85))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(p::GRAY_12))
                    .child("Tables & views")
                    .child(div().flex_1())
                    .child(icon("add", 16., p::GRAY_A10)),
            )
            .child(
                col().flex_1().px(rem(0.3)).overflow_hidden().children(data::TABLES.map(|t| {
                    let open = t == "film";
                    row()
                        .h(px(22.8))
                        .gap(rem(0.35))
                        .px(rem(0.4))
                        .rounded(px(4.))
                        .text_size(rem(0.85))
                        .when(open, |s| s.bg(c(p::GRAY_A3)).text_color(c(p::GRAY_12)))
                        .child(icon("keyboard_arrow_right", 16., p::GRAY_10))
                        .child(icon("grid_on", 13., p::YELLOW_11))
                        .child(t)
                })),
            )
            .child(section("Saved queries", "star"))
            .child(section("History", "history"))
    }

    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = |this: Tab, title: &'static str, glyph: &'static str, color: u32| {
            let on = self.tab == this;
            row()
                .id(title)
                .h(rem(2.4))
                .px(rem(0.6))
                .gap(rem(0.4))
                .rounded_t(px(6.))
                .border_r_1()
                .border_color(c(p::GRAY_2))
                .bg(c(if on { p::BACKGROUND } else { p::GRAY_3 }))
                .text_size(rem(0.85))
                .when(on, |s| s.font_weight(FontWeight::SEMIBOLD).text_color(c(p::GRAY_12)))
                .child(icon(glyph, 15., color))
                .child(title)
                .child(div().w(px(8.)))
                .child(icon("close", 12., p::GRAY_11))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.tab = this;
                    cx.notify();
                }))
        };
        row()
            .flex_none()
            .bg(c(p::GRAY_2))
            .child(tab(Tab::Table, "film", "grid_on", p::YELLOW_11))
            .child(tab(Tab::Query, "Query #1", "code", p::PINK_11))
            .child(div().px(rem(0.6)).child(icon("add", 16., p::GRAY_A11)))
    }

    fn table_toolbar(&self, pending: usize) -> impl IntoElement {
        bar(px(40.))
            .child(button("refresh"))
            .child(button("add"))
            .child(button("filter_alt"))
            .child(
                row()
                    .flex_1()
                    .h(px(26.))
                    .px(rem(0.6))
                    .gap(rem(0.5))
                    .border_1()
                    .border_color(c(p::GRAY_A6))
                    .rounded(px(4.))
                    .text_size(px(11.6))
                    .child(div().text_color(c(p::PRIMARY_11)).font_weight(FontWeight::SEMIBOLD).child("WHERE"))
                    .child(div().text_color(c(p::GRAY_10)).child("name like 'Matthew%'")),
            )
            .child(primary("search", None))
            .when(pending > 0, |s| {
                s.child(flat().child("Reset"))
                    .child(primary("done", Some(format!("Apply {pending}").into())))
            })
            .child(button("schema"))
            .child(button("more_horiz"))
    }

    fn status(&self) -> impl IntoElement {
        row()
            .flex_none()
            .h(rem(2.1))
            .px(rem(0.4))
            .gap(rem(0.35))
            .bg(c(p::GRAY_2))
            .border_t_1()
            .border_color(c(p::GRAY_6))
            .text_size(rem(0.75))
            .text_color(c(p::GRAY_12))
            .child(icon("list_alt", 16., p::GRAY_12))
            .child(format!("{} records", self.rows))
            .child(div().w(rem(0.6)))
            .child(icon("update", 16., p::GRAY_12))
            .child("just now")
            .child(div().flex_1())
            .child(div().text_color(c(p::GRAY_11)).child("Page"))
            .child(
                row()
                    .w(px(44.))
                    .h(px(20.))
                    .px(rem(0.25))
                    .rounded(px(4.))
                    .bg(c(p::GRAY_A3))
                    .child("1"),
            )
            .child(icon("navigate_next", 18., p::GRAY_12))
            .child(icon("last_page", 18., p::GRAY_12))
    }
}

impl Render for Screen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pending = self.grid.read(cx).table.read(cx).delegate().edits.len();
        let content = match self.tab {
            Tab::Table => col()
                .size_full()
                .child(self.table_toolbar(pending))
                .child(div().flex_1().min_h_0().child(self.grid.clone())),
            Tab::Query => col()
                .size_full()
                .child(
                    bar(px(34.))
                        .child(primary("play_arrow", Some("Run".into())))
                        .child(flat().child("Save")),
                )
                .child(div().h(px(300.)).flex_none().child(self.editor.clone()))
                .child(div().h(px(1.)).flex_none().bg(c(p::GRAY_6)))
                .child(div().flex_1().min_h_0().child(self.grid.clone())),
        };
        col()
            .size_full()
            .bg(c(p::BACKGROUND))
            .text_color(c(p::GRAY_11))
            .text_size(px(14.))
            .child(self.titlebar())
            .child(
                row().flex_1().min_h_0().items_start().child(self.sidebar()).child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(self.tabs(cx))
                        .child(div().flex_1().min_h_0().child(content)),
                ),
            )
            .child(self.status())
    }
}

fn row() -> Div {
    div().flex().items_center()
}
fn col() -> Div {
    div().flex().flex_col()
}
fn bar(h: Pixels) -> Div {
    row().flex_none().h(h).px(rem(0.5)).gap(rem(0.25)).border_b_1().border_color(c(p::GRAY_6))
}
fn flat() -> Div {
    row()
        .flex_none()
        .h(px(26.))
        .px(rem(0.55))
        .gap(rem(0.3))
        .rounded(px(8.))
        .bg(c(p::GRAY_A3))
        .text_size(rem(0.78))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c(p::GRAY_12))
}
fn button(glyph: &'static str) -> Div {
    flat().px(rem(0.3)).child(icon(glyph, 16., p::GRAY_12))
}
fn primary(glyph: &'static str, label: Option<SharedString>) -> Div {
    flat()
        .bg(c(p::PRIMARY_9))
        .text_color(c(p::PRIMARY_CONTRAST))
        .when(label.is_none(), |s| s.px(rem(0.3)))
        .child(icon(glyph, 17., p::PRIMARY_CONTRAST))
        .children(label)
}
/// The sidebar toggles: Material Symbols' dock icons, drawn by hand here.
fn dock(left: bool) -> Div {
    div()
        .flex()
        .w(px(15.))
        .h(px(13.))
        .border_1()
        .border_color(c(p::GRAY_11))
        .rounded(px(2.))
        .when(!left, |s| s.justify_end())
        .child(div().w(px(5.)).h_full().bg(c(p::GRAY_11)))
}
