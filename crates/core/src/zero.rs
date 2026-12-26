//! Emptying the inbox: whom the bulk mail comes from, and what has been there for too long.

use crate::{daily::HIDDEN, threads::CATEGORY, *};
use rusqlite::params_from_iter;
use rusqlite::types::Value;

/// A sender whose mail says how to unsubscribe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Newsletter { pub email: String, pub name: String, pub count: usize, pub read: usize, pub inbox: usize, pub last: i64, /// The newest message, which knows the way out.
    pub message: i64 }

/// What [`Store::to_sweep`] leaves alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Keep { pub starred: bool, /// Unread mail that is from a person and not from a list or a shop.
    pub people: bool }
impl Default for Keep { fn default() -> Self { Self { starred: true, people: true } } }

fn json(v: &impl serde::Serialize) -> Result<Value> { Ok(serde_json::to_string(v)?.into()) }

/// See [`Store::senders`].
#[derive(Debug, Clone, PartialEq)]
pub struct Sender { pub email: String, pub name: String, pub count: usize, pub inbox: usize, pub unread: usize }

impl Store {
    /// Most mail first. `threads`: only who wrote in these conversations.
    pub fn newsletters(&self, accounts: Option<&[i64]>, threads: Option<&[i64]>, limit: usize) -> Result<Vec<Newsletter>> {
        let (mut also, mut args) = (String::new(), vec![]);
        if let Some(a) = accounts { also += " AND m.account_id IN (SELECT value FROM json_each(?))"; args.push(json(&a)?); }
        if let Some(t) = threads { also += " AND m.thread_id IN (SELECT value FROM json_each(?))"; args.push(json(&t)?); }
        args.push((limit as i64).into());
        let c = self.read();
        // With a single MAX() and no MIN(), SQLite takes m.id from the row holding the maximum.
        let mut s = c.prepare_cached(&format!("SELECT g.*, COALESCE(NULLIF(k.alias, ''), (SELECT from_name FROM messages WHERE id = g.id)) FROM (
                SELECT m.from_email e, COUNT(*) n, SUM(m.seen), SUM(m.role = 'inbox'), MAX(m.date) d, m.id FROM messages m
                WHERE m.unsubscribe IS NOT NULL AND m.role NOT IN {HIDDEN} AND m.role != 'sent'{also} GROUP BY m.from_email ORDER BY n DESC, d DESC LIMIT ?
            ) g LEFT JOIN contacts k ON k.email = g.e ORDER BY g.n DESC, g.d DESC"))?;
        let v = s.query_map(params_from_iter(args), |r| Ok(Newsletter { email: r.get(0)?, count: r.get::<_, i64>(1)? as usize, read: r.get::<_, i64>(2)? as usize, inbox: r.get::<_, i64>(3)? as usize, last: r.get(4)?, message: r.get(5)?, name: r.get(6)? }))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    /// Everyone who wrote to the user, most mail first. Not the user's own addresses.
    pub fn senders(&self, accounts: Option<&[i64]>) -> Result<Vec<Sender>> {
        let mut args = vec![];
        let also = if let Some(a) = accounts { args.push(json(&a)?); " AND m.account_id IN (SELECT value FROM json_each(?))" } else { "" };
        let c = self.read();
        let mut s = c.prepare_cached(&format!("SELECT m.from_email, MAX(m.from_name), COUNT(*) n, SUM(m.role = 'inbox'), SUM(m.seen = 0) FROM messages m
            WHERE m.role NOT IN {HIDDEN} AND m.role != 'sent' AND m.from_email NOT IN (SELECT lower(email) FROM accounts){also} GROUP BY m.from_email ORDER BY n DESC, m.from_email"))?;
        let v = s.query_map(params_from_iter(args), |r| Ok(Sender { email: r.get(0)?, name: r.get(1)?, count: r.get::<_, i64>(2)? as usize, inbox: r.get::<_, i64>(3)? as usize, unread: r.get::<_, i64>(4)? as usize }))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
    /// Conversations, wherever they are filed, in which any of these wrote: an address, a domain with all below it, or words of the name or address.
    /// What the user wrote does not count, also when they are at that domain.
    pub fn threads_from(&self, who: &[String], accounts: Option<&[i64]>) -> Result<Vec<i64>> {
        let (mut any, mut args) = (vec![], Vec::<rusqlite::types::Value>::new());
        for w in who {
            let w = w.trim().trim_start_matches('@').to_lowercase();
            if w.contains('@') { any.push("m.from_email = ?".to_string()); args.push(w.into()) }
            else if w.contains('.') && !w.contains(char::is_whitespace) {
                // substr and not LIKE, where _ would match anything.
                for end in [format!("@{w}"), format!(".{w}")] { any.push("substr(m.from_email, -length(?)) = ?".into()); args.extend([end.clone().into(), end.into()]) }
            } else {
                let terms: Vec<String> = w.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()).map(|t| format!("sender : \"{}\"*", crate::script::apart(t))).collect();
                if !terms.is_empty() { any.push("m.id IN (SELECT rowid FROM fts WHERE fts MATCH ?)".into()); args.push(terms.join(" AND ").into()) }
            }
        }
        if any.is_empty() { return Ok(vec![]) }
        let also = if let Some(a) = accounts { args.push(json(&a)?); " AND m.account_id IN (SELECT value FROM json_each(?))" } else { "" };
        let c = self.read();
        let mut s = c.prepare(&format!("SELECT DISTINCT m.thread_id FROM messages m WHERE m.role NOT IN {HIDDEN} AND m.role != 'sent' AND m.from_email NOT IN (SELECT lower(email) FROM accounts) AND ({}){also}", any.join(" OR ")))?;
        let v = s.query_map(params_from_iter(args), |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    /// Conversations in the inbox that are from these senders and from nobody else.
    pub fn inbox_from(&self, emails: &[String], accounts: Option<&[i64]>) -> Result<Vec<i64>> {
        let who = json(&emails.iter().map(|e| e.to_lowercase()).collect::<Vec<_>>())?;
        let mut args = vec![who.clone(), who];
        let also = if let Some(a) = accounts { args.push(json(&a)?); " AND m.account_id IN (SELECT value FROM json_each(?))" } else { "" };
        let c = self.read();
        let mut s = c.prepare_cached(&format!("SELECT DISTINCT m.thread_id FROM messages m JOIN threads t ON t.id = m.thread_id WHERE m.from_email IN (SELECT value FROM json_each(?)) AND m.role = 'inbox' AND t.snoozed_until IS NULL
            AND NOT EXISTS (SELECT 1 FROM messages o WHERE o.thread_id = m.thread_id AND o.role = 'inbox' AND o.from_email NOT IN (SELECT value FROM json_each(?))){also}"))?;
        let v = s.query_map(params_from_iter(args), |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    /// The conversations in the inbox, in whichever tab, that need not be kept, and when something last happened in each.
    /// What came back because nobody answered stays until the user has seen to it.
    pub fn to_sweep(&self, accounts: Option<&[i64]>, keep: Keep) -> Result<Vec<(i64, i64)>> {
        let (mut also, mut args) = (String::new(), vec![]);
        if let Some(a) = accounts { also += " AND m.account_id IN (SELECT value FROM json_each(?))"; args.push(json(&a)?); }
        let mut left = String::new();
        if keep.starred { left += &format!(" AND NOT EXISTS (SELECT 1 FROM messages f WHERE f.thread_id = s.id AND f.flagged = 1 AND f.role NOT IN {HIDDEN})"); }
        if keep.people { left += &format!(" AND NOT (s.unread AND EXISTS (SELECT 1 FROM messages m LEFT JOIN contacts k ON k.email = m.from_email WHERE m.thread_id = s.id AND m.role = 'inbox' AND m.seen = 0 AND (k.vip OR m.unsubscribe IS NULL AND {CATEGORY} = 'primary')))"); }
        let c = self.read();
        let mut s = c.prepare_cached(&format!("SELECT s.id, s.d FROM (
                SELECT m.thread_id id, MAX(MAX(m.date), t.bumped_at) d, SUM(m.seen = 0) > 0 unread FROM messages m JOIN threads t ON t.id = m.thread_id WHERE m.role = 'inbox' AND t.snoozed_until IS NULL{also} GROUP BY m.thread_id
            ) s WHERE s.id NOT IN (SELECT o.thread_id FROM reminders r JOIN messages o ON o.account_id = r.account_id AND o.message_id = r.message_id WHERE r.due){left}"))?;
        let v = s.query_map(params_from_iter(args), |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
}
