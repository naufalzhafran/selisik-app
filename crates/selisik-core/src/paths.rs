use crate::{IoContext, Result};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Overrides the data folder, for development and tests.
pub const DATA_DIR_VARIABLE: &str = "SELISIK_DATA_DIR";

/// Where this app keeps its files. Separate from the Electron app's folder, so
/// both can be used until the switch.
pub fn data_dir() -> Option<PathBuf> {
    match env::var_os(DATA_DIR_VARIABLE) {
        Some(dir) => Some(dir.into()),
        None => Some(app_data()?.join("Selisik Native")),
    }
}

/// The Electron app's folder, which holds `app.db` and `.key`.
pub fn electron_data_dir() -> Option<PathBuf> {
    Some(app_data()?.join("Selisik"))
}

/// Settings an administrator applies to every user of the computer.
pub fn system_config_file() -> Option<PathBuf> {
    let dir = if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/selisik")
    } else if cfg!(windows) {
        PathBuf::from(env::var_os("ProgramData")?).join("selisik")
    } else {
        PathBuf::from("/etc/selisik")
    };
    Some(dir.join("system.config.ini"))
}

fn app_data() -> Option<PathBuf> {
    if cfg!(windows) {
        return env::var_os("APPDATA").map(Into::into);
    }
    let home = env::home_dir()?;
    if cfg!(target_os = "macos") {
        return Some(home.join("Library/Application Support"));
    }
    match env::var_os("XDG_CONFIG_HOME") {
        Some(dir) if !dir.is_empty() => Some(dir.into()),
        _ => Some(home.join(".config")),
    }
}

/// Creates a folder that only the current user can open. On Windows, folders in
/// the user's profile already are.
pub fn create_private_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).at(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).at(dir)?;
    }
    Ok(())
}
