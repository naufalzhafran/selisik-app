//! Default theme, dark. Sizes come from the SCSS, where 1rem is 14px.
use crate::palette::dark as p;
use gpui_kit::component::{Theme, ThemeMode, highlighter::HighlightTheme};
use gpui_kit::{App, Hsla, Pixels, px, rgba};
use std::sync::Arc;

pub fn c(v: u32) -> Hsla {
    rgba(v).into()
}
pub fn rem(v: f32) -> Pixels {
    px(v * 14.)
}
pub const ICONS: &str = "Material Icons";

pub fn apply(cx: &mut App) {
    cx.text_system()
        .add_fonts(vec![include_bytes!("../assets/MaterialIcons.ttf").as_slice().into()])
        .expect("icon font");
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |t| {
        t.font_size = px(14.);
        t.mono_font_size = px(13.);
        t.radius = px(4.);
        t.focus_ring = false;
        let k = &mut t.colors;
        k.background = c(p::BACKGROUND);
        k.foreground = c(p::GRAY_11);
        k.border = c(p::GRAY_6);
        k.input = c(p::GRAY_A6);
        k.caret = c(p::GRAY_12);
        k.selection = c(p::PRIMARY_A4);
        k.muted_foreground = c(p::GRAY_10);
        k.popover = c(p::GRAY_2);
        k.popover_foreground = c(p::GRAY_11);
        k.accent = c(p::GRAY_A3);
        k.accent_foreground = c(p::GRAY_12);
        k.primary = c(p::PRIMARY_9);
        k.primary_foreground = c(p::PRIMARY_CONTRAST);
        k.table = c(p::BACKGROUND);
        k.table_head = c(p::BACKGROUND);
        k.table_head_foreground = c(p::GRAY_12);
        k.table_even = c(p::BACKGROUND);
        k.table_hover = c(0);
        k.table_row_border = c(p::GRAY_6);
        k.scrollbar = c(0);
        k.scrollbar_thumb = c(p::GRAY_A5);

        let mut h = HighlightTheme::default_dark().as_ref().clone();
        let mut syntax = serde_json::Map::new();
        for (names, color) in [
            (&["keyword"][..], p::SYNTAX_KEYWORD),
            (&["string"], p::SYNTAX_STRING),
            (&["number", "constant", "boolean"], p::SYNTAX_CONSTANT),
            (&["variable", "property", "function", "type"], p::GRAY_12),
            (&["operator", "punctuation", "punctuation.bracket", "punctuation.delimiter"], p::GRAY_12),
            (&["comment"], p::SYNTAX_DECORATOR),
        ] {
            for n in names {
                syntax.insert(n.to_string(), serde_json::json!({"color": format!("#{color:08x}")}));
            }
        }
        h.style.syntax = serde_json::from_value(syntax.into()).expect("syntax colors");
        h.style.editor_background = Some(c(p::BACKGROUND));
        h.style.editor_foreground = Some(c(p::GRAY_12));
        h.style.editor_active_line = Some(c(p::GRAY_A3));
        h.style.editor_line_number = Some(c(p::GRAY_A5));
        h.style.editor_active_line_number = Some(c(p::GRAY_12));
        t.highlight_theme = Arc::new(h);
    });
}
