//! Sizes shared between screens, from the Electron app's SCSS.

use gpui_kit::{Pixels, px};

/// Also the SCSS `rem`.
pub const FONT_SIZE: Pixels = px(14.);

/// Converts an SCSS `rem` size.
pub const fn rem(value: f32) -> Pixels {
    px(value * 14.)
}

pub const TITLEBAR_HEIGHT: Pixels = px(40.);
/// Space for the window buttons on macOS.
pub const TITLEBAR_MAC_INSET: Pixels = px(80.);
pub const TAB_HEIGHT: Pixels = rem(2.4);
pub const STATUSBAR_HEIGHT: Pixels = rem(2.1);

pub const GUTTER_WIDTH: Pixels = rem(0.8);
pub const GUTTER_HEIGHT: Pixels = rem(0.4);

pub const SIDEBAR_WIDTH: Pixels = px(240.);
pub const TREE_ROW_HEIGHT: Pixels = rem(1.8);

pub const INPUT_HEIGHT: Pixels = px(26.);
pub const INPUT_FONT_SIZE: Pixels = rem(0.95);

pub const GRID_ROW_HEIGHT: Pixels = px(30.);
pub const GRID_HEADER_HEIGHT: Pixels = px(32.);
pub const GRID_ROW_NUMBER_WIDTH: Pixels = px(38.);
pub const GRID_CELL_PADDING: Pixels = rem(0.8);
pub const GRID_FONT_SIZE: Pixels = px(12.);
pub const GRID_HEADER_FONT_SIZE: Pixels = px(10.8);

pub const RADIUS_SMALL: Pixels = px(4.);
pub const RADIUS_CHECKBOX: Pixels = px(5.);
pub const RADIUS_MENU: Pixels = px(6.);
pub const RADIUS_PANEL: Pixels = px(8.);
