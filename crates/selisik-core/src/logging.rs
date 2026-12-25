use crate::{IoContext, Result, paths};
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tracing::level_filters::LevelFilter;

/// `off`, `error`, `warn`, `info` (default), `debug` or `trace`.
pub const LEVEL_VARIABLE: &str = "SELISIK_LOG";
const MAX_BYTES: u64 = 5 * 1024 * 1024;

/// Starts logging to `logs/selisik.log`, and returns that path. A log over 5 MB
/// becomes `selisik.old.log` at the next start.
///
/// Never log passwords, query text or row values.
pub fn start(data_dir: &Path) -> Result<PathBuf> {
    let dir = data_dir.join("logs");
    paths::create_private_dir(&dir)?;
    let path = dir.join("selisik.log");
    if fs::metadata(&path).is_ok_and(|file| file.len() > MAX_BYTES) {
        fs::rename(&path, dir.join("selisik.old.log")).at(&path)?;
    }
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .at(&path)?;
    let level = std::env::var(LEVEL_VARIABLE)
        .ok()
        .and_then(|level| level.parse().ok())
        .unwrap_or(LevelFilter::INFO);
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(level)
        .with_ansi(false)
        .with_writer(Mutex::new(file))
        .finish();
    // Fails only when logging has already started.
    if tracing::subscriber::set_global_default(subscriber).is_ok() {
        std::panic::set_hook(Box::new({
            let default = std::panic::take_hook();
            move |panic| {
                let location = panic.location().map(ToString::to_string);
                tracing::error!("Panic at {}", location.unwrap_or_default());
                default(panic);
            }
        }));
        tracing::info!("Selisik {} started", env!("CARGO_PKG_VERSION"));
    }
    Ok(path)
}
