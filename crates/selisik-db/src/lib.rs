//! Database drivers for Selisik. Nothing here depends on the UI.
//!
//! [`connect`] opens a saved connection and returns a [`Driver`].

mod driver;
pub mod edit;
mod error;
pub mod format;
mod mysql;
mod postgres;
mod redis;
mod reserved;
pub mod sql;
mod sqlite;
pub mod statement;
mod stream;
mod text;
mod tls;
mod types;
mod value;
pub mod words;

pub use driver::{Batch, Driver, Limits, QueryOptions, TabId, connect};
pub use error::{Error, Result};
pub use stream::RowStream;
pub use tokio_util::sync::CancellationToken;
pub use types::*;
pub use value::Value;
