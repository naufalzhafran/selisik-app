//! Selisik's look: themes, sizes, fonts, icons and controls.

mod assets;
pub mod controls;
pub mod icons;
pub mod metrics;
pub mod theme;

pub use assets::{Assets, icon_fonts};
pub use theme::{Color, Palette, Scale, Theme, ThemeId};

use gpui_kit::component::{Theme as Controls, ThemeMode};
use gpui_kit::{App, Global, Result, px};

/// The theme in use. Read it with [`theme()`].
struct CurrentTheme(&'static Theme);

impl Global for CurrentTheme {}

/// How much larger than designed everything is.
struct Zoom(f32);

impl Global for Zoom {}

/// Loads the icon fonts and the default theme. Call once, at startup, in an
/// application that uses [`Assets`].
pub fn init(cx: &mut App) -> Result<()> {
    cx.text_system().add_fonts(assets::icon_fonts())?;
    set_theme(ThemeId::Default, false, cx);
    Ok(())
}

pub fn theme(cx: &App) -> &'static Theme {
    cx.global::<CurrentTheme>().0
}

/// Changes the size of the whole app. Each level is 20% larger, as in Electron.
pub fn set_zoom(level: f64, cx: &mut App) {
    cx.set_global(Zoom(1.2_f64.powf(level) as f32));
    apply_zoom(cx);
    cx.refresh_windows();
}

fn apply_zoom(cx: &mut App) {
    let zoom = cx.try_global::<Zoom>().map_or(1., |zoom| zoom.0);
    Controls::update(cx, |controls| {
        controls.font_size = metrics::FONT_SIZE * zoom
    });
}

/// Changes the theme of the whole app, including the toolkit's own controls.
pub fn set_theme(id: ThemeId, dark: bool, cx: &mut App) {
    let theme = id.theme(dark);
    cx.set_global(CurrentTheme(theme));
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Controls::change(mode, None, cx);
    Controls::update(cx, |controls| {
        controls.mono_font_size = px(13.);
        controls.radius = metrics::RADIUS_SMALL;
        controls.focus_ring = false;
        let colors = &mut controls.colors;
        let gray = &theme.palette.gray;
        for (to, from) in [
            (&mut colors.background, theme.background),
            (&mut colors.foreground, theme.app_fg),
            (&mut colors.border, gray.solid(6)),
            (&mut colors.input, theme.input_border),
            (&mut colors.caret, theme.editor_cursor_bg),
            (&mut colors.selection, theme.selection_bg),
            (&mut colors.muted_foreground, gray.solid(8)),
            (&mut colors.popover, theme.menu_bg),
            (&mut colors.popover_foreground, theme.menu_fg),
            (&mut colors.accent, theme.menu_bg_hover),
            (&mut colors.accent_foreground, gray.solid(12)),
            (&mut colors.primary, theme.btn_primary_bg),
            (&mut colors.primary_foreground, theme.btn_primary_fg),
            (&mut colors.table, theme.table_bg),
            (&mut colors.table_head, theme.table_bg),
            (&mut colors.table_head_foreground, gray.solid(12)),
            (&mut colors.table_even, theme.table_bg),
            (&mut colors.table_hover, Color::TRANSPARENT),
            (&mut colors.table_row_border, gray.solid(6)),
            (&mut colors.scrollbar, theme.scrollbar_track),
            (&mut colors.scrollbar_thumb, theme.scrollbar_thumb),
        ] {
            *to = from.into();
        }
        let mut highlight = (*controls.highlight_theme).clone();
        let style = &mut highlight.style;
        style.editor_background = Some(theme.editor_bg.into());
        style.editor_foreground = Some(theme.editor_fg.into());
        style.editor_active_line = Some(theme.editor_activeline_bg.into());
        style.editor_line_number = Some(theme.editor_linenumber_fg.into());
        style.editor_active_line_number = Some(theme.editor_linenumber_active_fg.into());
        style.editor_gutter_background = Some(theme.editor_gutter_bg.into());
        controls.highlight_theme = std::sync::Arc::new(highlight);
    });
    apply_zoom(cx);
}
