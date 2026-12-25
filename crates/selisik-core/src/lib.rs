//! Settings and saved data for Selisik. Nothing here depends on the UI.

pub mod config;
pub mod connection;
pub mod connection_files;
pub mod crypto;
pub mod database;
mod error;
pub mod import;
pub mod keybindings;
pub mod library;
pub mod logging;
pub mod paths;
pub mod pin;
pub mod query;
pub mod settings;
pub mod tab;
pub mod url;

pub use error::{Error, IoContext, Result};
