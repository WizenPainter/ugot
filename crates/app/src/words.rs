//! What things are called on this system. Text for people says these, so that nobody on Windows reads about a Finder.

#[cfg(target_os = "macos")]
macro_rules! here { () => { "this Mac" } }
#[cfg(not(target_os = "macos"))]
macro_rules! here { () => { "this computer" } }
#[cfg(target_os = "macos")]
macro_rules! system { () => { "macOS" } }
#[cfg(windows)]
macro_rules! system { () => { "Windows" } }
#[cfg(not(any(target_os = "macos", windows)))]
macro_rules! system { () => { "the system" } }
#[cfg(target_os = "macos")]
macro_rules! your_keyring { () => { "your Keychain" } }
#[cfg(windows)]
macro_rules! your_keyring { () => { "Windows Credential Manager" } }
#[cfg(not(any(target_os = "macos", windows)))]
macro_rules! your_keyring { () => { "your keyring" } }
pub(crate) use {here, system, your_keyring};

pub const HERE: &str = here!();
/// At the beginning of a sentence.
pub const HERE_BIG: &str = if cfg!(target_os = "macos") { "This Mac" } else { "This computer" };
pub const REVEAL: &str = if cfg!(target_os = "macos") { "Show in Finder" } else if cfg!(windows) { "Show in File Explorer" } else { "Show in folder" };
pub const LOOK: &str = if cfg!(target_os = "macos") { "Quick Look" } else { "Open" };
pub const MONO: &str = if cfg!(target_os = "macos") { "Menlo" } else if cfg!(windows) { "Consolas" } else { "monospace" };
pub const COUNT: &str = if cfg!(target_os = "macos") { "Number on the Dock icon" } else { "Number in the title of the window" };
