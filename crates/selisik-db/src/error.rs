pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Write action(s) not allowed in Read-Only Mode.")]
    ReadOnly,
    #[error("The query was canceled")]
    Canceled,
    #[error("Not supported by this database")]
    NotSupported,
    #[error(
        "You have reserved the max connections available for manual transactions. \
         Stop one of your active transactions to start a new one."
    )]
    MaxReserved,
    #[error("This tab already has a transaction connection")]
    AlreadyReserved,
    #[error("This tab has no transaction connection. The transaction may have timed out")]
    NotReserved,
    /// The connection could not be opened.
    #[error("Database Connection Error: {0}")]
    Connect(String),
    /// The database refused a statement.
    #[error("{message}")]
    Database {
        message: String,
        code: Option<String>,
        /// Where the problem is in the statement, in characters from 1.
        position: Option<u32>,
    },
    #[error("{0}")]
    Other(String),
}

impl Error {
    pub(crate) fn other(message: impl Into<String>) -> Self {
        Self::Other(message.into())
    }

    pub(crate) fn connect(error: impl std::fmt::Display) -> Self {
        Self::Connect(error.to_string())
    }
}

/// With the messages of what caused it, because the outer one says little.
pub(crate) fn full_message(error: &dyn std::error::Error) -> String {
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(error) = source {
        let text = error.to_string();
        if !message.contains(&text) {
            message = format!("{message}: {text}");
        }
        source = error.source();
    }
    message
}
