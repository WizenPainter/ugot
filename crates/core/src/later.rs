//! What is to happen later: reminders for mail nobody answers, and mail with a time of its own.

use crate::{actions::Undo, daily::HIDDEN, *};
use rusqlite::{params, Connection, OptionalExtension};

/// A message to be sent at a time that has passed longer ago than this only goes out if the user still wants it.
pub const TOO_LATE: i64 = 3 * 3_600_000;
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
pub(crate) const LATE: &str = crate::lang::mark("Its time has passed, because Ugot was closed, the computer was asleep or the server did not answer. Nothing was sent. Should it still go out?");
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) const LATE: &str = crate::lang::mark("Its time has passed, because Ugot was closed, the Mac was asleep or the server did not answer. Nothing was sent. Should it still go out?");

/// The user wants to hear if nobody answers this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reminder {
    pub account_id: i64,
    /// Of the message that waits for an answer.
    pub message_id: String,
    pub subject: String,
    pub to: Vec<String>,
    /// When that message was sent.
    pub since: i64,
    pub due_at: i64,
    /// The time has come, and it is in the inbox until the user does something about it.
    pub due: bool,
    /// It could not be delivered.
    pub bounced: bool,
    /// `None` while the copy in Sent is not here.
    pub thread_id: Option<i64>,
}

fn find(c: &Connection, which: &str, p: impl rusqlite::Params) -> Result<Vec<Reminder>> {
    let mut s = c.prepare_cached(&format!("SELECT r.account_id, r.message_id, r.subject, r.to_json, r.since, r.due_at, r.due, r.bounced, m.thread_id
        FROM reminders r LEFT JOIN messages m ON m.account_id = r.account_id AND m.message_id = r.message_id WHERE {which} ORDER BY r.due DESC, r.due_at"))?;
    let v = s.query_map(p, |r| Ok(Reminder { account_id: r.get(0)?, message_id: r.get(1)?, subject: r.get(2)?, to: store::json(r, "to_json")?, since: r.get(4)?, due_at: r.get(5)?, due: r.get(6)?, bounced: r.get(7)?, thread_id: r.get(8)? }))?.collect::<rusqlite::Result<_>>()?;
    Ok(v)
}
fn put(c: &Connection, r: &Reminder) -> Result<()> {
    c.execute("INSERT OR REPLACE INTO reminders VALUES (?, ?, ?, ?, ?, ?, ?, ?)", params![r.account_id, r.message_id, r.subject, serde_json::to_string(&r.to)?, r.since, r.due_at, r.due, r.bounced])?;
    Ok(())
}
fn remove(c: &Connection, r: &Reminder) -> Result<()> {
    c.execute("DELETE FROM reminders WHERE account_id = ? AND message_id = ?", params![r.account_id, r.message_id])?;
    Ok(())
}
/// Those still to come in this time, for the calendar.
pub(crate) fn between(c: &Connection, from: i64, to: i64) -> Result<Vec<Reminder>> { find(c, "NOT r.due AND r.due_at >= ? AND r.due_at < ?", [from, to]) }
pub(crate) type Before = (i64, String, Option<Reminder>);
fn before(r: Reminder) -> Before { (r.account_id, r.message_id.clone(), Some(r)) }

/// The user is done with these conversations. A reminder still to come survives archiving, which is only out of sight.
pub(crate) fn drop_for(c: &Connection, thread: i64, also_waiting: bool) -> Result<Vec<Before>> {
    find(c, "m.thread_id = ? AND (r.due OR ?)", params![thread, also_waiting])?.into_iter().map(|r| { remove(c, &r)?; Ok(before(r)) }).collect()
}
pub(crate) fn restore(c: &Connection, b: &[Before]) -> Result<()> {
    for (account, id, _) in b { c.execute("DELETE FROM reminders WHERE account_id = ? AND message_id = ?", params![account, id])?; }
    for r in b.iter().filter_map(|b| b.2.as_ref()) { put(c, r)?; }
    Ok(())
}

/// Somebody else has written since, or in answer to it. What a machine wrote is no answer, nor is spam.
fn answered(c: &Connection, r: &Reminder) -> Result<bool> {
    let Some(t) = r.thread_id else { return Ok(false) };
    Ok(c.prepare_cached("SELECT EXISTS (SELECT 1 FROM messages m WHERE m.thread_id = ?1 AND m.automatic = 0 AND m.role NOT IN ('sent', 'spam') AND m.from_email NOT IN (SELECT lower(email) FROM accounts)
        AND (m.date > ?2 OR EXISTS (SELECT 1 FROM json_each(m.refs) WHERE value = ?3)))")?.query_row(params![t, r.since, r.message_id], |r| r.get(0))?)
}

/// A message that has just been stored.
pub(crate) fn note(c: &Connection, id: i64, thread: i64, m: &IncomingMessage) -> Result<()> {
    if m.extra.automatic != Automatic::No { c.execute("UPDATE messages SET automatic = ? WHERE id = ?", params![m.extra.automatic as i64, id])?; }
    // Many programs write every date in UTC, so that says nothing about where someone is.
    if let Some(o) = m.extra.utc_offset.filter(|o| *o != 0 && o.abs() <= 14 * 60 && m.role != Role::Sent && !m.list_id && !m.bulk && m.extra.automatic == Automatic::No) {
        c.prepare_cached("UPDATE contacts SET utc_offset = ?1, offset_at = ?2 WHERE email = ?3 AND offset_at < ?2")?.execute(params![o, m.date, m.from.email.to_lowercase()])?;
    }
    if !c.prepare_cached("SELECT EXISTS (SELECT 1 FROM reminders)")?.query_row([], |r| r.get::<_, bool>(0))? { return Ok(()); }
    if m.role == Role::Sent {
        adopt(c, m)?;
        // A follow-up from here or another app.
        for r in find(c, "m.thread_id = ? AND r.due", [thread])? { if r.message_id != m.message_id && m.date > r.since { remove(c, &r)?; } }
        return Ok(());
    }
    for r in find(c, "m.thread_id = ?", [thread])? {
        if m.extra.automatic == Automatic::Bounce && m.references.contains(&r.message_id) { c.execute("UPDATE reminders SET bounced = 1, due = 0, due_at = MIN(due_at, ?) WHERE account_id = ? AND message_id = ?", params![now_ms(), r.account_id, r.message_id])?; }
        else if answered(c, &r)? { remove(c, &r)?; }
    }
    Ok(())
}

/// Some servers give sent mail an id of their own, and answers refer to that one.
/// The same subject to the same people within minutes is that message, unless ours is here as well.
fn adopt(c: &Connection, m: &IncomingMessage) -> Result<()> {
    if people::is_own_id(&m.message_id) { return Ok(()); }
    let to = |v: &[String]| { let mut v: Vec<String> = v.iter().map(|e| e.to_lowercase()).collect(); v.sort(); v };
    let theirs = to(&m.to.iter().map(|a| a.email.clone()).collect::<Vec<_>>());
    let ours = find(c, "r.account_id = ?1 AND m.id IS NULL AND r.subject = ?2 AND abs(r.since - ?3) <= 600000", params![m.account_id, m.subject, m.date])?;
    if let Some(r) = ours.into_iter().filter(|r| to(&r.to) == theirs).min_by_key(|r| (r.since - m.date).abs()) {
        c.execute("UPDATE OR IGNORE reminders SET message_id = ? WHERE account_id = ? AND message_id = ?", params![m.message_id, r.account_id, r.message_id])?;
    }
    Ok(())
}

/// A message has left. Its copy may be stored already.
pub(crate) fn sent(c: &Connection, d: &Draft, message_id: &str, now: i64) -> Result<()> {
    let thread: Option<i64> = match d.source_id { Some(s) if d.mode == ReplyMode::Reply => c.query_row("SELECT thread_id FROM messages WHERE id = ?", [s], |r| r.get(0)).optional()?, _ => None };
    if let Some(t) = thread { drop_for(c, t, d.remind_at.is_some())?; }
    let Some(at) = d.remind_at else { return Ok(()) };
    // Held up for so long that the time is over: no reason to ask at once.
    let due_at = if at > now { at } else { now + 3_600_000 };
    put(c, &Reminder { account_id: d.account_id, message_id: message_id.into(), subject: d.subject.clone(), to: d.to.clone(), since: now, due_at, due: false, bounced: false, thread_id: None })?;
    let mut s = c.prepare_cached("SELECT message_id, to_json FROM messages WHERE account_id = ? AND role = 'sent' AND subject = ? AND abs(date - ?) <= 600000 AND automatic = 0")?;
    let copies: Vec<(String, String)> = s.query_map(params![d.account_id, d.subject, now], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    let all = |v: &mut Vec<String>| { v.iter_mut().for_each(|e| *e = e.to_lowercase()); v.sort() };
    let mut ours = d.to.clone();
    all(&mut ours);
    if copies.iter().any(|x| x.0 == message_id) { return Ok(()); }
    for (id, to) in copies {
        let mut to: Vec<String> = serde_json::from_str::<Vec<Address>>(&to)?.into_iter().map(|a| a.email).collect();
        all(&mut to);
        if to == ours && !people::is_own_id(&id) { c.execute("UPDATE OR IGNORE reminders SET message_id = ? WHERE account_id = ? AND message_id = ?", params![id, d.account_id, message_id])?; break; }
    }
    Ok(())
}

impl Store {
    /// Those that are due first, then the next to come.
    pub fn reminders(&self) -> Result<Vec<Reminder>> { find(&self.read(), "1", []) }
    /// Conversations that are in the inbox only because nobody answered.
    pub(crate) fn due_threads(&self) -> Result<Vec<i64>> { Ok(find(&self.read(), "r.due", [])?.into_iter().filter_map(|r| r.thread_id).collect()) }

    /// Bring this conversation back at `at` if nobody but the user has written by then. Only for the user's own click.
    pub fn remind(&self, thread: i64, at: i64) -> Result<Undo> {
        let u = self.transact(|c| {
            let last: Option<(i64, String, String, String, i64, bool)> = c.query_row(&format!("SELECT account_id, message_id, subject, to_json, date, role = 'sent' OR from_email IN (SELECT lower(email) FROM accounts)
                FROM messages WHERE thread_id = ? AND automatic = 0 AND role NOT IN {HIDDEN} ORDER BY date DESC, id DESC LIMIT 1"), [thread], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).optional()?;
            let Some((account_id, message_id, subject, to, since, true)) = last else { return Err(Error::Invalid(t!("The last message here is not from you, so you are not waiting for an answer. Snooze brings it back later").into())) };
            let mut reminders = drop_for(c, thread, true)?;
            if !reminders.iter().any(|b| b.1 == message_id) { reminders.push((account_id, message_id.clone(), None)); }
            put(c, &Reminder { account_id, message_id, subject, to: serde_json::from_str::<Vec<Address>>(&to)?.into_iter().map(|a| a.email).collect(), since, due_at: at, due: false, bounced: false, thread_id: Some(thread) })?;
            Ok(Undo { reminders, ..Undo::default() })
        })?;
        self.emit(Event::Changed);
        Ok(u)
    }
    /// Another time for one there is, or none at all.
    pub fn change_reminder(&self, r: &Reminder, at: Option<i64>) -> Result<Undo> {
        let u = self.transact(|c| {
            let Some(old) = find(c, "r.account_id = ? AND r.message_id = ?", params![r.account_id, r.message_id])?.pop() else { return Err(Error::Invalid(t!("That reminder is gone: somebody answered, or you were done with it").into())) };
            match at { Some(due_at) => put(c, &Reminder { due_at, due: false, bounced: false, ..old.clone() })?, None => remove(c, &old)? }
            Ok(Undo { reminders: vec![before(old)], ..Undo::default() })
        })?;
        self.emit(Event::Changed);
        Ok(u)
    }

    /// Those whose time has come go to the top of the inbox. Returns them.
    /// An answer may wait on the server after a time without Ugot, so none is due before the account is up to date.
    pub fn wake_reminders(&self, now: i64) -> Result<Vec<Reminder>> {
        let ripe = find(&self.read(), "NOT r.due AND r.due_at <= ?", [now])?;
        if ripe.is_empty() { return Ok(vec![]); }
        let current = |r: &Reminder| { let h = self.health(r.account_id); h.receiving.state == health::State::Ok && h.is_current(now) };
        let ripe: Vec<Reminder> = ripe.into_iter().filter(|r| r.bounced || current(r)).collect();
        let (due, answers) = self.transact(|c| {
            let (mut due, mut answers) = (vec![], false);
            for r in &ripe {
                if !r.bounced && answered(c, r)? { remove(c, r)?; answers = true; continue; }
                c.execute("UPDATE reminders SET due = 1 WHERE account_id = ? AND message_id = ?", params![r.account_id, r.message_id])?;
                if let Some(t) = r.thread_id { c.execute("UPDATE threads SET snoozed_until = NULL, bumped_at = ? WHERE id = ?", [now, t])?; }
                due.push(Reminder { due: true, ..r.clone() });
            }
            Ok((due, answers))
        })?;
        if answers || !due.is_empty() { self.emit(Event::Changed); }
        Ok(due)
    }

    /// Minutes east of UTC where this person last wrote from, and when that was.
    pub fn offset_of(&self, email: &str) -> Result<Option<(i32, i64)>> {
        Ok(self.read().prepare_cached("SELECT utc_offset, offset_at FROM contacts WHERE email = ? AND utc_offset IS NOT NULL")?.query_row([email.to_lowercase()], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
    }

    /// The time zone the user gave this person; empty when they did not.
    pub fn zone_of(&self, email: &str) -> Result<String> {
        Ok(self.read().prepare_cached("SELECT zone FROM contacts WHERE email = ?")?.query_row([email.to_lowercase()], |r| r.get(0)).optional()?.unwrap_or_default())
    }
    /// Empty goes back to what their mail says.
    pub fn set_zone_of(&self, email: &str, zone: &str) -> Result<()> {
        self.write().execute("INSERT INTO contacts (email, name, zone) VALUES (?1, '', ?2) ON CONFLICT(email) DO UPDATE SET zone = ?2", [&email.to_lowercase(), zone])?;
        self.emit(Event::Changed);
        Ok(())
    }

    /// Like `enqueue`, at a time the user chose. Only their own click may lead here.
    pub fn schedule(&self, d: &Draft, at: i64) -> Result<i64> { self.queue(d, at, Some(at)) }
    /// Another time for a message that waits in the outbox.
    pub fn reschedule(&self, id: i64, at: i64) -> Result<()> {
        let n = self.write().execute("UPDATE outbox SET status = 'queued', error = NULL, send_at = ?1, planned = ?1 WHERE id = ?2 AND status != 'sending'", [at, id])?;
        if n == 0 { return Err(Error::Invalid(t!("Too late: it has already been sent").into())); }
        self.emit(Event::Outbox);
        self.emit(Event::Changed);
        Ok(())
    }
    pub(crate) fn hold_late(&self, now: i64) -> Result<()> {
        let n = self.write().execute("UPDATE outbox SET status = 'failed', error = ?1 WHERE status = 'queued' AND send_at <= ?2 AND planned < ?2 - ?3", params![LATE, now, TOO_LATE])?;
        if n > 0 { self.emit(Event::Changed); }
        Ok(())
    }
}
impl OutboxItem {
    /// Not sent only because its time was over, so it is for the user to say.
    pub fn is_late(&self) -> bool { self.status == SendStatus::Failed && self.error.as_deref() == Some(LATE) }
}
