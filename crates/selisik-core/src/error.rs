use std::path::{Path, PathBuf};

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("Selisik database: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("Invalid data: {0}")]
    Json(#[from] serde_json::Error),
    #[error("The value cannot be decrypted with this key")]
    Decrypt,
    #[error("The encryption key in {0} is not valid")]
    InvalidKey(PathBuf),
    #[error("The database was created by a newer version of Selisik")]
    NewerDatabase,
    #[error("No previous Selisik data in {0}")]
    NothingToImport(PathBuf),
    #[error("{0} already exists. Importing never replaces existing data")]
    ImportTargetExists(PathBuf),
    #[error(
        "The previous data cannot be read: {0}. \
         Open the previous Selisik once so it updates its data, close it, then import again"
    )]
    UnreadableImport(String),
    #[error("The import is incomplete: {0}")]
    IncompleteImport(String),
}

/// Adds the file path to an I/O error.
pub trait IoContext<T> {
    fn at(self, path: &Path) -> Result<T>;
}

impl<T> IoContext<T> for std::io::Result<T> {
    fn at(self, path: &Path) -> Result<T> {
        self.map_err(|source| Error::Io {
            path: path.into(),
            source,
        })
    }
}
