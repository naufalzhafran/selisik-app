//! The dialog that chooses the theme.

use crate::{State, Workspace, apply_theme};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::settings::Appearance as Mode;
use selisik_ui::controls::*;
use selisik_ui::{Color, Theme, ThemeId, icons, theme};

/// The width of the picture of a theme.
const WIDTH: f32 = 156.;
const HEIGHT: f32 = WIDTH * 0.625;
/// The size of its text.
const EM: f32 = WIDTH * 0.036;
/// The line between light and dark is drawn in as many steps.
const STEPS: u8 = 12;

fn em(size: f32) -> Rems {
    z(EM * size)
}

/// A small picture of the app in a theme.
fn picture(theme: &Theme) -> Div {
    let color = |color: Color| Hsla::from(color);
    let row = || div().flex().flex_none().items_center();
    let glyph = |glyph: char, size: f32| icon(glyph).text_size(em(size));
    let light = |color: u32| div().size(em(0.68)).rounded_full().bg(rgb(color));
    let small = em(0.85);

    let title = row()
        .relative()
        .h(em(1.8))
        .px(em(0.5))
        .gap(em(0.34))
        .text_size(small)
        .bg(color(theme.titlebar_bg))
        .text_color(color(theme.titlebar_fg))
        .children(
            cfg!(target_os = "macos")
                .then(|| {
                    [light(0xff5f57), light(0xfebc2e), light(0x28c840)].map(|dot| dot.flex_none())
                })
                .into_iter()
                .flatten(),
        )
        .child(div().flex_1().text_center().child("Selisik"));

    let entity = |name: &'static str, tone: Color| {
        row()
            .gap(em(0.4))
            .child(glyph(icons::GRID_ON, 1.).text_color(color(tone)))
            .child(div().truncate().child(name))
    };
    let sidebar = div()
        .flex()
        .flex_col()
        .flex_none()
        .w(em(6.))
        .gap(em(0.25))
        .px(em(0.6))
        .py(em(0.4))
        .text_size(small)
        .bg(color(theme.sidebar_bg))
        .text_color(color(theme.sidebar_fg))
        .child(div().font_weight(FontWeight::BOLD).child("Entities"))
        .child(entity("users", theme.icon_table_fg))
        .child(entity("orders", theme.icon_table_fg))
        .child(entity("active_users", theme.icon_view_fg));

    let tab = |name: &'static str, icon: char, tone: Color, active: bool| {
        let (fg, bg) = match active {
            true => (theme.tab_active_fg, theme.tab_active_bg),
            false => (theme.tab_fg, theme.tab_bg),
        };
        row()
            .gap(em(0.4))
            .px(em(0.6))
            .h_full()
            .bg(color(bg))
            .text_color(color(fg))
            .child(glyph(icon, 1.).text_color(color(tone)))
            .child(name)
    };
    let tabs = row()
        .h(em(1.9))
        .text_size(small)
        .bg(color(theme.tabs_header_bg))
        .child(tab("Query #1", icons::CODE, theme.icon_query_fg, true))
        .child(tab("users", icons::GRID_ON, theme.icon_table_fg, false));

    let (word, plain) = (theme.editor_keyword_fg, theme.editor_fg);
    let line = |number: &'static str, parts: &[(&'static str, Color)]| {
        row()
            .child(
                div()
                    .w(em(1.6))
                    .text_color(color(theme.editor_linenumber_fg))
                    .child(number),
            )
            .children(parts.iter().map(|(text, tone)| {
                div()
                    .whitespace_nowrap()
                    .mr(em(0.4))
                    .text_color(color(*tone))
                    .child(*text)
            }))
    };
    let editor = div()
        .relative()
        .flex_1()
        .px(em(0.6))
        .py(em(0.4))
        .font_family(crate::home::MONO)
        .text_size(em(0.9))
        .bg(color(theme.editor_bg))
        .child(line(
            "1",
            &[
                ("SELECT", word),
                ("*", plain),
                ("FROM", word),
                ("users", plain),
            ],
        ))
        .child(line(
            "2",
            &[
                ("WHERE", word),
                ("role =", plain),
                ("'admin'", theme.editor_string_fg),
            ],
        ))
        .child(line("3", &[("LIMIT", word), ("3", theme.editor_number_fg)]))
        .child(
            div()
                .absolute()
                .right(em(0.6))
                .bottom(em(0.4))
                .px(em(0.8))
                .rounded(em(0.4))
                .bg(color(theme.btn_primary_bg))
                .text_color(color(theme.btn_primary_fg))
                .child("Run"),
        );

    let cells = |values: [&'static str; 3], bg: Color, fg: Color, chosen: bool| {
        let cells = values.into_iter().enumerate().map(move |(index, value)| {
            let bg = match chosen && index < 2 {
                true => theme.table_cell_selected_bg,
                false => bg,
            };
            div()
                .flex_1()
                .px(em(0.5))
                .bg(color(bg))
                .text_color(color(fg))
                .child(value)
        });
        row().children(cells)
    };
    let (odd, even) = (theme.table_row_odd_bg, theme.table_row_even_bg);
    let results = div()
        .flex()
        .flex_col()
        .flex_none()
        .text_size(small)
        .line_height(relative(1.6))
        .bg(color(theme.background))
        .child(
            cells(
                ["id", "name", "role"],
                theme.table_bg,
                theme.table_fg,
                false,
            )
            .font_weight(FontWeight::BOLD),
        )
        .child(cells(
            ["1", "alice", "admin"],
            odd,
            theme.table_cell_fg,
            true,
        ))
        .child(cells(
            ["2", "bob", "admin"],
            even,
            theme.table_cell_fg,
            true,
        ));

    let status = row()
        .h(em(1.8))
        .gap(em(0.4))
        .px(em(0.6))
        .text_size(small)
        .bg(color(theme.statusbar_bg))
        .text_color(color(theme.statusbar_fg))
        .child(glyph(icons::LINK, 1.))
        .child(div().flex_1().child("my_database"))
        .child(glyph(icons::SETTINGS, 1.));

    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(z(WIDTH))
        .h(z(HEIGHT))
        .p(em(0.4))
        .line_height(relative(1.4))
        .bg(color(theme.app_bg))
        .text_color(color(theme.app_fg))
        .child(title)
        .child(
            div().flex().flex_1().min_h(px(0.)).child(sidebar).child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .child(tabs)
                    .child(editor)
                    .child(results),
            ),
        )
        .child(status)
}

/// Light on the left and dark on the right, with a slanted line between.
fn both(theme: ThemeId) -> Div {
    let steps = f32::from(STEPS);
    let (width, height) = (WIDTH, HEIGHT / steps);
    let dark = (0..STEPS).map(|step| {
        let step = f32::from(step);
        let left = width * (0.6 - 0.2 * (step + 0.5) / steps);
        div()
            .absolute()
            .left(z(left))
            .top(z(height * step))
            .w(z(width - left))
            // Longer, so that rounding leaves no gap to the next.
            .h(z(height + 1.))
            .overflow_hidden()
            .child(
                picture(theme.theme(true))
                    .absolute()
                    .left(z(-left))
                    .top(z(-height * step)),
            )
    });
    div()
        .relative()
        .child(picture(theme.theme(false)))
        .children(dark)
}

impl Workspace {
    fn change_theme(
        change: impl FnOnce(&mut selisik_core::settings::Settings),
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        State::update_settings(cx, change);
        apply_theme(window.appearance(), cx);
        cx.refresh_windows();
    }

    pub(crate) fn render_appearance(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let settings = State::get(cx).settings();
        let (mode, chosen) = (settings.appearance, ThemeId::from_id(&settings.theme_id));
        let own = theme(cx);
        let modes = [
            (Mode::Light, "Light"),
            (Mode::Dark, "Dark"),
            (Mode::Auto, "Auto"),
        ];
        let last = modes.len() - 1;
        let modes = modes.into_iter().enumerate().map(|(index, (value, name))| {
            let (bg, fg) = match value == mode {
                true => (own.btn_primary_bg, own.btn_primary_fg),
                false => (own.btn_flat_bg, own.btn_flat_fg),
            };
            div()
                .id(name)
                .role(Role::RadioButton)
                .aria_label(name)
                .aria_selected(value == mode)
                .px(r(1.))
                .py(r(0.35))
                .when(index == 0, |this| this.rounded_l(z(8.)))
                .when(index == last, |this| this.rounded_r(z(8.)))
                .text_size(z(12.))
                .font_weight(FontWeight::BOLD)
                .bg(Hsla::from(bg))
                .text_color(Hsla::from(fg))
                .cursor_pointer()
                .child(name)
                .on_click(cx.listener(move |_, _, window, cx| {
                    Self::change_theme(|settings| settings.appearance = value, window, cx);
                }))
                .seen()
        });
        let modes: Vec<_> = modes.collect();
        let cards = ThemeId::ALL.map(|id| {
            let selected = id == chosen;
            let ring = match selected {
                true => own.palette.primary.solid(9),
                false => own.palette.gray.solid(8),
            };
            let line = match selected {
                true => own.palette.primary.solid(8),
                false => own.palette.gray.solid(6),
            };
            let radio = div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(z(13.))
                .rounded_full()
                .border_1()
                .border_color(Hsla::from(ring))
                .when(selected, |this| {
                    this.child(div().size(z(7.)).rounded_full().bg(Hsla::from(ring)))
                });
            div()
                .id(id.name())
                .role(Role::RadioButton)
                .aria_label(id.name())
                .aria_selected(selected)
                .flex()
                .flex_col()
                .gap(r(0.35))
                .cursor_pointer()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(r(0.4))
                        .text_size(z(12.))
                        .font_weight(FontWeight::BOLD)
                        .child(radio)
                        .child(id.name()),
                )
                .child(
                    div()
                        .rounded(z(4.))
                        .border_1()
                        .border_color(Hsla::from(line))
                        .overflow_hidden()
                        .child(match mode {
                            Mode::Light => picture(id.theme(false)),
                            Mode::Dark => picture(id.theme(true)),
                            Mode::Auto => both(id),
                        }),
                )
                .on_click(cx.listener(move |_, _, window, cx| {
                    let change = |settings: &mut selisik_core::settings::Settings| {
                        settings.theme_id = id.id().into();
                    };
                    Self::change_theme(change, window, cx);
                }))
                .seen()
        });
        let heading = |text: &'static str| {
            div()
                .mt(r(0.4))
                .font_weight(FontWeight::BOLD)
                .child(text)
                .into_any_element()
        };
        vec![
            heading("Theme mode"),
            div().flex().children(modes).into_any_element(),
            div()
                .mt(r(0.6))
                .child(heading("Installed Themes"))
                .into_any_element(),
            div()
                .flex()
                .flex_wrap()
                .gap(z(11.))
                .pb(r(1.))
                .children(cards)
                .into_any_element(),
        ]
    }
}
