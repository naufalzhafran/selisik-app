//! Shared controls: buttons, fields, badges, alerts.
//!
//! Sizes are written in the pixels of the design. [`z`] makes them follow the
//! zoom level, because the window's `rem` grows with it.

use crate::{Color, Theme, icons, theme};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::*;
use gpui_kit::*;

/// A size that follows the zoom level.
pub fn z(size: f32) -> Rems {
    rems(size / 14.)
}

/// A size in the SCSS `rem` unit, which also follows the zoom level.
pub fn r(size: f32) -> Rems {
    rems(size)
}

/// Ends an element: tests can find it by its id, and others see no change.
pub trait Observe: IntoElement {
    fn seen(self) -> AnyElement;
}

impl Observe for Stateful<Div> {
    fn seen(self) -> AnyElement {
        self.test_support().into_any_element()
    }
}

/// An icon of the filled font, as large as the text unless changed.
pub fn icon(glyph: char) -> Div {
    div()
        .flex_none()
        .font_family(icons::FILLED)
        .font_weight(FontWeight::NORMAL)
        .line_height(relative(1.))
        .child(glyph.to_string())
}

pub fn outlined_icon(glyph: char) -> Div {
    icon(glyph).font_family(icons::OUTLINED)
}

/// An icon from an image file, in the color of `color`.
pub fn image_icon(path: &'static str, size: f32, color: impl Into<Hsla>) -> Svg {
    svg()
        .path(path)
        .flex_none()
        .size(z(size))
        .text_color(color.into())
}

/// The icon of a database type, such as `postgresql`.
pub fn database_icon(kind: &str, size: f32, cx: &App) -> Svg {
    let path = icons::database(kind).unwrap_or(icons::DATABASE);
    image_icon(path, size, theme(cx).app_fg)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    Plain,
    Flat,
    Primary,
    Danger,
}

/// A text button. Add `on_click` and, for an icon, a child before the label.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: ButtonKind,
    cx: &App,
) -> Stateful<Div> {
    let label = label.into();
    button_frame(id, &label, kind, cx).child(label)
}

pub fn icon_text_button(
    id: impl Into<ElementId>,
    glyph: char,
    label: impl Into<SharedString>,
    kind: ButtonKind,
    cx: &App,
) -> Stateful<Div> {
    let label = label.into();
    button_frame(id, &label, kind, cx)
        .child(icon(glyph).text_size(z(16.)))
        .child(label)
}

fn button_frame(
    id: impl Into<ElementId>,
    label: &SharedString,
    kind: ButtonKind,
    cx: &App,
) -> Stateful<Div> {
    let theme = theme(cx);
    let red = &theme.palette.red;
    let (fg, bg, hover) = match kind {
        ButtonKind::Plain => (theme.btn_fg, theme.btn_bg, theme.palette.gray.alpha(4)),
        ButtonKind::Flat => (
            theme.btn_flat_fg,
            theme.btn_flat_bg,
            theme.btn_flat_bg_hover,
        ),
        ButtonKind::Primary => (
            theme.btn_primary_fg,
            theme.btn_primary_bg,
            theme.btn_primary_bg_hover,
        ),
        ButtonKind::Danger => (red.contrast, red.solid(9), red.solid(10)),
    };
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(r(0.4))
        .h(z(28.))
        .min_w(z(76.))
        .px(r(1.))
        .rounded(z(6.))
        .text_size(z(13.))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        .text_color(Hsla::from(fg))
        .bg(Hsla::from(bg))
        .hover(move |style| style.bg(Hsla::from(hover)))
}

/// Makes a button smaller, as the SCSS `btn-small`.
pub fn small(button: Stateful<Div>) -> Stateful<Div> {
    button
        .h(z(24.))
        .min_w(px(0.))
        .px(r(0.65))
        .rounded(z(4.))
        .text_size(r(0.85))
}

/// Makes a button fit the toolbar of a tab.
pub fn tool(button: Stateful<Div>) -> Stateful<Div> {
    button.min_w(px(0.)).px(r(0.7)).text_size(r(0.9))
}

/// A button that is only an icon. Its name shows as a tooltip.
pub fn icon_button(
    id: impl Into<ElementId>,
    glyph: char,
    name: &'static str,
    size: f32,
    cx: &App,
) -> Stateful<Div> {
    icon_frame(id, name, size, cx).child(icon(glyph).text_size(z(size)))
}

/// An icon button with a tooltip that says more than its name.
pub fn hint_button(
    id: impl Into<ElementId>,
    glyph: char,
    name: &'static str,
    hint: impl Into<SharedString>,
    size: f32,
    cx: &App,
) -> Stateful<Div> {
    bare_icon_frame(id, name, size, cx)
        .tooltip(tooltip(hint))
        .child(icon(glyph).text_size(z(size)))
}

/// A button of a toolbar that is only an icon. Its background shows on hover.
pub fn toolbar_button(
    id: impl Into<ElementId>,
    glyph: Div,
    name: &'static str,
    hint: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    toolbar_frame(id, name, cx)
        .size(z(28.))
        .tooltip(tooltip(hint))
        .child(glyph.text_size(z(18.)))
}

/// A button of a toolbar with an icon and a label, without a background.
pub fn toolbar_text_button(
    id: impl Into<ElementId>,
    glyph: Div,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let label = label.into();
    let theme = theme(cx);
    tool(button_frame(id, &label, ButtonKind::Plain, cx))
        .text_color(Hsla::from(theme.palette.gray.solid(12)))
        .child(
            // The icon keeps a color of its own.
            div()
                .text_color(Hsla::from(theme.palette.gray.solid(10)))
                .child(glyph.text_size(z(17.))),
        )
        .child(label)
}

/// A line between groups of buttons in a toolbar.
pub fn toolbar_line(cx: &App) -> Div {
    div()
        .flex_none()
        .w(px(1.))
        .h(z(16.))
        .mx(z(4.))
        .bg(Hsla::from(theme(cx).palette.gray.solid(6)))
}

/// A toolbar button with an icon and an arrow, for a menu.
pub fn menu_button(
    id: impl Into<ElementId>,
    glyph: char,
    name: &'static str,
    cx: &App,
) -> Stateful<Div> {
    toolbar_frame(id, name, cx)
        .h(z(28.))
        .w(z(40.))
        .tooltip(tooltip(name))
        .child(icon(glyph).text_size(z(17.)))
        .child(icon(icons::ARROW_DROP_DOWN).text_size(z(17.)).mx(z(-3.)))
}

/// A button without its padding, for what is not text.
fn toolbar_frame(id: impl Into<ElementId>, name: &'static str, cx: &App) -> Stateful<Div> {
    button_frame(id, &name.into(), ButtonKind::Plain, cx)
        .min_w(px(0.))
        .px(px(0.))
        .gap(px(0.))
}

/// The same with an image. The image cannot change its color on hover.
pub fn image_button(
    id: impl Into<ElementId>,
    path: &'static str,
    name: &'static str,
    size: f32,
    cx: &App,
) -> Stateful<Div> {
    icon_frame(id, name, size, cx).child(image_icon(path, size, theme(cx).btn_icon_fg))
}

/// The frame of an icon button, for any icon.
pub fn icon_frame(
    id: impl Into<ElementId>,
    name: &'static str,
    size: f32,
    cx: &App,
) -> Stateful<Div> {
    bare_icon_frame(id, name, size, cx).tooltip(tooltip(name))
}

fn bare_icon_frame(
    id: impl Into<ElementId>,
    name: &'static str,
    size: f32,
    cx: &App,
) -> Stateful<Div> {
    let theme = theme(cx);
    let hover = Hsla::from(theme.btn_icon_fg_hover);
    let hover_bg = Hsla::from(theme.palette.gray.alpha(4));
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(name)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(z(size + 6.))
        .rounded(z(4.))
        .cursor_pointer()
        .text_color(Hsla::from(theme.btn_icon_fg))
        .hover(move |style| style.text_color(hover).bg(hover_bg))
}

pub fn tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}

pub fn checkbox(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = theme(cx);
    let label = label.into();
    let (bg, border) = match checked {
        true => (theme.checkbox_checked_bg, theme.checkbox_checked_bg),
        false => (theme.checkbox_bg, theme.checkbox_border),
    };
    div()
        .id(id)
        .role(Role::CheckBox)
        .aria_label(label.clone())
        .aria_toggled(checked.into())
        .flex()
        .items_center()
        .gap(z(8.))
        .text_size(z(13.))
        .cursor_pointer()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(z(16.))
                .rounded(z(3.))
                .border_1()
                .border_color(Hsla::from(border))
                .bg(Hsla::from(bg))
                .text_color(Hsla::from(theme.checkbox_checked_fg))
                .when(checked, |this| {
                    this.child(icon(icons::CHECK).text_size(z(14.)))
                }),
        )
        .child(label)
}

pub fn switch(id: impl Into<ElementId>, label: &'static str, on: bool, cx: &App) -> Stateful<Div> {
    let theme = theme(cx);
    let track = match on {
        true => theme.palette.primary.solid(9),
        false => theme.palette.gray.solid(7),
    };
    div()
        .id(id)
        .role(Role::Switch)
        .aria_label(label)
        .aria_toggled(on.into())
        .flex()
        .flex_none()
        .items_center()
        .w(z(30.))
        .h(z(18.))
        .p(z(2.))
        .rounded_full()
        .cursor_pointer()
        .bg(Hsla::from(track))
        .when(on, |this| this.justify_end())
        .child(div().size(z(14.)).rounded_full().bg(white()))
}

/// The frame shared by fields, selects and file pickers.
pub fn field_frame(focused: bool, cx: &App) -> Div {
    let theme = theme(cx);
    let border = match focused {
        true => theme.input_border_focus,
        false => theme.input_border,
    };
    div()
        .flex()
        .items_center()
        .w_full()
        .h(z(28.))
        .rounded(z(6.))
        .border_1()
        .border_color(Hsla::from(border))
        .bg(Hsla::from(theme.input_bg))
        .text_color(Hsla::from(theme.input_fg))
        .text_size(r(0.9))
}

/// A line of text the user can edit. `end` goes inside, at the right.
pub fn text_field(
    id: impl Into<ElementId>,
    state: &Entity<InputState>,
    end: Option<AnyElement>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let focused = state.read(cx).focus_handle(cx).is_focused(window);
    field_frame(focused, cx)
        .id(id)
        .child(bare_input(state))
        .children(end)
        .seen()
}

/// A line of text with buttons that belong to it, at the right.
pub fn field_with_buttons(
    id: impl Into<ElementId>,
    state: &Entity<InputState>,
    buttons: Vec<Stateful<Div>>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let focused = state.read(cx).focus_handle(cx).is_focused(window);
    let last = buttons.len().saturating_sub(1);
    let line = Hsla::from(theme(cx).palette.gray.alpha(4));
    let buttons = buttons.into_iter().enumerate().map(|(index, button)| {
        button
            .min_w(px(0.))
            .rounded_none()
            .when(index == last, |this| this.rounded_r(z(6.)))
            .when(index > 0, |this| this.border_l_1().border_color(line))
            .seen()
    });
    let field = field_frame(focused, cx)
        .id(id)
        .rounded_r_none()
        .child(bare_input(state))
        .seen();
    div()
        .flex()
        .w_full()
        .child(div().flex_1().min_w(px(0.)).child(field))
        .children(buttons.collect::<Vec<_>>())
        .into_any_element()
}

/// The input without a frame.
pub fn bare_input(state: &Entity<InputState>) -> Input {
    Input::new(state)
        .appearance(false)
        .bordered(false)
        .focus_bordered(false)
        .flex_1()
        .px(r(0.75))
        .text_size(r(0.9))
}

/// A field with the name above it.
pub fn labeled(label: &'static str, field: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .pt(r(0.4))
        .mb(r(0.2))
        .child(div().px(r(0.2)).mb(z(4.)).text_size(r(0.9)).child(label))
        .child(field)
}

pub fn badge(text: impl Into<SharedString>, cx: &App) -> Div {
    let theme = theme(cx);
    div()
        .flex_none()
        .px(r(0.35))
        .rounded(r(1.))
        .text_size(r(0.75))
        .bg(Hsla::from(theme.badge_flat_bg))
        .text_color(Hsla::from(theme.badge_flat_fg))
        .child(text.into())
}

/// A number on a primary button.
pub fn primary_badge(text: impl Into<SharedString>, cx: &App) -> Div {
    let color = Hsla::from(theme(cx).btn_primary_fg);
    badge(text, cx).bg(color.opacity(0.25)).text_color(color)
}

pub fn kbd(text: impl Into<SharedString>, cx: &App) -> Div {
    let theme = theme(cx);
    div()
        .flex_none()
        .px(r(0.35))
        .rounded(z(4.))
        .border_1()
        .border_color(Hsla::from(theme.kbd_border))
        .bg(Hsla::from(theme.kbd_bg))
        .text_color(Hsla::from(theme.kbd_fg))
        .text_size(r(0.85))
        .child(text.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Info,
    Success,
    Warning,
    Danger,
}

impl Tone {
    pub fn color(self, theme: &Theme) -> Color {
        let palette = &theme.palette;
        match self {
            Self::Plain => theme.alert_fg,
            Self::Info => palette.blue.solid(11),
            Self::Success => palette.green.solid(11),
            Self::Warning => palette.orange.solid(11),
            Self::Danger => palette.red.solid(11),
        }
    }
}

/// A box with a note. The icon is optional.
pub fn alert(tone: Tone, glyph: Option<char>, body: impl IntoElement, cx: &App) -> Div {
    let theme = theme(cx);
    div()
        .flex()
        .items_center()
        .w_full()
        .my(r(0.4))
        .px(r(1.))
        .py(r(0.75))
        .rounded(z(6.))
        .bg(Hsla::from(theme.alert_bg))
        .text_color(Hsla::from(tone.color(theme)))
        .text_size(r(0.85))
        .children(glyph.map(|glyph| outlined_icon(glyph).text_size(z(18.)).mr(r(1.))))
        .child(div().flex_1().min_w(px(0.)).child(body))
}

/// What went wrong, above the thing it is about.
pub fn error_box(id: impl Into<ElementId>, error: impl Into<SharedString>, cx: &App) -> AnyElement {
    let error = error.into();
    div()
        .id(id)
        .role(Role::Alert)
        .aria_label(error.clone())
        .flex_none()
        .child(alert(Tone::Danger, Some(icons::ERROR_OUTLINE), error, cx))
        .seen()
}

/// The color a connection is marked with, by its stored name. `default` has none.
pub fn label_color(name: &str, theme: &Theme) -> Option<Color> {
    let palette = &theme.palette;
    let scale = match name {
        "red" => &palette.red,
        "orange" => &palette.orange,
        "yellow" => &palette.yellow,
        "green" => &palette.green,
        "blue" => &palette.blue,
        "purple" => &palette.purple,
        "pink" => &palette.pink,
        _ => return None,
    };
    Some(scale.solid(9))
}

/// The stored names of the colors a connection can have, in order.
pub const LABEL_COLORS: [&str; 8] = [
    "default", "red", "orange", "yellow", "green", "blue", "purple", "pink",
];

/// One of a row of pills, such as the parts of a table's structure.
pub fn pill(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = theme(cx);
    let label = label.into();
    let hover = Hsla::from(theme.nav_pill_fg_hover);
    let (fg, line) = match active {
        true => (theme.nav_pill_active_fg, theme.nav_pill_active_line.into()),
        false => (theme.nav_pill_fg, transparent_black()),
    };
    div()
        .id(id)
        .role(Role::Tab)
        .aria_label(label.clone())
        .aria_selected(active)
        .flex()
        .flex_none()
        .items_center()
        .gap(r(0.3))
        .h_full()
        .px(r(0.8))
        .text_size(r(0.9))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .text_color(Hsla::from(fg))
        .border_b_2()
        .border_color(line)
        .hover(move |style| style.text_color(hover))
        .child(label)
}

/// How far something is, from 0 to 1. Without a number it shows that work is
/// going on.
pub fn progress_bar(id: impl Into<ElementId>, part: Option<f32>, cx: &App) -> AnyElement {
    let theme = theme(cx);
    let fill = div()
        .absolute()
        .top_0()
        .h_full()
        .rounded(z(2.))
        .bg(Hsla::from(theme.palette.primary.solid(9)));
    let fill = match part {
        Some(part) => fill
            .left_0()
            .w(relative(part.clamp(0., 1.)))
            .into_any_element(),
        None => fill
            .w(relative(0.3))
            .with_animation(
                "going-on",
                Animation::new(std::time::Duration::from_millis(1400)).repeat(),
                |fill, delta| fill.left(relative(delta * 1.3 - 0.3)),
            )
            .into_any_element(),
    };
    div()
        .id(id)
        .role(Role::ProgressIndicator)
        .relative()
        .flex_none()
        .w_full()
        .h(z(4.))
        .rounded(z(2.))
        .overflow_hidden()
        .bg(Hsla::from(theme.palette.gray.alpha(4)))
        .child(fill)
        .seen()
}

/// A box around things that belong together, with a title.
pub fn card(title: impl Into<SharedString>, cx: &App) -> Div {
    let theme = theme(cx);
    div()
        .flex()
        .flex_col()
        .w_full()
        .p(r(1.2))
        .gap(r(0.4))
        .rounded(z(8.))
        .bg(Hsla::from(theme.connection_form_card_bg))
        .child(
            div()
                .text_size(r(1.05))
                .font_weight(FontWeight::MEDIUM)
                .child(title.into()),
        )
}
