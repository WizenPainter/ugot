//! What every part of Ugot shares: the mail model and the encrypted local
//! store. No networking and no UI here, so the Mac app, the iPhone app and the
//! MCP server all read and change mail the same way.

extern crate self as ugot_core;
#[macro_use]
extern crate ugot_say;

pub mod actions;
pub mod calendar;
pub mod classify;
pub mod copies;
mod daily;
pub mod colors;
pub mod format;
pub mod groups;
pub mod folders;
pub mod health;
pub mod lang;
pub mod later;
pub mod people;
mod remote;
mod script;
pub mod search;
pub mod secrets;
pub mod store;
mod threads;
pub use threads::alike;
pub mod types;
mod untold;
pub mod when;
pub mod who;
pub mod zones;
mod zero;

pub use daily::Blocked;
pub use groups::{accounts_called, Group, Item, Spot};
pub use folders::{FolderChange, UserFolder};
pub use later::Reminder;
pub use people::{Person, PersonFile};
pub use secrets::{KeychainSecrets, MemorySecrets, SecretStore};
pub use store::Store;
pub use types::*;
pub use untold::Untold;
pub use zero::{Keep, Newsletter, Sender};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("stored data is damaged: {0}")]
    Json(#[from] serde_json::Error),
    #[cfg_attr(target_vendor = "apple", error("could not use the keychain: {0}"))]
    #[cfg_attr(not(target_vendor = "apple"), error("{0}"))]
    Secret(String),
    #[error("{0}")]
    Invalid(String),
    /// The database is as it was, because no copy of it could be made first. Says why.
    #[error("{0}")]
    NoCopy(String),
}
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Milliseconds since 1970, the only time format in the store.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}
