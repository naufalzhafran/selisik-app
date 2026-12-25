use crate::start::{self, FirstStart};
use gpui_kit::{App, Global};
use selisik_core::config::Config;
use selisik_core::database::Database;
use selisik_core::settings::Settings;
use selisik_core::{IoContext as _, Result};
use selisik_core::{logging, paths};
use std::future::Future;
use std::path::PathBuf;
use tokio::runtime::Runtime;

/// What all windows share.
pub struct State {
    pub database: Database,
    pub config: Config,
    pub data_dir: PathBuf,
    settings: Settings,
    /// The database drivers run here, not on the UI's thread.
    runtime: Runtime,
    first_start: Option<FirstStart>,
}

impl Global for State {}

/// Changes when connections or folders do, so that every window reloads them.
#[derive(Default)]
pub(crate) struct LibraryVersion(pub u64);

impl Global for LibraryVersion {}

impl State {
    /// Reads the settings and saved data, and starts the log.
    /// The first time, it copies the data of the Electron app from `old_dir`.
    pub fn load(data_dir: PathBuf, old_dir: Option<PathBuf>) -> Result<Self> {
        paths::create_private_dir(&data_dir)?;
        logging::start(&data_dir)?;
        let first_start = start::fill(&data_dir, old_dir.as_deref());
        let state = Self::open(data_dir, paths::system_config_file())?;
        Ok(Self {
            first_start,
            ..state
        })
    }

    pub(crate) fn take_first_start(cx: &mut App) -> Option<FirstStart> {
        cx.global_mut::<Self>().first_start.take()
    }

    /// The same without a log, and with a chosen system configuration.
    pub fn open(data_dir: PathBuf, system_config: Option<PathBuf>) -> Result<Self> {
        let config = Config::load(&data_dir, system_config.as_deref())?;
        let database = Database::open(&data_dir)?;
        let settings = database.settings()?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .at(&data_dir)?;
        Ok(Self {
            database,
            config,
            data_dir,
            settings,
            runtime,
            first_start: None,
        })
    }

    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Changes and saves settings. All windows are drawn again.
    pub fn update_settings(cx: &mut App, change: impl FnOnce(&mut Settings)) {
        Self::change_settings(cx, change);
        Self::save_settings(cx);
        // The theme may have changed.
        crate::apply_theme(cx.window_appearance(), cx);
    }

    /// The same without saving, for changes that come many times a second.
    pub(crate) fn change_settings(cx: &mut App, change: impl FnOnce(&mut Settings)) {
        change(&mut cx.global_mut::<Self>().settings);
        cx.refresh_windows();
    }

    pub(crate) fn save_settings(cx: &App) {
        let state = Self::get(cx);
        let settings = state.settings.clone();
        if let Err(error) = state.database.update_settings(|saved| *saved = settings) {
            tracing::error!("Settings could not be saved: {error}");
        }
    }

    /// Runs database work in the background and waits for it without blocking.
    pub(crate) fn run<T: Send + 'static, F: Future<Output = T> + Send + 'static>(
        cx: &App,
        work: F,
    ) -> impl Future<Output = Option<T>> + use<T, F> {
        let task = Self::get(cx).runtime.spawn(work);
        async move {
            let result = task.await;
            if let Err(error) = &result {
                tracing::error!("Background work failed: {error}");
            }
            result.ok()
        }
    }

    pub(crate) fn library_changed(cx: &mut App) {
        cx.default_global::<LibraryVersion>().0 += 1;
    }
}
