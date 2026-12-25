//! How getting and sending mail goes, for each account on its own. The mail
//! engine writes it, the window and the MCP server read it. It holds times and
//! what servers said about connections, never anything about a message.

use crate::{now_ms, Error, Event, Result, SendStatus, Store};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Not tried yet.
    #[default] Unknown,
    Connecting,
    /// Getting mail for the first time.
    Fetching,
    Ok,
    /// This Mac has no network.
    Offline,
    /// The server does not answer.
    Silent,
    /// Proton Mail Bridge, on this computer, is not running.
    NoBridge,
    /// The server answers, but asks to come back later.
    Busy,
    SignIn,
    /// The server answers something that does not help.
    Problem,
}
impl State {
    pub fn is_trouble(self) -> bool { matches!(self, State::Offline | State::Silent | State::NoBridge | State::Busy | State::SignIn | State::Problem) }
    pub fn as_str(self) -> &'static str {
        match self {
            State::Unknown => "not tried yet", State::Connecting => "connecting", State::Fetching => "getting mail", State::Ok => "up to date", State::Offline => if cfg!(any(target_os = "macos", target_os = "ios")) { "this Mac is offline" } else { "this computer is offline" },
            State::Silent => "the server does not answer", State::NoBridge => "Proton Mail Bridge is not running", State::Busy => "the server asks to wait", State::SignIn => "sign-in needed", State::Problem => "server problem",
        }
    }
}

/// One direction: getting mail, or sending it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Lane {
    pub state: State,
    /// The last time the server really answered.
    pub ok_at: Option<i64>,
    /// When the trouble began that is still going on.
    pub trouble: Option<i64>,
    /// `None` in trouble means that it is being tried right now.
    pub next_try: Option<i64>,
    /// What went wrong, in the words of the server or the system.
    pub detail: Option<String>,
}
impl Lane {
    pub fn ok(&mut self, now: i64) { *self = Lane { state: State::Ok, ok_at: Some(now), ..Lane::default() } }
    pub fn failed(&mut self, state: State, detail: String, next_try: i64, now: i64) {
        (self.state, self.detail, self.next_try) = (state, Some(detail), Some(next_try));
        self.trouble.get_or_insert(now);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Health {
    pub receiving: Lane,
    pub sending: Lane,
    pub sent_at: Option<i64>,
    /// Of the messages of the folder that is read for the first time.
    pub progress: Option<(usize, usize)>,
}

/// With everything well, a server is heard at least this often.
pub const CURRENT: i64 = 10 * 60_000;
impl Health {
    /// Whether what is stored is what the server has, give or take a moment. Not so when Ugot was closed.
    pub fn is_current(&self, now: i64) -> bool {
        let r = &self.receiving;
        r.trouble.is_none() && matches!(r.state, State::Ok | State::Connecting) && r.ok_at.is_some_and(|t| t > now - CURRENT)
    }
    /// For whoever reads the mail without seeing the window: what may be missing and why. `date` writes a time.
    pub fn warning(&self, now: i64, date: impl Fn(i64) -> String) -> Option<String> {
        if self.is_current(now) { return None; }
        let r = &self.receiving;
        let why = if r.trouble.is_some() || matches!(r.state, State::Unknown | State::Fetching) { r.state.as_str() } else { "Ugot may be closed" };
        Some(format!("{}, last checked {}", why, r.ok_at.map_or("never".into(), date)))
    }
}

/// Whether this Mac has a way out, and since when that is so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Network { pub online: bool, pub since: i64 }

/// The begin of a problem, a change of it, or its end, which is [`State::Ok`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Incident {
    pub at: i64,
    /// `None` for the Mac itself.
    pub account_id: Option<i64>,
    pub sending: bool,
    pub state: State,
    pub detail: Option<String>,
}

/// A message on its way out, without its content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outgoing { pub id: i64, pub account_id: i64, pub status: SendStatus, pub send_at: i64, /// Tried at least once, in vain.
    pub tried: bool }

/// What a server said, without addresses, the paths of links, or anything as long as a token.
pub fn scrub(s: &str) -> String {
    s.split(' ').map(|w| {
        if let Some((scheme, rest)) = w.split_once("://") { format!("{scheme}://{}", rest.split(['/', '?', '#']).next().and_then(|h| h.rsplit('@').next()).unwrap_or_default()) }
        else if w.contains('@') { "[address]".into() } else if w.len() > 40 { "[…]".into() } else { w.into() }
    }).collect::<Vec<_>>().join(" ")
}

const HISTORY: &str = "health_history";
const KEPT: usize = 200;
const NETWORK: &str = "health_network";
fn key(id: i64) -> String { format!("health:{id}") }

impl Store {
    /// Damaged or missing means that nothing is known.
    pub fn health(&self, account_id: i64) -> Health { self.setting(&key(account_id)).ok().flatten().unwrap_or_default() }

    /// Changes it in one step, because getting and sending mail run at the same time. Tells what it was before.
    pub fn update_health(&self, account_id: i64, f: impl FnOnce(&mut Health)) -> Result<(Health, Health)> {
        self.transact(|c| {
            let there: Option<String> = c.query_row("SELECT value FROM settings WHERE key = ?", [key(account_id)], |r| r.get(0)).optional()?;
            let before: Health = there.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
            let mut now = before.clone();
            f(&mut now);
            // Not for an account that was removed meanwhile: a later one may get its number.
            if now != before { c.execute("INSERT INTO settings SELECT ?1, ?2 WHERE EXISTS (SELECT 1 FROM accounts WHERE id = ?3) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key(account_id), serde_json::to_string(&now)?, account_id])?; }
            Ok((before, now))
        })
    }

    pub fn network(&self) -> Option<Network> { self.setting(NETWORK).ok().flatten() }
    pub fn set_network(&self, n: Network) -> Result<()> { self.set_setting(NETWORK, &n)?; self.emit(Event::Changed); Ok(()) }

    /// The newest first.
    pub fn incidents(&self) -> Vec<Incident> { self.setting(HISTORY).ok().flatten().unwrap_or_default() }
    pub fn add_incident(&self, i: Incident) -> Result<()> {
        let mut all = self.incidents();
        all.insert(0, i);
        all.truncate(KEPT);
        self.set_setting(HISTORY, &all)
    }

    /// How many changes the server has not heard of yet.
    pub fn waiting_changes(&self, account_id: i64) -> Result<usize> {
        Ok(self.read().prepare_cached("SELECT COUNT(*) FROM messages WHERE account_id = ? AND dirty != 0")?.query_row([account_id], |r| r.get::<_, i64>(0))? as usize)
    }
    /// The date of the newest mail from someone else.
    pub fn last_received(&self, account_id: i64) -> Result<Option<i64>> {
        Ok(self.read().prepare_cached("SELECT MAX(date) FROM messages WHERE account_id = ? AND role != 'sent' AND date <= ?")?.query_row(params![account_id, now_ms()], |r| r.get(0))?)
    }

    pub fn outgoing(&self) -> Result<Vec<Outgoing>> {
        let c = self.read();
        let mut s = c.prepare_cached("SELECT id, account_id, status, send_at, error IS NOT NULL FROM outbox ORDER BY send_at")?;
        let v = s.query_map([], |r| Ok(Outgoing { id: r.get(0)?, account_id: r.get(1)?, status: r.get(2)?, send_at: r.get(3)?, tried: r.get(4)? }))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
    /// Certainly not sent, and worth another try.
    pub fn send_postponed(&self, id: i64, until: i64, why: &str) -> Result<()> {
        self.write().execute("UPDATE outbox SET status = 'queued', send_at = ?, error = ? WHERE id = ?", params![until, why, id])?;
        self.emit(Event::Outbox);
        self.emit(Event::Changed);
        Ok(())
    }
    /// The way may be free again: what was postponed is due now. Never what the user wants to send later.
    pub fn hurry_postponed(&self, account_id: Option<i64>) -> Result<()> {
        let n = self.write().execute("UPDATE outbox SET send_at = ?1 WHERE status = 'queued' AND error IS NOT NULL AND send_at > ?1 AND (?2 IS NULL OR account_id = ?2)", params![now_ms(), account_id])?;
        if n > 0 { self.emit(Event::Outbox); }
        Ok(())
    }
    /// The user wants a message that failed or waits to go out now. Like `enqueue`, only their own click may lead here.
    pub fn send_again(&self, id: i64) -> Result<()> {
        let n = self.write().execute("UPDATE outbox SET status = 'queued', send_at = ?, planned = NULL WHERE id = ? AND status != 'sending'", params![now_ms(), id])?;
        if n == 0 { return Err(Error::Invalid(t!("This message is already on its way").into())); }
        self.emit(Event::Outbox);
        self.emit(Event::Changed);
        Ok(())
    }
}
