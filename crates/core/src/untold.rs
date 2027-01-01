//! What the person still has to be told: that the server refused a change and it was taken back. It is written down as it happens, so that it is not lost when
//! nobody looks, when several come at once, or when Ugot ends. It goes once it was shown.

use crate::*;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicI64, Ordering::Relaxed};

/// Setting: all of them, the oldest first.
const KEY: &str = "untold";
/// For so long one window has them to itself, unless it asks again. After that it is taken for gone.
pub const LEASE: i64 = 30_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Untold { pub id: i64, pub text: String, /// Which window shows it, and until when.
    #[serde(default)] held: Option<(u64, i64)> }

/// By time, and never the same twice, also in two processes.
fn fresh_id(now: i64) -> i64 {
    static N: AtomicI64 = AtomicI64::new(0);
    (now << 20) | (i64::from(std::process::id()) & 1023) << 10 | (N.fetch_add(1, Relaxed) & 1023)
}
fn held(all: &mut [Untold], owner: u64, now: i64) -> Vec<Untold> {
    // A clock that was set back must not lock them away.
    for u in all.iter_mut() { if u.held.is_none_or(|(o, until)| o == owner || until <= now || until > now + LEASE) { u.held = Some((owner, now + LEASE)); } }
    all.iter().filter(|u| u.held.is_some_and(|h| h.0 == owner)).cloned().collect()
}

impl Store {
    fn change<T>(&self, f: impl FnOnce(&mut Vec<Untold>) -> T) -> Result<T> {
        self.transact(|c| {
            let was: Option<String> = c.query_row("SELECT value FROM settings WHERE key = ?", [KEY], |r| r.get(0)).optional()?;
            let mut all: Vec<Untold> = was.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
            let out = f(&mut all);
            let now = serde_json::to_string(&all)?;
            if was.as_ref() != Some(&now) { c.execute("INSERT INTO settings VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value", [KEY, &now])?; }
            Ok(out)
        })
    }
    /// Written down before anybody hears of it. On a full disk it is kept in memory.
    pub(crate) fn keep_untold(&self, text: &str) { 
        let (mut loose, new) = (self.unwritten(), Untold { id: fresh_id(now_ms()), text: text.into(), held: None });
        // In the order in which they came.
        if !loose.is_empty() || self.change(|all| all.push(new.clone())).is_err() { loose.push(new) }
    }
    /// All that this window may show now, the oldest first. Nobody else gets them for the time of [`LEASE`]; to be asked again before that.
    pub fn hold_untold(&self, owner: u64) -> Vec<Untold> { self.hold_untold_at(owner, now_ms()) }
    pub fn hold_untold_at(&self, owner: u64, now: i64) -> Vec<Untold> {
        let mut loose = self.unwritten();
        if !loose.is_empty() && self.change(|all| all.extend(loose.iter().cloned())).is_ok() { loose.clear() }
        // Nearly always there is nothing, and then nothing is written.
        let none = self.setting::<Vec<Untold>>(KEY).is_ok_and(|v| v.is_none_or(|v| v.is_empty()));
        let mut mine = if none { vec![] } else { self.change(|all| held(all, owner, now)).unwrap_or_default() };
        mine.extend(held(&mut loose, owner, now));
        mine
    }
    /// They were shown.
    pub fn told(&self, ids: &[i64]) -> Result<()> {
        self.unwritten().retain(|u| !ids.contains(&u.id));
        self.change(|all| all.retain(|u| !ids.contains(&u.id)))
    }
    /// This window closes. What it had not shown in full is for the next one.
    pub fn let_go_untold(&self, owner: u64) {
        let free = |all: &mut Vec<Untold>| for u in all.iter_mut() { if u.held.is_some_and(|h| h.0 == owner) { u.held = None } };
        free(&mut self.unwritten());
        let _ = self.change(free);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn refuse(s: &Store, text: &str) { s.emit(Event::Refused { account_id: 1, text: text.into() }) }
    fn texts(v: &[Untold]) -> Vec<&str> { v.iter().map(|u| u.text.as_str()).collect() }

    #[test]
    fn kept_until_told_also_when_ugot_ends() {
        let dir = std::env::temp_dir().join(format!("ugot-untold-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let open = || Store::open(&dir.join("mail.db"), &[7; 32]).unwrap();
        let s = open();
        // A receiver that is far behind, or none at all, loses nothing. The same sentence twice is about two changes.
        for t in ["one", "two", "two"] { refuse(&s, t) }
        for _ in 0..5000 { s.emit(Event::Changed) }
        assert_eq!(texts(&s.hold_untold_at(1, now_ms())), ["one", "two", "two"]);
        drop(s);
        let s = open();
        // It ended without letting go. Its time has to pass.
        assert!(s.hold_untold_at(2, now_ms()).is_empty());
        let all = s.hold_untold_at(2, now_ms() + LEASE + 1);
        assert_eq!(texts(&all), ["one", "two", "two"]);
        s.told(&[all[0].id, all[1].id]).unwrap();
        drop(s);
        let s = open();
        assert_eq!(texts(&s.hold_untold_at(2, now_ms() + LEASE + 1)), ["two"]);
        s.told(&[all[2].id]).unwrap();
        assert!(open().hold_untold_at(3, now_ms() + 9 * LEASE).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn only_one_window_shows_it() {
        let dir = std::env::temp_dir().join(format!("ugot-untold-two-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        // As another process sees it.
        let (a, b) = (Store::open(&dir.join("mail.db"), &[7; 32]).unwrap(), Store::open(&dir.join("mail.db"), &[7; 32]).unwrap());
        refuse(&a, "one");
        let now = now_ms();
        assert_eq!(texts(&a.hold_untold_at(1, now)), ["one"]);
        assert!(b.hold_untold_at(2, now).is_empty());
        // Whoever asks again in time keeps it, and what came since is free for the first who asks.
        assert_eq!(texts(&a.hold_untold_at(1, now + LEASE - 1)), ["one"]);
        assert!(b.hold_untold_at(2, now + LEASE + 1).is_empty());
        refuse(&a, "two");
        assert_eq!(texts(&b.hold_untold_at(2, now + LEASE + 1)), ["two"]);
        assert_eq!(texts(&a.hold_untold_at(1, now + LEASE + 1)), ["one"]);
        a.let_go_untold(1);
        assert_eq!(texts(&b.hold_untold_at(2, now + LEASE + 2)), ["one", "two"]);
        // A clock set back by a year.
        assert_eq!(texts(&a.hold_untold_at(1, now - 365 * 86_400_000)), ["one", "two"]);
        let _ = std::fs::remove_dir_all(dir);
    }
    /// The disk is full, or the database cannot be written for another reason.
    #[test]
    fn kept_in_memory_when_it_cannot_be_written() {
        let s = Store::open_in_memory().unwrap();
        s.write().execute_batch("CREATE TEMP TRIGGER full BEFORE INSERT ON settings BEGIN SELECT RAISE(ABORT, 'full'); END").unwrap();
        refuse(&s, "one"); refuse(&s, "two");
        assert_eq!(texts(&s.hold_untold(1)), ["one", "two"]);
        assert!(s.hold_untold(2).is_empty());
        let first = s.hold_untold(1)[0].id;
        let _ = s.told(&[first]);
        assert_eq!(texts(&s.hold_untold(1)), ["two"]);
        s.write().execute_batch("DROP TRIGGER full").unwrap();
        refuse(&s, "three");
        assert_eq!(texts(&s.hold_untold(1)), ["two", "three"]);
        assert!(s.unwritten().is_empty(), "written down as soon as there is room");
    }
}
