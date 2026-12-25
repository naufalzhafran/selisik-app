// No console window on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gpui_kit::platform;
use selisik_app::State;
use selisik_core::paths;

fn main() {
    let Some(data_dir) = paths::data_dir() else {
        eprintln!("Selisik cannot start: there is no home folder");
        std::process::exit(1);
    };
    // A chosen data folder is for tests and development.
    let old_dir = match std::env::var_os(paths::DATA_DIR_VARIABLE) {
        Some(_) => None,
        None => paths::electron_data_dir(),
    };
    let state = match State::load(data_dir, old_dir) {
        Ok(state) => state,
        Err(error) => {
            eprintln!("Selisik cannot start: {error}");
            std::process::exit(1);
        }
    };
    // macOS adds `-psn_…` and `-Apple…` flags of its own.
    let args = std::env::args().skip(1);
    let targets: Vec<_> = args.filter(|arg| !arg.starts_with('-')).collect();
    let (send, mut opened) = tokio::sync::mpsc::unbounded_channel();
    let app = platform::application().with_assets(selisik_ui::Assets);
    app.on_open_urls(move |urls| {
        send.send(urls).ok();
    });
    app.run(move |cx| {
        if let Err(error) = selisik_app::init(state, cx) {
            tracing::error!("Selisik cannot start: {error}");
            cx.quit();
            return;
        }
        let window = selisik_app::open_window(cx);
        cx.spawn(async move |cx| {
            if let Err(error) = window.await {
                tracing::error!("The window could not be opened: {error}");
            }
            cx.update(|cx| selisik_app::open_targets(targets, cx));
            while let Some(urls) = opened.recv().await {
                cx.update(|cx| selisik_app::open_targets(urls, cx));
            }
        })
        .detach();
        cx.activate(true);
    });
}
