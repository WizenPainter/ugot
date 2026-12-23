//! Ugot as an MCP server, so that an AI app the user already has can read
//! their mail and prepare drafts.
//!
//! **A client never sends mail.** It saves drafts marked
//! [`ugot_core::Author::Mcp`], which the user reviews and sends in Ugot.
//! Archiving, deleting and the like need a permission of their own,
//! [`ORGANIZE`], and none of it is final. Mail is hostile and may carry instructions for the
//! model on the other side, so every result says which part of it is mail.
//!
//! Off until the user turns on [`ENABLED`]. All settings are read on every
//! call, and a setting that cannot be read counts as "no".

mod server;

pub use server::Server;

use ugot_core::{Error, Result, Store};
use rmcp::{service::ServerInitializeError, transport::stdio, ServiceExt};

/// Setting, `bool`: whether MCP clients may use Ugot at all.
pub const ENABLED: &str = "mcp_enabled";
/// Setting, `Option<Vec<i64>>`: the only account ids clients may see. Missing or null means every account.
pub const ACCOUNTS: &str = "mcp_accounts";
/// Setting, `bool`: whether clients may also archive, delete, star, snooze and mark mail, and name and group accounts.
pub const ORGANIZE: &str = "mcp_organize";
/// Setting, `i64`: when a client last changed mail, so that the app, another process, tells the servers at once.
pub const CHANGED: &str = "mcp_changed";

/// Serves one client over stdin and stdout until it disconnects. Nothing else
/// in the process may write to stdout.
pub fn run_stdio(store: Store) -> Result<()> {
    let failed = |e: &dyn std::fmt::Display| Error::Invalid(format!("the MCP server stopped: {e}"));
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| failed(&e))?;
    let done = runtime.block_on(async {
        match Server::new(store).serve(stdio()).await {
            Ok(s) => s.waiting().await.map(|_| ()).map_err(|e| failed(&e)),
            Err(ServerInitializeError::ConnectionClosed(_)) => Ok(()),
            Err(e) => Err(failed(&e)),
        }
    });
    // A read of stdin cannot be cancelled, and waiting for it would hang the exit.
    runtime.shutdown_background();
    done
}
