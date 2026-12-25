use gpui_kit::*;
use selisik_prototype::screen::{Screen, Tab};

/// `selisik-prototype [table|query] [--vim]`. Opens a window.
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let tab = if args.iter().any(|a| a == "query") { Tab::Query } else { Tab::Table };
    let vim = args.iter().any(|a| a == "--vim");
    platform::application().with_assets(assets::Assets).run(move |cx| {
        selisik_prototype::init(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(800.)), cx)),
            titlebar: Some(TitlebarOptions {
                appears_transparent: true,
                traffic_light_position: Some(point(px(14.), px(13.))),
                ..Default::default()
            }),
            ..Default::default()
        };
        open_window(options, cx, move |window, cx| {
            cx.new(|cx| Screen::new(tab, 50_000, vim, window, cx))
        })
        .detach();
        cx.activate(true);
    });
}
