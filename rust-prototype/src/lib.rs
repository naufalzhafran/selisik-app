//! Phase 1 prototype: is GPUI good enough for Selisik's grid, editor and look?
extern crate gpui_kit as gpui;
pub mod data;
pub mod editor;
pub mod grid;
pub mod highlight;
mod palette;
pub mod screen;
pub mod theme;
pub mod vim;

pub fn init(cx: &mut gpui_kit::App) {
    gpui_kit::init(cx);
    theme::apply(cx);
}
