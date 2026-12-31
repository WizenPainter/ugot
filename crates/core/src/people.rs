//! What the local store knows about one person, and whom the user copied blind.

use crate::*;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;

/// Everything on a person's card.
#[derive(Debug, Clone, Default)]
pub struct Person {
    pub email: String,
    /// As they call themselves.
    pub name: String,
    /// As the user calls them. Never leaves this Mac.
    pub alias: String,
    pub vip: bool,
    pub category: Option<Category>,
    /// Mail the user sent them, and mail from them.
    pub wrote: usize,
    pub received: usize,
    pub first: Option<i64>,
    pub last: Option<i64>,
    pub recent: Vec<ThreadSummary>,
    pub files: Vec<PersonFile>,
}
impl Person {
    pub fn shown(&self) -> &str { [&self.alias, &self.name].into_iter().find(|n| !n.is_empty()).unwrap_or(&self.email) }
}
#[derive(Debug, Clone, PartialEq)]
pub struct PersonFile { pub thread_id: i64, pub message_id: i64, pub filename: String, pub size: u64, pub date: i64 }

/// The ids Ugot gives, see [`Store::enqueue`].
pub fn is_own_id(id: &str) -> bool { id.strip_prefix('<').and_then(|s| s.split_once('@')).is_some_and(|(l, _)| l.len() == 32 && l.bytes().all(|b| b.is_ascii_hexdigit())) }

/// Mail the user sent went to these.
fn wrote_to<'a>(c: &Connection, id: i64, date: i64, to: impl Iterator<Item = &'a Address>) -> Result<()> {
    let mut line = c.prepare_cached("INSERT OR IGNORE INTO written VALUES (?, ?, ?)")?;
    let mut contact = c.prepare_cached("INSERT INTO contacts (email, name, sent, last_sent) VALUES (?1, ?2, 1, ?3) ON CONFLICT(email) DO UPDATE SET sent = sent + 1, last_sent = MAX(last_sent, ?3), name = CASE WHEN ?2 != '' THEN ?2 ELSE name END")?;
    for a in to {
        let email = a.email.to_lowercase();
        if line.execute(params![email, date, id])? > 0 { contact.execute(params![email, a.name, date])?; }
    }
    Ok(())
}

/// A message that has just been stored: who wrote, or to whom the user did.
pub(crate) fn note(c: &Connection, id: i64, m: &IncomingMessage) -> Result<()> {
    if m.role != Role::Sent {
        c.prepare_cached("INSERT INTO contacts (email, name) VALUES (?, ?) ON CONFLICT(email) DO UPDATE SET name = CASE WHEN excluded.name != '' THEN excluded.name ELSE name END")?.execute(params![m.from.email.to_lowercase(), m.from.name])?;
        if !m.bcc.is_empty() { set_blind(c, m.account_id, &m.message_id, &m.bcc)?; }
        return Ok(());
    }
    if m.bcc.is_empty() { adopt(c, m)?; }
    // One of ours without a line was sent before these were kept, or from another Mac.
    let known: Option<String> = c.prepare_cached("SELECT bcc FROM blind WHERE account_id = ? AND message_id = ?")?.query_row(params![m.account_id, m.message_id], |r| r.get(0)).optional()?;
    if !m.bcc.is_empty() || known.is_none() && !is_own_id(&m.message_id) { set_blind(c, m.account_id, &m.message_id, &m.bcc)?; }
    let bcc = if m.bcc.is_empty() { known.map(|k| serde_json::from_str::<Vec<Address>>(&k)).transpose()?.unwrap_or_default() } else { m.bcc.clone() };
    wrote_to(c, id, m.date, m.to.iter().chain(&m.cc).chain(&bcc))
}

fn set_blind(c: &Connection, account: i64, message_id: &str, bcc: &[Address]) -> Result<()> {
    c.prepare_cached("INSERT INTO blind (account_id, message_id, bcc) VALUES (?, ?, ?) ON CONFLICT DO UPDATE SET bcc = excluded.bcc")?.execute(params![account, message_id, serde_json::to_string(bcc)?])?;
    Ok(())
}

/// Outlook gives sent mail an id of its own. The same subject, sent within minutes from here, is that message.
fn adopt(c: &Connection, m: &IncomingMessage) -> Result<()> {
    c.prepare_cached("UPDATE OR IGNORE blind SET message_id = ?1 WHERE account_id = ?2 AND message_id = (SELECT b.message_id FROM blind b WHERE b.account_id = ?2 AND b.sent_at BETWEEN ?3 - 600000 AND ?3 + 600000 AND b.subject = ?4
        AND EXISTS (SELECT 1 FROM accounts a WHERE a.id = ?2 AND a.provider = 'microsoft') AND NOT EXISTS (SELECT 1 FROM messages o WHERE o.account_id = ?2 AND o.message_id = b.message_id) ORDER BY abs(b.sent_at - ?3) LIMIT 1)")?
        .execute(params![m.message_id, m.account_id, m.date, m.subject])?;
    Ok(())
}

/// Something of ours has left. Its copy may be stored already.
pub(crate) fn sent(c: &Connection, d: &Draft, message_id: &str) -> Result<()> {
    let bcc: Vec<Address> = d.bcc.iter().map(|e| Address::new("", e.clone())).collect();
    c.execute("INSERT INTO blind (account_id, message_id, bcc, subject, sent_at) VALUES (?, ?, ?, ?, ?) ON CONFLICT DO UPDATE SET bcc = excluded.bcc", params![d.account_id, message_id, serde_json::to_string(&bcc)?, d.subject, now_ms()])?;
    let stored: Option<(i64, i64)> = c.query_row("SELECT id, date FROM messages WHERE account_id = ? AND message_id = ?", params![d.account_id, message_id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    if let Some((id, date)) = stored { wrote_to(c, id, date, bcc.iter())?; }
    Ok(())
}

impl Store {
    pub fn person(&self, email: &str) -> Result<Person> {
        let email = email.to_lowercase();
        let c = self.read();
        let mut p = c.prepare_cached("SELECT name, alias, vip, category FROM contacts WHERE email = ?")?
            .query_row([&email], |r| Ok(Person { name: r.get(0)?, alias: r.get(1)?, vip: r.get(2)?, category: r.get(3)?, ..Default::default() })).optional()?.unwrap_or_default();
        let count = |sql: &str| -> Result<(i64, Option<i64>, Option<i64>)> { Ok(c.prepare_cached(sql)?.query_row([&email], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?) };
        let (wrote, from) = (count("SELECT COUNT(*), MIN(date), MAX(date) FROM written WHERE email = ?")?, count("SELECT COUNT(*), MIN(date), MAX(date) FROM messages WHERE from_email = ?")?);
        (p.wrote, p.received) = (wrote.0 as usize, from.0 as usize);
        (p.first, p.last) = ([wrote.1, from.1].into_iter().flatten().min(), [wrote.2, from.2].into_iter().flatten().max());
        let ids: Vec<i64> = c.prepare_cached("SELECT t FROM (
              SELECT * FROM (SELECT thread_id t, date d FROM messages WHERE from_email = ?1 AND role NOT IN ('trash', 'spam', 'gone') ORDER BY date DESC LIMIT 60)
              UNION ALL SELECT * FROM (SELECT m.thread_id, w.date FROM written w JOIN messages m ON m.id = w.message_id WHERE w.email = ?1 AND m.role NOT IN ('trash', 'spam', 'gone') ORDER BY w.date DESC LIMIT 60)
            ) GROUP BY t ORDER BY MAX(d) DESC LIMIT 5")?.query_map([&email], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        p.recent = Self::summarize(&c, &ids, crate::threads::Of::Live)?;
        let rows: Vec<(i64, i64, i64, String)> = c.prepare_cached("SELECT thread_id, id, date, attachments FROM messages WHERE from_email = ? AND attachments != '[]' AND role NOT IN ('trash', 'spam', 'gone') ORDER BY date DESC LIMIT 5")?
            .query_map([&email], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?;
        for (thread_id, message_id, date, files) in rows {
            p.files.extend(serde_json::from_str::<Vec<Attachment>>(&files)?.into_iter().map(|a| PersonFile { thread_id, message_id, filename: a.filename, size: a.size, date }));
        }
        p.files.truncate(5);
        p.email = email;
        Ok(p)
    }

    /// The user's own name for someone; empty goes back to theirs.
    pub fn rename_person(&self, email: &str, alias: &str) -> Result<()> { self.set_person(email, "alias", &alias.trim()) }
    /// Their addresses, in small letters.
    pub fn vips(&self) -> Result<Vec<String>> {
        let c = self.read();
        let mut s = c.prepare_cached("SELECT email FROM contacts WHERE vip")?;
        let v = s.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
    pub fn set_vip(&self, email: &str, vip: bool) -> Result<()> { self.set_person(email, "vip", &vip) }
    fn set_person(&self, email: &str, column: &str, value: &dyn rusqlite::ToSql) -> Result<()> {
        self.write().execute(&format!("INSERT INTO contacts (email, name, {column}) VALUES (?1, '', ?2) ON CONFLICT(email) DO UPDATE SET {column} = ?2"), params![email.to_lowercase(), value])?;
        self.emit(Event::Changed);
        Ok(())
    }

    /// The user's own names for these addresses, by address in lower case, and who of them is a VIP.
    pub fn known_as<'a>(&self, emails: impl Iterator<Item = &'a str>) -> Result<HashMap<String, (String, bool)>> {
        let c = self.read();
        let mut s = c.prepare_cached("SELECT alias, vip FROM contacts WHERE email = ? AND (alias != '' OR vip)")?;
        let mut out = HashMap::new();
        for e in emails {
            let e = e.to_lowercase();
            if out.contains_key(&e) { continue; }
            if let Some(v) = s.query_row([&e], |r| Ok((r.get(0)?, r.get(1)?))).optional()? { out.insert(e, v); }
        }
        Ok(out)
    }
    /// A name for each of these addresses, where there is one.
    pub fn names_of(&self, emails: &[String]) -> Result<Vec<Address>> {
        let c = self.read();
        let mut s = c.prepare_cached("SELECT COALESCE(NULLIF(alias, ''), name) FROM contacts WHERE email = ?")?;
        emails.iter().map(|e| Ok(Address::new(s.query_row([e.to_lowercase()], |r| r.get::<_, String>(0)).optional()?.unwrap_or_default(), e.clone()))).collect()
    }

    /// What the server's copy says about blind copies.
    pub fn set_bcc(&self, message: i64, bcc: &[Address]) -> Result<()> {
        self.transact(|c| {
            let Some((account, id, date)) = c.query_row("SELECT account_id, message_id, date FROM messages WHERE id = ?", [message], |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get(2)?))).optional()? else { return Ok(()) };
            set_blind(c, account, &id, bcc)?;
            wrote_to(c, message, date, bcc.iter())
        })?;
        self.emit(Event::Changed);
        Ok(())
    }
}
