//! The Selisik app: its windows, screens and menus.

mod actions;
mod alter;
mod appearance;
mod backup;
mod batch;
mod builder;
mod cell;
mod complete;
mod connections;
mod copy;
mod diagram;
mod editor;
mod export;
mod exporting;
mod fields;
mod filter;
mod form;
mod formatter;
mod grid;
mod highlight;
mod home;
mod import;
mod import_connections;
mod importing;
mod layout;
mod lock;
mod overlay;
mod picture;
mod queries;
mod query;
mod quick_search;
mod results;
mod saving;
mod session;
mod sheet;
mod shell;
mod shortcuts;
mod start;
mod state;
mod structure;
mod table;
mod tabs;
mod text;
mod tools;
mod tree;
mod value_editor;
mod versions;
mod viewer;
mod vim;
mod workspace;

pub use actions::*;
pub use start::open_targets;
pub use state::State;
pub use workspace::Workspace;
pub(crate) use workspace::toggle_sidebar;

use gpui_kit::*;
use selisik_core::settings::{Appearance as Mode, WindowPosition};
use selisik_ui::ThemeId;

/// Prepares the app. Call once, before opening a window.
pub fn init(state: State, cx: &mut App) -> Result<()> {
    gpui_kit::init(cx);
    selisik_ui::init(cx)?;
    selisik_ui::set_zoom(state.settings().zoom_level, cx);
    cx.set_global(state);
    apply_theme(cx.window_appearance(), cx);
    actions::init(cx);
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    Ok(())
}

/// Uses the theme from the settings, which may follow the system.
pub(crate) fn apply_theme(system: WindowAppearance, cx: &mut App) {
    let settings = State::get(cx).settings();
    let dark = match settings.appearance {
        Mode::Light => false,
        Mode::Dark => true,
        Mode::Auto => matches!(
            system,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
    };
    selisik_ui::set_theme(ThemeId::from_id(&settings.theme_id), dark, cx);
}

pub fn window_options(cx: &App) -> WindowOptions {
    let settings = State::get(cx).settings();
    let WindowPosition {
        width,
        height,
        x,
        y,
    } = settings.window_position;
    let window_size = size(px(width as f32), px(height as f32));
    // Not where a display was that is no longer connected.
    let place = x.zip(y).map(|(x, y)| Bounds {
        origin: point(px(x as f32), px(y as f32)),
        size: window_size,
    });
    let on_screen = |place: &Bounds<Pixels>| {
        let displays = cx.displays();
        displays
            .iter()
            .any(|display| display.bounds().contains(&place.center()))
    };
    let bounds = place
        .filter(on_screen)
        .unwrap_or_else(|| Bounds::centered(None, window_size, cx));
    WindowOptions {
        window_bounds: Some(match settings.window_maximized {
            true => WindowBounds::Maximized(bounds),
            false => WindowBounds::Windowed(bounds),
        }),
        window_min_size: Some(size(px(800.), px(600.))),
        titlebar: Some(TitlebarOptions {
            title: Some("Selisik".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(14.), px(13.))),
        }),
        app_id: Some("selisik".into()),
        // Linux: the app draws its own title bar.
        window_decorations: Some(WindowDecorations::Client),
        ..Default::default()
    }
}

pub fn open_window(cx: &mut App) -> Task<Result<(AnyWindowHandle, Entity<Workspace>)>> {
    gpui_kit::open_window(window_options(cx), cx, |window, cx| {
        cx.new(|cx| Workspace::new(window, cx))
    })
}
