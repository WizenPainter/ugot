//! What the user does to mail, what sync needs to carry it out, drafts and the outbox.
//!
//! An action changes the local copy and returns at once. Sync hears
//! [`Event::LocalChange`], reads [`Store::dirty`], makes the server match, and
//! confirms with [`Store::clear_dirty`]. The network is never on the user's path.

use crate::{daily::HIDDEN, *};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action { Archive, MoveToInbox, Trash, MarkRead, MarkUnread, Star, Unstar, Snooze(i64), Unsnooze,
    /// What others wrote in them goes to Spam, and back to the inbox.
    Spam, NotSpam,
    /// Out of Trash, leaving the rest of the conversation where it is.
    Restore,
    /// New replies skip the inbox.
    Mute, Unmute,
    /// Into this folder. A label: give it the label and archive it.
    Move(i64), Label(i64), Unlabel(i64) }

/// Counts a change the server has to hear about. With POP there is nobody to tell.
pub(crate) const DIRTY: &str = "dirty = dirty + (SELECT json_extract(settings, '$.protocol') IS NOT 'pop' FROM accounts a WHERE a.id = account_id)";

/// Of a message that got its place by its id alone.
pub(crate) const FOUND: &str = "traced = CASE WHEN erasing THEN 2 ELSE 1 END";

/// Of a message that somebody decides about anew. What came of an earlier erasure no longer matters.
pub(crate) const ANEW: &str = "erasing = 0, traced = MIN(traced, 1)";

/// Exactly how things were before, so undo restores that and nothing else.
#[derive(Debug, Clone, Default)]
pub struct Undo { pub(crate) messages: Vec<Before>, pub(crate) threads: Vec<(i64, Option<i64>, bool)>, pub(crate) reminders: Vec<crate::later::Before> }
pub(crate) type Before = (i64, Role, bool, bool, BTreeSet<i64>);

/// A message whose local state the server does not have yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirtyMessage { /// The user's folders it is in, and with labels: 1 for one added here, -1 for one taken away.
    pub filed: Vec<(i64, i64)>, pub id: i64, pub folder_id: Option<i64>, pub uid: Option<u32>, /// The UIDVALIDITY that `uid` belongs to. Without it a number proves nothing.
    pub validity: Option<u32>, /// The message at `uid` was only found by its id, so it may be another with the same.
    pub traced: bool, /// Found that way after an erasure was sent, so it may well be the other one.
    pub doubtful: bool, /// The server was asked to erase it, and the answer never came.
    pub erasing: bool, pub message_id: String, pub role: Role, pub seen: bool, pub flagged: bool, pub version: i64 }

/// Messages on their way from one folder to another, written down before the server is asked, in case its answer never comes.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Copying { pub from: i64, pub to: i64, /// How the other folder was numbered before, if they are copied and not moved.
    pub next: Option<u32>, pub validity: u32, /// How often this was taken up again.
    pub tries: u32, /// Each with its number before, and the new one as soon as the server has said it. With JMAP that is the folder it goes to, or `None` if the person has put it somewhere since.
    pub all: Vec<(i64, u32, Option<i64>)> }
pub(crate) fn copying_key(account: i64) -> String { format!("copying:{account}") }

/// A stored message at a known place on the server, for comparing flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedMessage { pub id: i64, pub uid: u32, pub message_id: String, pub seen: bool, pub flagged: bool }

impl Undo {
    /// Both at once, where `later` was done after this.
    pub fn then(mut self, later: Undo) -> Undo {
        let (m, t): (BTreeSet<i64>, BTreeSet<i64>) = (self.messages.iter().map(|m| m.0).collect(), self.threads.iter().map(|t| t.0).collect());
        self.messages.extend(later.messages.into_iter().filter(|x| !m.contains(&x.0)));
        self.threads.extend(later.threads.into_iter().filter(|x| !t.contains(&x.0)));
        let more: Vec<_> = later.reminders.into_iter().filter(|x| !self.reminders.iter().any(|r| (r.0, &r.1) == (x.0, &x.1))).collect();
        self.reminders.extend(more);
        self
    }
}

impl Store {
    pub fn act(&self, action: Action, threads: &[i64]) -> Result<Undo> {
        let (undo, touched) = self.transact(|c| {
            let (mut undo, mut touched) = (Undo::default(), BTreeSet::new());
            let folder = match action { Action::Move(f) | Action::Label(f) | Action::Unlabel(f) => Some(target(c, f, threads)?), _ => None };
            for &t in threads {
                let first = undo.messages.len();
                if let Some(s) = c.prepare_cached("SELECT snoozed_until, muted FROM threads WHERE id = ?")?.query_row([t], |r| Ok((r.get(0)?, r.get(1)?))).optional()? { undo.threads.push((t, s.0, s.1)); }
                {
                    let mut s = c.prepare_cached("SELECT id, role, seen, flagged FROM messages WHERE thread_id = ? AND role != 'gone'")?;
                    for r in s.query_map([t], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))? { let (id, role, seen, flagged) = r?; undo.messages.push((id, role, seen, flagged, filed(c, id)?)); }
                }
                // Your own messages go back to Sent, never to the inbox.
                const HOME: &str = "CASE WHEN from_email = (SELECT email FROM accounts a WHERE a.id = account_id) THEN 'sent' ELSE 'inbox' END";
                let last = |extra: &str| format!("id = (SELECT id FROM messages WHERE thread_id = ? AND role NOT IN {HIDDEN} {extra} ORDER BY date DESC, id DESC LIMIT 1)");
                let sql = match action {
                    Action::Archive => Some("role = 'archive' WHERE role = CASE WHEN EXISTS (SELECT 1 FROM messages i WHERE i.thread_id = messages.thread_id AND i.role = 'inbox') THEN 'inbox' ELSE 'folder' END AND thread_id = ?".to_string()),
                    Action::Trash => Some("role = 'trash' WHERE role NOT IN ('trash', 'gone') AND thread_id = ?".into()),
                    // A single message thrown away earlier stays there, unless there is nothing else left.
                    Action::MoveToInbox => Some(format!("role = {HOME} WHERE (role IN ('archive', 'folder') OR role = 'trash' AND NOT EXISTS (SELECT 1 FROM messages l WHERE l.thread_id = messages.thread_id AND l.role NOT IN {HIDDEN})) AND thread_id = ?")),
                    Action::Restore => Some(format!("role = {HOME} WHERE role = 'trash' AND thread_id = ?")),
                    Action::Spam => Some("role = 'spam' WHERE role IN ('inbox', 'archive', 'folder', 'trash') AND from_email NOT IN (SELECT email FROM accounts) AND thread_id = ?".into()),
                    Action::NotSpam => Some("role = 'inbox' WHERE role = 'spam' AND thread_id = ?".into()),
                    Action::MarkRead => Some("seen = 1 WHERE seen = 0 AND role != 'gone' AND thread_id = ?".into()),
                    Action::MarkUnread => Some(format!("seen = 0 WHERE {}", last("AND role != 'sent'"))),
                    Action::Star => Some(format!("flagged = 1 WHERE {}", last(""))),
                    Action::Unstar => Some("flagged = 0 WHERE flagged = 1 AND role != 'gone' AND thread_id = ?".into()),
                    Action::Snooze(_) | Action::Unsnooze | Action::Mute | Action::Unmute | Action::Move(_) | Action::Label(_) | Action::Unlabel(_) => None,
                };
                if let Some(sql) = sql {
                    let mut s = c.prepare_cached(&format!("UPDATE messages SET {DIRTY}, {sql} RETURNING account_id, id, role"))?;
                    let changed: Vec<(i64, i64, Role)> = s.query_map([t], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
                    for (a, id, role) in changed {
                        touched.insert(a);
                        // Elsewhere now. Only what a folder held alone leaves it: with several mailboxes, archiving keeps the others.
                        if undo.messages[first..].iter().any(|m| m.0 == id && m.1 == Role::Folder) && role != Role::Folder { crate::folders::refile(c, id, role, None)?; }
                    }
                }
                if matches!(action, Action::Archive | Action::Trash | Action::Spam | Action::Move(_) | Action::Snooze(_)) { undo.reminders.extend(crate::later::drop_for(c, t, matches!(action, Action::Trash | Action::Spam))?); }
                if let Some((folder, labels)) = folder { touched.extend(file(c, t, action, folder, labels)?); }
                match action {
                    Action::Snooze(until) => { c.execute("UPDATE threads SET snoozed_until = ? WHERE id = ?", [until, t])?; }
                    Action::Mute | Action::Unmute => { c.execute("UPDATE threads SET muted = ? WHERE id = ?", params![action == Action::Mute, t])?; }
                    Action::Archive | Action::Trash | Action::Spam | Action::NotSpam | Action::Restore | Action::MoveToInbox | Action::Unsnooze | Action::Move(_) => { c.prepare_cached("UPDATE threads SET snoozed_until = NULL WHERE id = ?")?.execute([t])?; }
                    _ => {}
                }
            }
            chosen(c, &undo.messages)?;
            Ok((undo, touched))
        })?;
        self.announce_local(touched);
        Ok(undo)
    }

    pub fn undo(&self, u: &Undo) -> Result<()> {
        let touched = self.transact(|c| {
            let mut touched = BTreeSet::new();
            let was = u.messages.iter().filter_map(|m| state_of(c, m.0).transpose()).collect::<Result<Vec<_>>>()?;
            let mut s = c.prepare_cached(&format!("UPDATE messages SET {DIRTY}, role = ?2, seen = ?3, flagged = ?4 WHERE id = ?1 AND role != 'gone' AND (role != ?2 OR seen != ?3 OR flagged != ?4) RETURNING account_id"))?;
            for (id, role, seen, flagged, folders) in &u.messages {
                if let Some(a) = set_filed(c, *id, folders)? { touched.insert(a); }
                if let Some(a) = s.query_row(params![id, role, seen, flagged], |r| r.get::<_, i64>(0)).optional()? { touched.insert(a); }
            }
            for (id, until, muted) in &u.threads { c.prepare_cached("UPDATE threads SET snoozed_until = ?, muted = ? WHERE id = ?")?.execute(params![until, muted, id])?; }
            crate::later::restore(c, &u.reminders)?;
            chosen(c, &was)?;
            Ok(touched)
        })?;
        self.announce_local(touched);
        Ok(())
    }

    pub(crate) fn announce_local(&self, accounts: impl IntoIterator<Item = i64>) {
        self.emit(Event::Changed);
        for account_id in accounts { self.emit(Event::LocalChange { account_id }); }
    }

    /// Snoozes that are over go back to the top of the inbox. Returns them.
    pub fn wake_snoozed(&self, now: i64) -> Result<Vec<i64>> {
        let ids: Vec<i64> = {
            let c = self.write();
            let mut s = c.prepare_cached("UPDATE threads SET snoozed_until = NULL, bumped_at = ?1 WHERE snoozed_until <= ?1 RETURNING id")?;
            let v = s.query_map([now], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            v
        };
        if !ids.is_empty() { self.emit(Event::Changed); }
        Ok(ids)
    }

    /// Always sort this sender's mail here; `None` goes back to automatic.
    pub fn set_sender_category(&self, email: &str, category: Option<Category>) -> Result<()> {
        self.write().execute("INSERT INTO contacts (email, name, category) VALUES (?, '', ?) ON CONFLICT(email) DO UPDATE SET category = excluded.category", params![email.to_lowercase(), category])?;
        self.emit(Event::Changed);
        Ok(())
    }

    // ----------------------------------------------------------------- sync

    pub fn dirty(&self, account_id: i64) -> Result<Vec<DirtyMessage>> {
        let c = self.write();
        let mut s = c.prepare_cached("SELECT id, folder_id, uid, message_id, role, seen, flagged, dirty, COALESCE((SELECT uid_validity FROM folders f WHERE f.id = folder_id), validity), traced, erasing FROM messages WHERE account_id = ? AND dirty != 0")?;
        let mut v: Vec<DirtyMessage> = s.query_map([account_id], |r| Ok(DirtyMessage { filed: vec![], id: r.get(0)?, folder_id: r.get(1)?, uid: r.get(2)?, message_id: r.get(3)?, role: r.get(4)?, seen: r.get(5)?, flagged: r.get(6)?, version: r.get(7)?, validity: r.get(8)?, traced: r.get::<_, i64>(9)? > 0, doubtful: r.get::<_, i64>(9)? > 1, erasing: r.get(10)? }))?.collect::<rusqlite::Result<_>>()?;
        let mut s = c.prepare_cached("SELECT folder_id, change FROM filed WHERE message_id = ? ORDER BY 1")?;
        for m in &mut v { m.filed = s.query_map([m.id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?; }
        Ok(v)
    }
    /// The server now matches `version`. What is to be deleted for good stays pending until [`Store::purged`]. Does nothing if the user changed the message again since.
    pub fn clear_dirty(&self, id: i64, version: i64) -> Result<()> {
        self.transact(|c| {
            if c.execute("UPDATE messages SET dirty = 0 WHERE id = ? AND dirty = ? AND role != 'gone'", [id, version])? == 0 { return Ok(()); }
            c.prepare_cached("DELETE FROM filed WHERE message_id = ? AND change < 0")?.execute([id])?;
            c.prepare_cached("UPDATE filed SET change = 0 WHERE message_id = ? AND change != 0")?.execute([id])?;
            Ok(())
        })
    }
    /// Record where a message is after moving it. `uid` is `None` while the new number is unknown.
    pub fn set_position(&self, id: i64, folder_id: i64, uid: Option<u32>) -> Result<()> {
        self.set_place(id, folder_id, uid, None)
    }
    /// The same with the UIDVALIDITY of the folder, which is the only record of it for one that is never read, like the bin.
    pub fn set_place(&self, id: i64, folder_id: i64, uid: Option<u32>, validity: Option<u32>) -> Result<()> {
        self.write().execute("UPDATE messages SET folder_id = ?, uid = ?, validity = ? WHERE id = ?", params![folder_id, uid, validity, id])?;
        Ok(())
    }
    /// The same for one that was found by its id, and only that.
    pub fn set_found(&self, id: i64, folder_id: i64, uid: u32, validity: Option<u32>) -> Result<()> {
        self.write().execute(&format!("UPDATE messages SET folder_id = ?, uid = ?, validity = ?, {FOUND} WHERE id = ?"), params![folder_id, uid, validity, id])?;
        Ok(())
    }
    /// The same for one that the server was asked about for another wish. False if it was deleted for good meanwhile: then a place outside the bins says that
    /// somebody has saved it, and it has to be looked for anew.
    pub fn found_shown(&self, id: i64, folder_id: i64, uid: u32, validity: Option<u32>) -> Result<bool> {
        Ok(self.write().execute(&format!("UPDATE messages SET folder_id = ?, uid = ?, validity = ?, {FOUND} WHERE id = ? AND role != 'gone'"), params![folder_id, uid, validity, id])? > 0)
    }
    /// Before the server is asked to erase these for good, so that this is known even if the answer never comes.
    pub fn erasing(&self, ids: &[i64], on: bool) -> Result<()> {
        self.transact(|c| { for id in ids { c.prepare_cached("UPDATE messages SET erasing = ? WHERE id = ?")?.execute(params![on, id])?; } Ok(()) })
    }
    pub fn set_copying(&self, account_id: i64, what: &Copying) -> Result<()> {
        if *what != Copying::default() { return self.set_setting(&copying_key(account_id), what); }
        self.write().execute("DELETE FROM settings WHERE key = ?", [copying_key(account_id)])?;
        Ok(())
    }
    /// Damaged means that nothing is known.
    pub fn copying(&self, account_id: i64) -> Copying { self.setting(&copying_key(account_id)).ok().flatten().unwrap_or_default() }
    /// About to be deleted for good, but found where nobody deletes it. So it stays, is shown there, and the person is told.
    pub fn rescued(&self, id: i64, folder: &Folder, uid: u32) -> Result<()> {
        self.stays(id, folder, uid)?;
        self.told_rescued(folder.account_id, folder.id)
    }
    /// The same without a word to the person.
    pub fn stays(&self, id: i64, folder: &Folder, uid: u32) -> Result<()> {
        self.transact(|c| { let flags = c.query_row("SELECT seen, flagged FROM messages WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?)))?; crate::folders::rescue(c, id, (folder.id, folder.role), uid, flags) })
    }
    /// Mail of a folder that is in none, but may have labels. False if the user changed it again since.
    pub fn into_archive(&self, id: i64, version: i64) -> Result<bool> { Ok(self.write().execute("UPDATE messages SET role = 'archive' WHERE id = ? AND dirty = ? AND role = 'folder'", [id, version])? > 0) }
    pub(crate) fn told_rescued(&self, account_id: i64, folder: i64) -> Result<()> {
        let (role, name): (Role, String) = self.write().query_row("SELECT role, name FROM folders WHERE id = ?", [folder], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let name = role.name().map_or(name, String::from);
        let why = t!("it is in “{name}” and stays there");
        self.emit(Event::Refused { account_id, text: n!(1usize, "The mail server did not accept a change to {n} message: {why}", "The mail server did not accept a change to {n} messages: {why}") });
        Ok(())
    }
    /// Clean messages of this folder with a known UID. Dirty ones are left out so the server cannot overwrite a pending change.
    pub fn placed(&self, folder_id: i64) -> Result<Vec<PlacedMessage>> {
        let c = self.write();
        let mut s = c.prepare_cached("SELECT id, uid, message_id, seen, flagged FROM messages WHERE folder_id = ? AND uid IS NOT NULL AND dirty = 0")?;
        let v = s.query_map([folder_id], |r| Ok(PlacedMessage { id: r.get(0)?, uid: r.get(1)?, message_id: r.get(2)?, seen: r.get(3)?, flagged: r.get(4)? }))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
    /// Every UID stored for this folder, dirty or not.
    pub fn known_uids(&self, folder_id: i64) -> Result<std::collections::HashSet<u32>> {
        let c = self.write();
        let mut s = c.prepare_cached("SELECT uid FROM messages WHERE folder_id = ? AND uid IS NOT NULL")?;
        let v = s.query_map([folder_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
    /// Already stored at a known place in any folder of the account? A label is not a place.
    pub fn has_message(&self, account_id: i64, message_id: &str) -> Result<bool> {
        Ok(self.write().query_row("SELECT EXISTS (SELECT 1 FROM messages WHERE account_id = ? AND message_id = ? AND uid IS NOT NULL AND folder_id NOT IN (SELECT id FROM folders WHERE kind = 'label'))", params![account_id, message_id], |r| r.get(0))?)
    }
    /// Flags changed in another mail app.
    pub fn set_server_flags(&self, id: i64, seen: bool, flagged: bool) -> Result<()> {
        self.write().execute("UPDATE messages SET seen = ?, flagged = ? WHERE id = ? AND dirty = 0", params![seen, flagged, id])?;
        Ok(())
    }
    /// Another mail app moved it. `folder` with the UIDVALIDITY that `uid` was found under.
    pub fn moved_elsewhere(&self, id: i64, folder: &Folder, uid: u32) -> Result<()> {
        self.transact(|c| {
            if c.execute(&format!("UPDATE messages SET folder_id = ?, uid = ?, validity = ?, {FOUND}, role = ? WHERE id = ? AND dirty = 0"), params![folder.id, uid, folder.uid_validity, folder.role, id])? > 0 { crate::folders::refile(c, id, folder.role, Some(folder.id))?; }
            Ok(())
        })
    }
    /// It is gone from the server.
    pub fn removed_elsewhere(&self, id: i64) -> Result<()> {
        self.write().execute("DELETE FROM messages WHERE id = ? AND dirty = 0", [id])?;
        Ok(())
    }
    /// Forget what has been in the trash or among spam for a month (locally only) and conversations with nothing left in them.
    /// Not with POP: no server has another copy of that.
    pub fn prune(&self) -> Result<()> {
        self.transact(|c| {
            // Those that were there when Ugot began to note it.
            let since: Option<i64> = c.query_row("SELECT CAST(value AS INTEGER) FROM settings WHERE key = 'binned_since'", [], |r| r.get(0)).optional()?;
            if let Some(since) = since.filter(|s| *s < now_ms() - 30 * 86_400_000) {
                c.execute("UPDATE messages SET binned_at = ? WHERE role IN ('trash', 'spam') AND binned_at IS NULL", [since])?;
                c.execute("DELETE FROM settings WHERE key = 'binned_since'", [])?;
            }
            c.execute("DELETE FROM messages WHERE role IN ('trash', 'spam') AND dirty = 0 AND traced >= 0 AND binned_at < ? AND account_id NOT IN (SELECT id FROM accounts WHERE json_extract(settings, '$.protocol') = 'pop')", [now_ms() - 30 * 86_400_000])?;
            c.execute("DELETE FROM blind WHERE sent_at < ? AND NOT EXISTS (SELECT 1 FROM messages m WHERE m.account_id = blind.account_id AND m.message_id = blind.message_id)", [now_ms() - 30 * 86_400_000])?;
            c.execute("DELETE FROM threads WHERE NOT EXISTS (SELECT 1 FROM messages m WHERE m.thread_id = threads.id)", [])?;
            Ok(())
        })
    }

    // --------------------------------------------------------------- drafts

    pub fn drafts(&self) -> Result<Vec<Draft>> {
        let c = self.read();
        let mut s = c.prepare_cached("SELECT id, json FROM drafts ORDER BY updated_at DESC")?;
        let rows: Vec<(i64, String)> = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        rows.into_iter().map(|(id, j)| Ok(Draft { id, ..serde_json::from_str(&j)? })).collect()
    }
    /// Insert (id 0) or replace. Returns the id.
    pub fn save_draft(&self, d: &Draft) -> Result<i64> {
        let d = Draft { updated_at: now_ms(), ..d.clone() };
        let id = self.write().query_row("INSERT INTO drafts (id, account_id, json, author, updated_at) VALUES (NULLIF(?, 0), ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET account_id = excluded.account_id, json = excluded.json, updated_at = excluded.updated_at RETURNING id",
            params![d.id, d.account_id, serde_json::to_string(&d)?, d.author, d.updated_at], |r| r.get(0))?;
        self.emit(Event::Changed);
        Ok(id)
    }
    pub fn delete_draft(&self, id: i64) -> Result<()> {
        self.write().execute("DELETE FROM drafts WHERE id = ?", [id])?;
        self.emit(Event::Changed);
        Ok(())
    }

    // --------------------------------------------------------------- outbox

    /// Queue for sending and drop the saved draft. Only the user's own click may
    /// lead here: AI and MCP code must stop at `save_draft`.
    pub fn enqueue(&self, d: &Draft, send_at: i64) -> Result<i64> { self.queue(d, send_at, None) }
    pub(crate) fn queue(&self, d: &Draft, send_at: i64, planned: Option<i64>) -> Result<i64> {
        let all: Vec<&String> = d.to.iter().chain(&d.cc).chain(&d.bcc).collect();
        if all.is_empty() { return Err(Error::Invalid(t!("Add at least one recipient").into())); }
        if let Some(bad) = all.iter().find(|a| !valid_email(a)) { return Err(Error::Invalid(t!("\"{bad}\" is not an email address"))); }
        let email = self.account(d.account_id)?.ok_or_else(|| Error::Invalid(t!("Choose an account to send from").into()))?.email;
        let mut rnd = [0u8; 16];
        getrandom::fill(&mut rnd).map_err(|e| Error::Invalid(e.to_string()))?;
        let message_id = format!("<{}@{}>", rnd.iter().map(|b| format!("{b:02x}")).collect::<String>(), email.rsplit('@').next().unwrap_or("ugot"));
        let id = self.transact(|c| {
            c.execute("INSERT INTO outbox (account_id, json, message_id, send_at, planned) VALUES (?, ?, ?, ?, ?)", params![d.account_id, serde_json::to_string(d)?, message_id, send_at, planned])?;
            let id = c.last_insert_rowid();
            c.execute("DELETE FROM drafts WHERE id = ?", [d.id])?;
            Ok(id)
        })?;
        self.emit(Event::Outbox);
        self.emit(Event::Changed);
        Ok(id)
    }
    pub fn outbox(&self) -> Result<Vec<OutboxItem>> { outbox_rows(&self.read(), "SELECT id, json, message_id, send_at, status, error, planned FROM outbox ORDER BY send_at", []) }
    /// Claim everything due, each item exactly once. What is too late for the time the user chose waits for their word.
    pub fn claim_due(&self, now: i64) -> Result<Vec<OutboxItem>> {
        self.hold_late(now)?;
        outbox_rows(&self.write(), "UPDATE outbox SET status = 'sending' WHERE status = 'queued' AND send_at <= ? RETURNING id, json, message_id, send_at, status, error, planned", [now])
    }
    pub fn next_send_at(&self) -> Result<Option<i64>> { Ok(self.read().query_row("SELECT MIN(send_at) FROM outbox WHERE status = 'queued'", [], |r| r.get(0))?) }
    pub fn sent(&self, id: i64) -> Result<()> { self.has_left(id, None).map(drop) }
    /// The same, when Ugot itself has to put a copy in Sent. It is kept from the same moment on, so that nothing can come between. Returns its number.
    pub fn sent_unfiled(&self, id: i64, raw: &[u8]) -> Result<Option<i64>> { self.has_left(id, Some(raw)) }
    fn has_left(&self, id: i64, raw: Option<&[u8]>) -> Result<Option<i64>> {
        let copy = self.transact(|c| {
            let row: Option<(String, String)> = c.query_row("DELETE FROM outbox WHERE id = ? RETURNING json, message_id", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            let Some((d, message_id)) = row else { return Ok(None) };
            let d: Draft = serde_json::from_str(&d)?;
            crate::people::sent(c, &d, &message_id)?;
            crate::later::sent(c, &d, &message_id, now_ms())?;
            let Some(raw) = raw else { return Ok(None) };
            c.execute("INSERT INTO unfiled (account_id, message_id, subject, raw) VALUES (?, ?, ?, ?)", params![d.account_id, message_id, d.subject, raw])?;
            Ok(Some(c.last_insert_rowid()))
        })?;
        self.emit(Event::Changed);
        Ok(copy)
    }
    /// What was sent and is not in Sent yet, oldest first.
    pub fn unfiled(&self) -> Result<Vec<i64>> {
        let c = self.read();
        let mut s = c.prepare_cached("SELECT id FROM unfiled ORDER BY id")?;
        let v = s.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
    /// The same to be listed, without reading what may be many megabytes: the message with only its beginning, and its size.
    pub fn unfiled_heads(&self) -> Result<Vec<(i64, Unfiled, usize)>> {
        let c = self.read();
        let mut s = c.prepare_cached("SELECT id, account_id, message_id, subject, substr(raw, 1, 65536), length(raw) FROM unfiled ORDER BY id")?;
        let v = s.query_map([], |r| Ok((r.get(0)?, Unfiled { account_id: r.get(1)?, message_id: r.get(2)?, subject: r.get(3)?, raw: r.get(4)? }, r.get::<_, i64>(5)? as usize)))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
    pub fn unfiled_copy(&self, id: i64) -> Result<Option<Unfiled>> {
        Ok(self.write().query_row("SELECT account_id, message_id, subject, raw FROM unfiled WHERE id = ?", [id], |r| Ok(Unfiled { account_id: r.get(0)?, message_id: r.get(1)?, subject: r.get(2)?, raw: r.get(3)? })).optional()?)
    }
    /// For one whose copy could not be written down when it was sent.
    pub fn keep_unfiled(&self, c: &Unfiled) -> Result<i64> {
        let w = self.write();
        w.execute("INSERT INTO unfiled (account_id, message_id, subject, raw, told) VALUES (?, ?, ?, ?, 1)", params![c.account_id, c.message_id, c.subject, c.raw])?;
        Ok(w.last_insert_rowid())
    }
    /// It is in Sent now.
    pub fn filed_copy(&self, id: i64) -> Result<()> { self.write().execute("DELETE FROM unfiled WHERE id = ?", [id])?; Ok(()) }
    /// True the first time: then the person has to hear of it.
    pub fn tell_unfiled(&self, id: i64) -> Result<bool> { Ok(self.write().execute("UPDATE unfiled SET told = 1 WHERE id = ? AND NOT told", [id])? > 0) }
    pub fn send_failed(&self, id: i64, error: &str) -> Result<()> {
        self.write().execute("UPDATE outbox SET status = 'failed', error = ? WHERE id = ?", params![error, id])?;
        self.emit(Event::Changed);
        Ok(())
    }
    /// Take a message back, unless it is already leaving. It is among the drafts then, so nothing of it is lost if nobody saves it.
    pub fn cancel_send(&self, id: i64) -> Result<Option<Draft>> {
        let d = self.transact(|c| {
            let j: Option<String> = c.query_row("DELETE FROM outbox WHERE id = ? AND status != 'sending' RETURNING json", [id], |r| r.get(0)).optional()?;
            let Some(j) = j else { return Ok(None) };
            let d = Draft { id: 0, updated_at: now_ms(), ..serde_json::from_str(&j)? };
            c.execute("INSERT INTO drafts (account_id, json, author, updated_at) VALUES (?, ?, ?, ?)", params![d.account_id, serde_json::to_string(&d)?, d.author, d.updated_at])?;
            Ok(Some(Draft { id: c.last_insert_rowid(), ..d }))
        })?;
        self.emit(Event::Changed);
        Ok(d)
    }
    /// At startup: a send cut off by a crash may have gone out, so say so rather than risk sending twice.
    pub fn recover_outbox(&self) -> Result<()> {
        self.write().execute("UPDATE outbox SET status = 'failed', error = ?1 WHERE status = 'sending'", [crate::lang::mark("Interrupted while sending. It may have been sent, so check Sent before trying again.")])?;
        Ok(())
    }
}

fn outbox_rows(c: &Connection, sql: &str, p: impl rusqlite::Params) -> Result<Vec<OutboxItem>> {
    let mut s = c.prepare_cached(sql)?;
    let rows: Vec<(i64, String, String, i64, SendStatus, Option<String>, Option<i64>)> = s.query_map(p, |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?.collect::<rusqlite::Result<_>>()?;
    rows.into_iter().map(|(id, j, message_id, send_at, status, error, planned)| Ok(OutboxItem { id, draft: serde_json::from_str(&j)?, message_id, send_at, planned, status, error })).collect()
}

/// The folder to file into, and whether it is a label. All conversations have to be of its account.
fn target(c: &Connection, folder: i64, threads: &[i64]) -> Result<(i64, bool)> {
    let (account, name, labels, closed): (i64, String, bool, bool) = c.query_row("SELECT f.account_id, f.name, a.labels OR f.kind = 'label', f.kind = 'closed' FROM folders f JOIN accounts a ON a.id = f.account_id WHERE f.id = ? AND f.role = 'folder' AND f.change != 'delete'", [folder], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .optional()?.ok_or_else(|| Error::Invalid(t!("That folder is gone").into()))?;
    if closed { return Err(Error::Invalid(t!("Nothing can be moved into {name}"))); }
    for t in threads {
        if c.query_row("SELECT account_id FROM threads WHERE id = ?", [t], |r| r.get::<_, i64>(0)).optional()?.is_some_and(|a| a != account) { return Err(Error::Invalid(t!("{name} is in another account. Mail can only move within its own account"))); }
    }
    // Proton does not have such mail yet, only its Bridge, so there is nothing to put a label on.
    if labels { for t in threads { if c.query_row("SELECT EXISTS (SELECT 1 FROM messages m JOIN folders f ON f.id = m.folder_id WHERE m.thread_id = ? AND m.role = 'folder' AND f.kind = 'closed')", [t], |r| r.get(0))? { return Err(Error::Invalid(t!("Move it into a folder first").into())); } } }
    Ok((folder, labels))
}
fn filed(c: &Connection, message: i64) -> Result<BTreeSet<i64>> {
    let mut s = c.prepare_cached("SELECT folder_id FROM filed WHERE message_id = ? AND change >= 0")?;
    let v = s.query_map([message], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(v)
}
/// How a message is now, for [`Undo`].
pub(crate) fn state_of(c: &Connection, id: i64) -> Result<Option<Before>> {
    let r = c.query_row("SELECT role, seen, flagged FROM messages WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
    Ok(match r { Some((role, seen, flagged)) => Some((id, role, seen, flagged, filed(c, id)?)), None => None })
}
/// Once the person has put a message somewhere, it no longer matters where Ugot had sent it before. Read or starred is no such choice.
fn chosen(c: &Connection, was: &[Before]) -> Result<()> {
    let notes: Vec<(String, String)> = c.prepare_cached("SELECT key, value FROM settings WHERE key LIKE 'copying:%'")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    for (key, note) in notes {
        // With IMAP it names the copy, and that stays true.
        let Some(mut n) = serde_json::from_str::<Copying>(&note).ok().filter(|n| n.from == 0) else { continue };
        for x in &mut n.all {
            let Some(b) = was.iter().find(|b| b.0 == x.0) else { continue };
            if state_of(c, b.0)?.is_some_and(|s| (s.1, &s.4) != (b.1, &b.4)) { x.2 = None; }
        }
        c.execute("UPDATE settings SET value = ? WHERE key = ?", params![serde_json::to_string(&n)?, key])?;
    }
    Ok(())
}
/// Makes these the folders of a message. Of labels the differences are kept for the server; it does no harm to tell it twice.
fn set_filed(c: &Connection, message: i64, want: &BTreeSet<i64>) -> Result<Option<i64>> {
    let have = filed(c, message)?;
    if have == *want { return Ok(None); }
    let account = c.prepare_cached(&format!("UPDATE messages SET {DIRTY} WHERE id = ? RETURNING account_id"))?.query_row([message], |r| r.get(0)).optional()?;
    let Some(account) = account else { return Ok(None) };
    let label = |f: i64| -> Result<bool> { Ok(c.prepare_cached("SELECT a.labels OR f.kind = 'label' FROM folders f JOIN accounts a ON a.id = f.account_id WHERE f.id = ?")?.query_row([f], |r| r.get(0)).optional()?.unwrap_or(false)) };
    for f in have.difference(want) {
        if label(*f)? { c.execute("UPDATE filed SET change = -1 WHERE message_id = ? AND folder_id = ?", [message, *f])?; } else { c.execute("DELETE FROM filed WHERE message_id = ? AND folder_id = ?", [message, *f])?; }
    }
    // The folder may be gone by now.
    for f in want.difference(&have) { c.execute("INSERT INTO filed (folder_id, message_id, change) SELECT id, ?1, ?2 FROM folders WHERE id = ?3 ON CONFLICT DO UPDATE SET change = excluded.change", params![message, i64::from(label(*f)?), f])?; }
    Ok(Some(account))
}
/// Files one conversation. Your own answers stay in Sent, and what is in the trash stays there, unless there is nothing else.
fn file(c: &Connection, thread: i64, action: Action, folder: i64, labels: bool) -> Result<Vec<i64>> {
    let all: Vec<(i64, Role)> = { let mut s = c.prepare_cached("SELECT id, role FROM messages WHERE thread_id = ? AND role != 'gone'")?; let v = s.query_map([thread], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?; v };
    let has = |f: &dyn Fn(Role) -> bool| all.iter().any(|m| f(m.1));
    let chosen: Vec<(i64, Role)> = all.iter().copied().filter(|(_, r)| if labels { *r != Role::Trash || !has(&|r| r != Role::Trash) } else if has(&|r| !matches!(r, Role::Sent | Role::Trash)) { !matches!(r, Role::Sent | Role::Trash) } else if has(&|r| r == Role::Trash) { *r == Role::Trash } else { true }).collect();
    // Labels beside folders stay on a message that moves.
    let tags: BTreeSet<i64> = { let mut s = c.prepare_cached("SELECT f.id FROM folders f JOIN threads t ON t.account_id = f.account_id WHERE t.id = ? AND f.kind = 'label'")?; let v = s.query_map([thread], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?; v };
    let mut touched = vec![];
    for (id, role) in chosen {
        let mut want = filed(c, id)?;
        let to = match action {
            Action::Move(_) if labels => { want.insert(folder); if matches!(role, Role::Inbox | Role::Trash) { Role::Archive } else { role } }
            Action::Move(_) => { want.retain(|f| tags.contains(f)); want.insert(folder); Role::Folder }
            // Without labels there is nothing to add a second folder to, so this is a move as well.
            Action::Label(_) if !labels => { want.retain(|f| tags.contains(f)); want.insert(folder); Role::Folder }
            Action::Label(_) => { want.insert(folder); role }
            // On Proton a message can be nowhere but under a label. Then it goes to the archive.
            _ => { want.remove(&folder); if role == Role::Folder && (!labels || c.query_row("SELECT folder_id IS ? FROM messages WHERE id = ?", [folder, id], |r| r.get(0))?) { Role::Archive } else { role } }
        };
        touched.extend(set_filed(c, id, &want)?);
        if to != role { touched.push(c.prepare_cached(&format!("UPDATE messages SET {DIRTY}, role = ? WHERE id = ? RETURNING account_id"))?.query_row(params![to, id], |r| r.get(0))?); }
    }
    Ok(touched)
}

pub fn valid_email(s: &str) -> bool {
    let Some((l, d)) = s.split_once('@') else { return false };
    !l.is_empty() && d.contains('.') && !d.starts_with('.') && !d.ends_with('.') && !s.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | ',' | ';' | '"')) && !d.contains('@')
}
