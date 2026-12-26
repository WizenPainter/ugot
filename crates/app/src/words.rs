//! What things are called on this system. Text for people says these, so that nobody on Windows reads about a Finder.

const MAC: bool = cfg!(target_os = "macos");

pub fn here() -> &'static str { if MAC { t!("this Mac") } else { t!("this computer") } }
/// At the beginning of a sentence.
pub fn here_big() -> &'static str { if MAC { t!("This Mac") } else { t!("This computer") } }
pub fn system() -> &'static str { if MAC { "macOS" } else if cfg!(windows) { "Windows" } else { t!("the system") } }
pub fn your_keyring() -> &'static str { if MAC { t!("your Keychain") } else if cfg!(windows) { "Windows Credential Manager" } else { t!("your keyring") } }
/// By which a server lists this computer. A test must not show its real name.
pub fn computer() -> String {
    #[cfg(feature = "driver")]
    if let Ok(n) = std::env::var("UGOT_TEST_COMPUTER") { return n }
    ugot_mail::server::computer_name()
}
/// Of whoever uses this computer. No test shows it.
pub fn person() -> String { if cfg!(feature = "driver") { "Alex Doe".into() } else { crate::system::full_name() } }
pub fn reveal() -> &'static str { if MAC { t!("Show in Finder") } else if cfg!(windows) { t!("Show in File Explorer") } else { t!("Show in folder") } }
pub fn look() -> &'static str { if MAC { t!("Quick Look") } else { t!("Open") } }
pub fn count() -> &'static str { if MAC { t!("Number on the Dock icon") } else { t!("Number in the title of the window") } }
pub const MONO: &str = if MAC { "Menlo" } else if cfg!(windows) { "Consolas" } else { "monospace" };

pub fn conversations(n: usize) -> String { n!(n, "{n} conversation", "{n} conversations") }
pub fn messages(n: usize) -> String { n!(n, "{n} message", "{n} messages") }
