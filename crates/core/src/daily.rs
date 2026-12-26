//! Spam, blocked senders, muted conversations, and deleting for good.

use crate::{actions::{Undo, ANEW, DIRTY}, *};
use rusqlite::{params, OptionalExtension};
use std::collections::BTreeSet;

/// Shown in no list, count or search but their own. `gone`: deleted for good here, and soon on the server.
pub(crate) const HIDDEN: &str = "('trash', 'spam', 'gone')";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocked { pub email: String, /// Trash or Spam.
    pub goes_to: Role, pub since: i64 }

impl Store {
    pub fn blocked(&self) -> Result<Vec<Blocked>> {
        let c = self.read();
        let mut s = c.prepare_cached("SELECT email, goes_to, since FROM blocked ORDER BY email")?;
        let v = s.query_map([], |r| Ok(Blocked { email: r.get(0)?, goes_to: r.get(1)?, since: r.get(2)? }))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
    /// New mail from this address goes to Trash or Spam from now on. What is here already stays where it is.
    pub fn block(&self, email: &str, goes_to: Role) -> Result<()> {
        let email = email.trim().to_lowercase();
        if !matches!(goes_to, Role::Trash | Role::Spam) { return Err(Error::Invalid(t!("Blocked mail goes to Trash or Spam").into())); }
        if !actions::valid_email(&email) { return Err(Error::Invalid(t!("\"{email}\" is not an email address"))); }
        if self.accounts()?.iter().any(|a| a.email == email) { return Err(Error::Invalid(t!("That is your own address").into())); }
        self.write().execute("INSERT INTO blocked VALUES (?, ?, ?) ON CONFLICT(email) DO UPDATE SET goes_to = excluded.goes_to", params![email, goes_to, now_ms()])?;
        self.emit(Event::Changed);
        Ok(())
    }
    pub fn unblock(&self, email: &str) -> Result<()> {
        self.write().execute("DELETE FROM blocked WHERE email = ?", [email.trim().to_lowercase()])?;
        self.emit(Event::Changed);
        Ok(())
    }

    /// What the user decided about mail like this one, which has just come in. True when it left the inbox for that.
    pub fn sort_in(&self, message_id: i64) -> Result<bool> {
        let account = self.transact(|c| {
            let to: Option<Role> = c.query_row("SELECT COALESCE((SELECT goes_to FROM blocked b WHERE b.email = m.from_email), CASE WHEN t.muted THEN 'archive' END)
                FROM messages m JOIN threads t ON t.id = m.thread_id WHERE m.id = ? AND m.role = 'inbox'", [message_id], |r| r.get(0)).optional()?.flatten();
            let Some(to) = to else { return Ok(None) };
            Ok(Some(c.query_row(&format!("UPDATE messages SET {DIRTY}, role = ? WHERE id = ? RETURNING account_id"), params![to, message_id], |r| r.get::<_, i64>(0))?))
        })?;
        if let Some(account_id) = account { self.emit(Event::Changed); self.emit(Event::LocalChange { account_id }); }
        Ok(account.is_some())
    }

    /// Single messages of a conversation to Trash.
    pub fn trash_messages(&self, ids: &[i64]) -> Result<Undo> {
        let (undo, touched) = self.transact(|c| {
            let (mut undo, mut touched) = (Undo::default(), BTreeSet::new());
            for &id in ids {
                let Some(before) = actions::state_of(c, id)? else { continue };
                if matches!(before.1, Role::Trash | Role::Gone) { continue; }
                undo.messages.push(before);
                touched.insert(c.query_row(&format!("UPDATE messages SET {DIRTY}, role = 'trash' WHERE id = ? RETURNING account_id"), [id], |r| r.get::<_, i64>(0))?);
                folders::refile(c, id, Role::Trash, None)?;
            }
            Ok((undo, touched))
        })?;
        self.announce_local(touched);
        Ok(undo)
    }

    /// Everything in Trash or Spam, as message ids, and in how many conversations. `threads`: only of these.
    pub fn discarded(&self, view: View, accounts: Option<&[i64]>, threads: Option<&[i64]>) -> Result<(Vec<i64>, usize)> {
        let role = match view { View::Trash => Role::Trash, View::Spam => Role::Spam, _ => return Ok((vec![], 0)) };
        let c = self.read();
        let mut s = c.prepare_cached("SELECT id, thread_id, account_id FROM messages WHERE role = ? ORDER BY id")?;
        let rows: Vec<(i64, i64, i64)> = s.query_map([role], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
        let rows: Vec<_> = rows.into_iter().filter(|r| accounts.is_none_or(|a| a.contains(&r.2)) && threads.is_none_or(|t| t.contains(&r.1))).collect();
        Ok((rows.iter().map(|r| r.0).collect(), rows.iter().map(|r| r.1).collect::<BTreeSet<_>>().len()))
    }
    /// Deletes these for good, here and on the server. Only what is in Trash or Spam: anything else is left
    /// alone. There is no way back, so only the user's own confirmation may lead here. Returns how many.
    pub fn purge(&self, ids: &[i64]) -> Result<usize> {
        let (n, touched) = self.transact(|c| {
            let (mut n, mut touched) = (0, BTreeSet::new());
            let mut s = c.prepare_cached(&format!("UPDATE messages SET {DIRTY}, role = 'gone', {ANEW} WHERE id = ? AND role IN ('trash', 'spam') RETURNING account_id"))?;
            for id in ids { if let Some(a) = s.query_row([id], |r| r.get::<_, i64>(0)).optional()? { n += 1; touched.insert(a); } }
            // With POP there is no server to wait for. What it is called there stays known, so it does not come back.
            c.execute("DELETE FROM messages WHERE role = 'gone' AND dirty = 0", [])?;
            Ok((n, touched))
        })?;
        self.announce_local(touched);
        Ok(n)
    }
    /// The server has deleted it, or does not have it.
    pub fn purged(&self, id: i64) -> Result<()> {
        self.write().execute("DELETE FROM messages WHERE id = ? AND role = 'gone'", [id])?;
        Ok(())
    }
}
