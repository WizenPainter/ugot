//! What the services of calendars and the database have to say to each other. Nothing here reaches the network.
//!
//! A change made here goes up first, and then what is new comes down. Where both changed the same event the service wins, and the
//! user is told which one it was.

use super::{store::{add_calendar, from_found, keeps_here, load, new_uid, next_color, put, Own, Row, Time}, *};
use crate::{now_ms, Error, Event, Result, Store};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};

/// Where calendars come from. `secret` is the name of the key in the keychain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source { pub id: i64, pub origin: Origin, pub account_id: Option<i64>, pub title: String, pub address: String, pub username: String, pub secret: String, pub mails: bool, pub checked_at: Option<i64>,
    /// Why it does not work now.
    pub error: Option<String> }
impl Source { /// Where the permission to share is kept, apart from the one for the calendars.
    pub fn sharing_key(&self) -> String { format!("{}:share", self.secret) } }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote { pub remote_id: String, pub name: String, pub color: Option<u32>, pub writable: bool }

/// Something that a service has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item { pub remote_id: String, pub etag: String, pub raw: Option<String>, pub what: What }
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    /// `whole`: with every single time that differs. Otherwise those come one by one.
    Event { found: Found, whole: bool },
    /// One time of the event `of`.
    Time { of: String, original_start: i64, entry: Entry },
    Gone,
}

/// A change that has to go up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Push {
    pub id: i64, pub uid: String,
    /// `None` when it is not there yet.
    pub remote_id: Option<String>, pub etag: String, pub raw: Option<String>,
    pub entry: Entry, pub times: Vec<PushTime>, pub gone: bool,
    /// Something of the event itself changed, not only of some of its times.
    pub dirty: bool,
    /// The service should mail the guests. Only ever so because the user pressed the button that says it.
    pub tell: bool,
    /// What was sent of it and never answered, and what is about to be sent.
    pub sent: Vec<Found>,
    seen: (i64, Vec<(i64, i64)>),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushTime { pub moved: Moved, pub remote_id: Option<String>, pub etag: String, pub dirty: bool, pub tell: bool }
impl Push { pub fn found(&self) -> Found { Found { uid: self.uid.clone(), entry: self.entry.clone(), times: self.times.iter().map(|t| t.moved.clone()).collect() } } }

fn push(r: Row) -> Push {
    let seen = (r.dirty, r.times.iter().map(|t| (t.moved.original_start, t.dirty)).collect());
    Push { id: r.id, uid: r.uid, remote_id: r.remote_id, etag: r.etag, raw: r.raw, gone: r.gone, dirty: r.dirty != 0, tell: r.tell != 0, sent: vec![], seen,
        times: r.times.into_iter().map(|t| PushTime { moved: t.moved, remote_id: t.remote_id, etag: t.etag, dirty: t.dirty != 0, tell: t.tell != 0 }).collect(), entry: r.entry }
}

/// Puts what the service has over what is here. Guests that it was never told about stay.
fn over(c: &Connection, calendar: i64, old: Option<Row>, i: &Item, found: &Found, whole: bool) -> Result<()> {
    let mut new = from_found(found, calendar);
    (new.remote_id, new.etag, new.raw) = (Some(i.remote_id.clone()), i.etag.clone(), i.raw.clone());
    if whole { for t in &mut new.times { t.remote_id = Some(String::new()) } }
    if let Some(o) = old {
        new.id = o.id;
        let keep = |new: &mut Entry, old: &Entry| if old.guests_here && !new.draft.guests.iter().any(|g| !g.organizer) { new.draft.guests = old.draft.guests.clone(); new.guests_here = true };
        keep(&mut new.entry, &o.entry);
        for t in &mut new.times { keep(&mut t.moved.entry, &o.at(t.moved.original_start)) }
        if !whole {
            // Those that the rule does not have any more are gone with it.
            let probe = new.probe();
            new.times = o.times.into_iter().filter(|t| probe.has(t.moved.original_start)).collect();
        }
    }
    put(c, &new).map(|_| ())
}
fn row_of(c: &Connection, calendar: i64, remote: &str) -> Result<Option<Row>> {
    let id: Option<i64> = c.prepare_cached("SELECT id FROM events WHERE calendar_id = ? AND remote_id = ?")?.query_row(params![calendar, remote], |r| r.get(0)).optional()?;
    id.map_or(Ok(None), |id| load(c, id))
}
/// One thing that came from the service. True when anything is different now.
fn take(c: &Connection, calendar: i64, i: &Item) -> Result<bool> {
    let old = row_of(c, calendar, &i.remote_id)?;
    match &i.what {
        What::Gone => match old {
            // Changed here and not told yet: the upload finds out, and the user hears about it.
            Some(o) if o.busy() && !o.gone => Ok(false),
            Some(o) => { c.execute("DELETE FROM events WHERE id = ?", [o.id])?; Ok(true) }
            // One time of a series, by its own name.
            None => Ok(c.execute("DELETE FROM event_times WHERE dirty = 0 AND remote_id = ?1 AND remote_id != '' AND event_id IN (SELECT id FROM events WHERE calendar_id = ?2)", params![i.remote_id, calendar])? > 0),
        },
        What::Event { found, whole } => {
            let old = match old {
                Some(o) => Some(o),
                // It arrived there although no answer came back.
                None => {
                    let id: Option<i64> = c.prepare_cached("SELECT id FROM events WHERE calendar_id = ? AND uid = ? AND remote_id IS NULL AND dirty != 0")?.query_row(params![calendar, found.uid], |r| r.get(0)).optional()?;
                    // With another answer than the user's it is no echo, but the invitation as the server itself has it: see `one_copy`.
                    let own = Own::load(c)?;
                    let echo = |r: &Row| own.hosts(&r.entry) || own.answer(&r.entry) == own.answer(&found.entry);
                    match id.map(|id| load(c, id)).transpose()?.flatten().filter(echo).map(|r| r.id) { Some(id) => { c.execute("UPDATE events SET remote_id = ?, etag = ?, raw = ? WHERE id = ?", params![i.remote_id, i.etag, i.raw, id])?; load(c, id)? } None => None }
                }
            };
            if old.as_ref().is_some_and(|o| o.busy() || o.etag == i.etag && !i.etag.is_empty() && !known::doubted(o)) { return Ok(false) }
            if old.as_ref().is_some_and(|o| o.raw.is_some() && o.raw == i.raw && !known::doubted(o)) { c.execute("UPDATE events SET etag = ? WHERE id = ?", params![i.etag, old.map_or(0, |o| o.id)])?; return Ok(false) }
            let new = old.is_none();
            over(c, calendar, old, i, found, *whole)?;
            if new { super::invitations::one_copy(c, calendar, &found.uid)? }
            Ok(true)
        }
        What::Time { of, original_start, entry } => {
            let Some(mut r) = row_of(c, calendar, of)? else {
                // Invited to this one time only.
                if entry.cancelled { return Ok(false) }
                over(c, calendar, old, i, &Found { uid: ics::alone(of, *original_start), entry: entry.clone(), times: vec![] }, true)?;
                return Ok(true)
            };
            let mut entry = entry.clone();
            entry.draft.calendar_id = calendar;
            // Cancelled ones come without their details.
            if entry.cancelled { entry = Entry { cancelled: true, ..r.at(*original_start) } }
            let new = Time { moved: Moved { original_start: *original_start, entry }, remote_id: Some(i.remote_id.clone()), etag: i.etag.clone(), dirty: 0, tell: 0 };
            match r.times.iter_mut().find(|t| t.moved.original_start == *original_start) {
                Some(t) if t.dirty != 0 || *t == new => return Ok(false),
                Some(t) => { let old = std::mem::replace(t, new); if old.moved.entry.guests_here && t.moved.entry.draft.guests.is_empty() { t.moved.entry.draft.guests = old.moved.entry.draft.guests; t.moved.entry.guests_here = true } }
                None => { r.times.push(new); r.times.sort_by_key(|t| t.moved.original_start) }
            }
            put(c, &r)?;
            Ok(true)
        }
    }
}

const SOURCE: &str = "SELECT id, origin, account_id, title, address, username, secret, mails, checked_at, error FROM calendar_sources";
fn source(r: &rusqlite::Row) -> rusqlite::Result<Source> { Ok(Source { id: r.get(0)?, origin: r.get(1)?, account_id: r.get(2)?, title: r.get(3)?, address: r.get(4)?, username: r.get(5)?, secret: r.get(6)?, mails: r.get(7)?, checked_at: r.get(8)?, error: r.get(9)? }) }

impl Store {
    pub fn calendar_sources(&self) -> Result<Vec<Source>> { Ok(self.read().prepare_cached(&format!("{SOURCE} ORDER BY id"))?.query_map([], source)?.collect::<rusqlite::Result<_>>()?) }
    pub fn calendar_source(&self, id: i64) -> Result<Option<Source>> { Ok(self.read().prepare_cached(&format!("{SOURCE} WHERE id = ?"))?.query_row([id], source).optional()?) }
    /// The one that is here already, or a new one. `id`, `checked_at` and `error` of `s` say nothing.
    pub fn save_calendar_source(&self, s: &Source) -> Result<Source> {
        let id = self.transact(|c| {
            let there: Option<i64> = c.query_row("SELECT id FROM calendar_sources WHERE origin = ? AND account_id IS ? AND address = ? AND lower(username) = lower(?) AND (origin != 'link' OR secret = ?)", params![s.origin, s.account_id, s.address, s.username, s.secret], |r| r.get(0)).optional()?;
            if let Some(id) = there { c.execute("UPDATE calendar_sources SET title = ?, secret = ?, mails = ?, error = NULL WHERE id = ?", params![s.title, s.secret, s.mails, id])?; return Ok(id) }
            c.execute("INSERT INTO calendar_sources (origin, account_id, title, address, username, secret, mails) VALUES (?, ?, ?, ?, ?, ?, ?)", params![s.origin, s.account_id, s.title, s.address, s.username, s.secret, s.mails])?;
            Ok(c.last_insert_rowid())
        })?;
        self.calendar_source(id)?.ok_or_else(|| Error::Invalid("that calendar source is gone".into()))
    }
    /// With its calendars, here only. What was not uploaded yet is lost, so ask `calendar_uploads` first.
    pub fn remove_calendar_source(&self, id: i64) -> Result<()> {
        self.write().execute("DELETE FROM calendar_sources WHERE id = ?", [id])?;
        self.emit(Event::Changed);
        Ok(())
    }
    pub fn calendar_checked(&self, id: i64, error: Option<&str>) -> Result<()> {
        let n = match error {
            None => self.write().execute("UPDATE calendar_sources SET checked_at = ?, error = NULL WHERE id = ?", params![now_ms(), id])?.min(0),
            Some(e) => self.write().execute("UPDATE calendar_sources SET error = ?1 WHERE id = ?2 AND error IS NOT ?1", params![e, id])?,
        };
        if n > 0 { self.emit(Event::Changed) }
        Ok(())
    }

    /// These are all the calendars that a source has now. Gives them with their ids. What the user changed in one that is gone moves to Ugot's own,
    /// and they hear about it: a server may also name one less only for a moment.
    pub fn found_calendars(&self, source: i64, all: &[Remote]) -> Result<Vec<Calendar>> {
        let mut lost: Vec<(i64, String)> = vec![];
        let changed = self.transact(|c| {
            let Some(s) = c.query_row(&format!("{SOURCE} WHERE id = ?"), [source], self::source).optional()? else { return Ok(false) };
            let mut changed = false;
            for r in all {
                let given = format!("{}|{}", r.name, r.color.map_or(String::new(), |c| format!("{c:06x}")));
                let old: Option<(i64, String, bool)> = c.query_row("SELECT id, given, writable FROM calendars WHERE source_id = ? AND remote_id = ?", params![source, r.remote_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
                match old {
                    None => { let color = match r.color { Some(x) => x, None => next_color(c)? }; c.execute("INSERT INTO calendars (source_id, origin, account_id, remote_id, name, color, writable, given) VALUES (?, ?, ?, ?, ?, ?, ?, ?)", params![source, s.origin, s.account_id, r.remote_id, r.name, color, r.writable, given])?; }
                    Some((_, g, w)) if g == given && w == r.writable => continue,
                    // Only what the user left as the service had it follows the service.
                    Some((id, g, _)) => { let (name, color) = g.rsplit_once('|').unwrap_or_default(); c.execute("UPDATE calendars SET writable = ?1, given = ?2, name = CASE WHEN name = ?3 THEN ?4 ELSE name END, color = CASE WHEN printf('%06x', color) = ?5 OR ?5 = '' THEN COALESCE(?6, color) ELSE color END WHERE id = ?7", params![r.writable, given, name, r.name, color, r.color, id])?; }
                }
                changed = true;
            }
            let keep: HashSet<&str> = all.iter().map(|r| r.remote_id.as_str()).collect();
            let mut q = c.prepare_cached("SELECT id, remote_id FROM calendars WHERE source_id = ?")?;
            let had: Vec<(i64, String)> = q.query_map([source], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            for (id, r) in had {
                if keep.contains(r.as_str()) { continue }
                let all = waiting(c, "e.calendar_id = ?", id)?;
                if !all.is_empty() { lost.push((id, c.query_row("SELECT name FROM calendars WHERE id = ?", [id], |r| r.get(0))?)) }
                for e in all { if !e.gone { take_home(c, e)? } }
                c.execute("DELETE FROM calendars WHERE id = ?", [id])?;
                changed = true;
            }
            Ok(changed)
        })?;
        if changed { self.emit(Event::Changed) }
        for (id, name) in lost { self.told_user(-id, t!("The calendar \"{name}\" is not there any more, and your last changes had not arrived in it. The events you added or changed are in the calendar of Ugot now.")) }
        let ids: HashSet<i64> = self.read().prepare_cached("SELECT id FROM calendars WHERE source_id = ?")?.query_map([source], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(self.calendars()?.into_iter().filter(|k| ids.contains(&k.id)).collect())
    }
    pub fn calendar_sync(&self, calendar: i64) -> Result<String> { Ok(self.read().query_row("SELECT sync FROM calendars WHERE id = ?", [calendar], |r| r.get(0)).optional()?.unwrap_or_default()) }
    /// Everything of a calendar that the service has under a name, with the version that is here. Not those of which something is unknown.
    pub fn known_events(&self, calendar: i64) -> Result<HashMap<String, String>> { Ok(self.read().prepare_cached(&format!("SELECT remote_id, etag FROM events WHERE calendar_id = ? AND remote_id IS NOT NULL AND NOT ({})", known::DOUBT))?.query_map([calendar], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?) }

    /// What is new at the service. `all`: the names of everything that is there, so that the rest is gone. `sync` is kept for the next time.
    pub fn came_down(&self, calendar: i64, items: &[Item], all: Option<&HashSet<String>>, sync: &str) -> Result<()> {
        let changed = self.transact(|c| {
            if c.query_row("SELECT 1 FROM calendars WHERE id = ?", [calendar], |_| Ok(())).optional()?.is_none() { return Ok(false) }
            let mut changed = false;
            // Events before their single times.
            for first in [true, false] { for i in items.iter().filter(|i| matches!(i.what, What::Time { .. }) != first) { changed |= take(c, calendar, i)? } }
            if let Some(all) = all {
                let had: Vec<String> = c.prepare_cached("SELECT remote_id FROM events WHERE calendar_id = ? AND remote_id IS NOT NULL")?.query_map([calendar], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
                for r in had.into_iter().filter(|r| !all.contains(r)) { changed |= take(c, calendar, &Item { remote_id: r, etag: String::new(), raw: None, what: What::Gone })? }
            }
            c.execute("UPDATE calendars SET sync = ? WHERE id = ?", params![sync, calendar])?;
            Ok(changed)
        })?;
        if changed { self.emit(Event::Changed) }
        Ok(())
    }

    /// Changes that the service of this calendar does not have yet, oldest event first.
    pub fn calendar_uploads(&self, calendar: i64) -> Result<Vec<Push>> { Ok(waiting(&self.read(), "e.calendar_id = ?", calendar)?.into_iter().map(push).collect()) }
    /// All of a source, for a question before it is removed.
    pub fn source_uploads(&self, source: i64) -> Result<usize> { Ok(waiting(&self.read(), "e.calendar_id IN (SELECT id FROM calendars WHERE source_id = ?)", source)?.len()) }

    /// Right before something is sent: how it is now, or `None` when nothing is left to send, because the user took it back while others were
    /// on their way. A deletion is noted as leaving, so that nobody takes the event for safe until it is known what became of it.
    pub fn about_to_send(&self, p: &Push) -> Result<Option<Push>> {
        self.transact(|c| {
            let r = waiting(c, "e.id = ?", p.id)?.pop();
            if r.as_ref().is_some_and(|r| r.gone && r.remote_id.is_some()) { set_leaving(c, p.id, true)? }
            let Some(mut p) = r.map(push) else { return Ok(None) };
            let old: Option<String> = c.query_row("SELECT sent FROM events WHERE id = ?", [p.id], |r| r.get(0))?;
            p.sent = old.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
            // Written down before anything leaves. A few are enough: each stands for a try that got no answer.
            let now = p.found();
            if !p.gone && p.sent.last() != Some(&now) {
                p.sent.push(now);
                let most = p.sent.len().saturating_sub(4);
                p.sent.drain(..most);
                c.execute("UPDATE events SET sent = ? WHERE id = ?", params![serde_json::to_string(&p.sent)?, p.id])?;
            }
            Ok(Some(p))
        })
    }
    /// A new one got this name just now. Written down at once: if Ugot ends before [`Store::went_up`], it is not made a second time.
    pub fn got_name(&self, p: &Push, remote_id: &str) -> Result<()> { self.write().execute("UPDATE events SET remote_id = ? WHERE id = ? AND remote_id IS NULL", params![remote_id, p.id])?; Ok(()) }
    /// It is there now, as `i`, whose `what` counts only where the service made more of it than was sent. What was changed meanwhile still waits.
    /// `served`: from now on the service mails the guests with every change.
    pub fn went_up(&self, p: &Push, remote_id: &str, etag: &str, raw: Option<&str>, served: bool, times: &[(i64, String, String)]) -> Result<()> {
        let mut late = None;
        let changed = self.transact(|c| {
            let Some(mut r) = load(c, p.id)? else { return Ok(false) };
            set_leaving(c, r.id, false)?;
            if p.gone && r.gone { c.execute("DELETE FROM events WHERE id = ?", [r.id])?; return Ok(false) }
            // Taken back while the deletion was on its way: it is a new one there now.
            if p.gone { let title = r.entry.draft.title.clone(); if anew(c, r, p.tell)? { late = Some(title) } return Ok(true) }
            // Only taking it back drops that wish before it is carried out.
            if !r.gone && (p.tell && r.tell == 0 || p.times.iter().any(|t| t.tell && r.times.iter().any(|x| x.moved.original_start == t.moved.original_start && x.tell == 0))) { late = Some(r.entry.draft.title.clone()) }
            (r.remote_id, r.etag) = (Some(remote_id.into()), etag.into());
            if let Some(raw) = raw { r.raw = Some(raw.into()) }
            r.dirty -= if r.dirty == p.seen.0 { r.dirty } else { 0 };
            if r.tell <= p.seen.0 { r.tell = 0 }
            if served { r.entry.served = true }
            for t in &mut r.times {
                let Some((_, was)) = p.seen.1.iter().find(|s| s.0 == t.moved.original_start) else { continue };
                if t.dirty == *was { t.dirty = 0 }
                if t.tell <= *was { t.tell = 0 }
                if *was != 0 && t.remote_id.is_none() { t.remote_id = Some(String::new()) }
                if let Some((_, id, etag)) = times.iter().find(|x| x.0 == t.moved.original_start) { (t.remote_id, t.etag) = (Some(id.clone()), etag.clone()) }
            }
            put(c, &r)?;
            Ok(true)
        })?;
        if let Some(title) = late { self.told_user(p.id, t!("The guests of \"{title}\" had already been told when you took that back. Tell them how it is now.")) }
        else if changed { self.emit(Event::Changed) }
        Ok(())
    }

    /// What the service answered is what is shown, never only what was asked for. What waits again is the user's.
    pub fn confirmed(&self, p: &Push, now: &[Item]) -> Result<()> {
        let open = self.transact(|c| {
            let mut open = false;
            for first in [true, false] { for i in now.iter().filter(|i| matches!(i.what, What::Event { .. }) == first) {
                let Some(r) = load(c, p.id)?.filter(|r| !r.gone) else { return Ok(false) };
                let asks = |e: &Entry, there: &Entry| !e.cancelled && e.draft.private && !e.unknown.contains(&known::Field::Private) && !there.draft.private;
                let origin: Origin = c.query_row("SELECT origin FROM calendars WHERE id = ?", [r.calendar_id], |r| r.get(0))?;
                let can = super::edit::keeps(origin).private;
                match &i.what {
                    What::Event { found, whole } => {
                        open |= can && (p.dirty && asks(&p.entry, &found.entry) || p.times.iter().filter(|t| t.dirty || p.dirty).any(|t| {
                            // One that the service forgot is like its series there.
                            let one = found.times.iter().find(|f| f.original_start == t.moved.original_start).map(|f| &f.entry);
                            one.or((*whole && !found.entry.without.contains(&t.moved.original_start)).then_some(&found.entry)).is_some_and(|e| asks(&t.moved.entry, e))
                        }));
                        if !r.busy() { over(c, r.calendar_id, Some(r), i, found, *whole)? }
                    }
                    What::Time { original_start, entry, .. } => {
                        open |= can && p.times.iter().any(|t| (t.dirty || p.dirty) && t.moved.original_start == *original_start && asks(&t.moved.entry, entry));
                        take(c, r.calendar_id, i)?;
                    }
                    What::Gone => {}
                }
            } }
            Ok(open)
        })?;
        let title = &p.entry.draft.title;
        if open { self.told_user(p.id, t!("\"{title}\" is not private: its calendar did not keep that. Whoever can see the calendar can read it.")) } else { self.emit(Event::Changed) }
        Ok(())
    }

    /// Both changed it, so what the service has counts, or that it has none. The user is told.
    pub fn lost_to(&self, p: &Push, theirs: Option<&Item>) -> Result<()> {
        let (title, theirs) = (&p.entry.draft.title, there(theirs));
        let text = match theirs {
            Some(_) if p.gone => t!("\"{title}\" was changed elsewhere before you deleted it here, so it is back. Delete it again if you still want to."),
            Some(_) => t!("\"{title}\" was also changed elsewhere. The version from there is shown now, and your change was not kept."),
            None => t!("\"{title}\" was deleted elsewhere, so your change to it was not kept."),
        };
        self.replaced(p, theirs, text)
    }
    /// The service does not want this change. A new event stays, in Ugot's own calendar.
    pub fn turned_down(&self, p: &Push, theirs: Option<&Item>, why: &str) -> Result<()> {
        let title = &p.entry.draft.title;
        if p.remote_id.is_none() && !p.gone {
            self.transact(|c| match load(c, p.id)? { Some(r) => take_home(c, r), None => Ok(()) })?;
            self.told_user(p.id, t!("\"{title}\" could not be added to that calendar: {why} It is in the calendar of Ugot instead."));
            return Ok(())
        }
        self.replaced(p, theirs, t!("The change to \"{title}\" was not accepted: {why}"))
    }
    fn replaced(&self, p: &Push, theirs: Option<&Item>, text: String) -> Result<()> {
        let theirs = there(theirs);
        let back = self.transact(|c| {
            let Some(r) = load(c, p.id)? else { return Ok(false) };
            let left = leaving(c, r.id)?;
            set_leaving(c, r.id, false)?;
            // Ugot deleted it itself, did not hear that it had worked, and the user took it back since. Nobody else did anything.
            if left && theirs.is_none() && !r.gone { return anew(c, r, false).map(|_| true) }
            match theirs {
                Some(Item { what: What::Event { found, whole }, .. }) => { let i = theirs.expect("it is there"); over(c, r.calendar_id, Some(Row { times: r.times.iter().filter(|t| t.dirty == 0).cloned().collect(), ..r.clone() }), i, found, *whole) }
                Some(i) => { put(c, &Row { times: r.times.iter().filter(|t| t.dirty == 0).cloned().collect(), dirty: 0, tell: 0, gone: false, ..r.clone() })?; take(c, r.calendar_id, i).map(|_| ()) }
                None => { c.execute("DELETE FROM events WHERE id = ?", [r.id])?; Ok(()) }
            }.map(|()| false)
        })?;
        if back { self.emit(Event::Changed) } else { self.told_user(p.id, text) }
        Ok(())
    }
    fn told_user(&self, id: i64, text: String) {
        self.emit(Event::Changed);
        self.emit(Event::Alert { tag: format!("calendar-{id}"), title: t!("Calendar").into(), text });
    }
}

/// Into the calendar that is only here, as if it had been written there. Somebody else's keeps its name, so that their mails find it.
fn take_home(c: &Connection, mut r: Row) -> Result<()> {
    let home: Option<i64> = c.query_row("SELECT MIN(id) FROM calendars WHERE origin = 'ugot'", [], |r| r.get(0))?;
    r.calendar_id = match home { Some(h) => h, None => add_calendar(c, "Calendar", "", None)? };
    if Own::load(c)?.hosts(&r.entry) { r.uid = new_uid(Origin::Ugot)? }
    let raw = r.raw.take();
    for e in r.times.iter_mut().map(|t| &mut t.moved.entry).chain([&mut r.entry]) { e.settle(Origin::Ugot, raw.as_deref()) }
    (r.remote_id, r.etag, r.dirty, r.tell, r.gone) = (None, String::new(), 0, 0, false);
    (r.entry.served, r.entry.guests_here, r.entry.draft.calendar_id, r.entry.online) = (false, false, r.calendar_id, None);
    for t in &mut r.times { (t.remote_id, t.etag, t.dirty, t.tell, t.moved.entry.draft.calendar_id) = (None, String::new(), 0, 0, r.calendar_id) }
    put(c, &r).map(|_| ())
}
/// Google shows what was deleted as cancelled, and others show nothing.
fn there(theirs: Option<&Item>) -> Option<&Item> { theirs.filter(|i| !matches!(i.what, What::Gone)) }
const LEAVING: &str = "calendar_leaving";
fn all_leaving(c: &Connection) -> Result<HashSet<i64>> { let s: Option<String> = c.query_row("SELECT value FROM settings WHERE key = ?", [LEAVING], |r| r.get(0)).optional()?; Ok(s.map(|s| serde_json::from_str(&s)).transpose()?.unwrap_or_default()) }
/// Whether the service was asked to delete this event, and nobody knows yet whether it did.
pub(super) fn leaving(c: &Connection, id: i64) -> Result<bool> { Ok(all_leaving(c)?.contains(&id)) }
fn set_leaving(c: &Connection, id: i64, yes: bool) -> Result<()> {
    let mut all = all_leaving(c)?;
    if if yes { !all.insert(id) } else { !all.remove(&id) } { return Ok(()) }
    c.execute("INSERT INTO settings VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![LEAVING, serde_json::to_string(&all)?])?;
    Ok(())
}
const SERVES: &str = "calendar_serves";
/// Whether the server of this calendar writes to the host of an event by itself (RFC 6638). None before it was asked.
pub(super) fn serves(c: &Connection, calendar: i64) -> Result<Option<bool>> {
    let all: Option<String> = c.query_row("SELECT value FROM settings WHERE key = ?", [SERVES], |r| r.get(0)).optional()?;
    let source: Option<i64> = c.query_row("SELECT source_id FROM calendars WHERE id = ?", [calendar], |r| r.get(0)).optional()?.flatten();
    Ok(all.map(|s| serde_json::from_str::<HashMap<i64, bool>>(&s)).transpose()?.and_then(|m| m.get(&source?).copied()))
}
impl Store {
    pub fn server_serves(&self, source: i64, yes: bool) -> Result<()> {
        self.transact(|c| {
            let old: Option<String> = c.query_row("SELECT value FROM settings WHERE key = ?", [SERVES], |r| r.get(0)).optional()?;
            let mut all: HashMap<i64, bool> = old.map(|s| serde_json::from_str(&s)).transpose()?.unwrap_or_default();
            if all.insert(source, yes) != Some(yes) { c.execute("INSERT INTO settings VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![SERVES, serde_json::to_string(&all)?])?; }
            Ok(())
        })
    }
}
/// The service has deleted it and the user wants it: it goes there as a new one. True when the guests heard only of the deletion.
fn anew(c: &Connection, mut r: Row, told: bool) -> Result<bool> {
    let origin: Origin = c.query_row("SELECT origin FROM calendars WHERE id = ?", [r.calendar_id], |r| r.get(0))?;
    let tell = r.tell != 0;
    if origin != Origin::CalDav || Own::load(c)?.hosts(&r.entry) { r.uid = new_uid(origin)? }
    meetings::again(&mut r);
    for e in r.times.iter_mut().map(|t| &mut t.moved.entry).chain([&mut r.entry]) { e.settle(origin, r.raw.as_deref()) }
    r.raw = r.raw.filter(|_| origin == Origin::CalDav);
    (r.remote_id, r.etag, r.dirty, r.tell, r.entry.served) = (None, String::new(), 1, i64::from(tell), false);
    // macOS takes no guests, so nobody has invited them again.
    let here = keeps_here(origin) && (!tell || origin == Origin::System);
    r.entry.guests_here = here;
    for t in &mut r.times { (t.remote_id, t.etag, t.dirty, t.tell, t.moved.entry.served, t.moved.entry.guests_here) = (None, String::new(), 1, 0, false, here) }
    put(c, &r)?;
    Ok(told && (!tell || here))
}
fn waiting(c: &Connection, which: &str, p: i64) -> Result<Vec<Row>> {
    let ids: Vec<i64> = c.prepare_cached(&format!("SELECT e.id FROM events e WHERE {which} AND (e.dirty != 0 OR e.id IN (SELECT event_id FROM event_times WHERE dirty != 0)) ORDER BY e.id"))?.query_map([p], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    ids.into_iter().filter_map(|id| load(c, id).transpose()).collect()
}

impl Push {
    /// Whether `theirs` is what Ugot wrote there itself, in one try or in parts of several, although no answer said so. `base`: what the
    /// service had before. Then nobody else did anything, and the newest change can go on from there.
    pub fn wrote(&self, base: Option<&Found>, theirs: &Found) -> bool {
        let all: Vec<&Found> = base.into_iter().chain(&self.sent).collect();
        // A deleted time is one of its own here, and a gap in the series there.
        let gaps = |f: &Found| { let mut e = f.entry.clone(); e.without.extend(f.times.iter().filter(|t| t.entry.cancelled).map(|t| t.original_start)); e.without.sort_unstable(); e.without.dedup(); e };
        let entries: Vec<Entry> = all.iter().map(|f| gaps(f)).collect();
        let time = |t: &Moved| { let v: Vec<&Entry> = all.iter().filter_map(|f| f.times.iter().find(|x| x.original_start == t.original_start)).map(|x| &x.entry).collect(); known::told(&v, &t.entry) };
        let there = |at: i64| theirs.times.iter().any(|t| t.original_start == at) || all.iter().any(|f| f.entry.without.contains(&at) || f.times.iter().any(|t| t.original_start == at && t.entry.cancelled));
        // Behind the new end of a series, or under another name since the series moved.
        let left = |at: i64| self.sent.iter().any(|f| !f.times.iter().any(|t| t.original_start == at));
        !self.sent.is_empty() && known::told(&entries.iter().collect::<Vec<_>>(), &gaps(theirs)) && theirs.times.iter().all(time) && base.is_none_or(|b| b.times.iter().all(|t| there(t.original_start) || left(t.original_start)))
    }
    /// The same at a service that forgets the special times of a series, or leaves them where they were, when the series gets other hours or
    /// another rule. Nobody else has to have done that, but whatever else is different there is somebody's change.
    pub fn wrote_series(&self, base: Option<&Found>, theirs: &Found) -> bool {
        if self.wrote(base, theirs) { return true }
        let Some(b) = base else { return false };
        let shape = |f: &Found| { let d = &f.entry.draft; (d.start, d.end, d.all_day, d.zone.clone(), d.end_zone.clone(), d.repeats.clone()) };
        if shape(b) == shape(theirs) { return false }
        let mut t = theirs.clone();
        let out: HashSet<i64> = [b].into_iter().chain(&self.sent).flat_map(|f| f.entry.without.iter().copied().chain(f.times.iter().filter(|m| m.entry.cancelled).map(|m| m.original_start))).chain(self.entry.without.iter().copied()).collect();
        if t.entry.without.iter().all(|x| out.contains(x)) { t.entry.without.clone_from(&self.entry.without) }
        t.times.retain(|x| !b.times.iter().any(|o| known::told(&[&o.entry], &x.entry)));
        self.wrote(Some(&Found { times: vec![], ..b.clone() }), &t)
    }
    /// The same for a single time that the service has under a name of its own.
    pub fn wrote_time(&self, at: i64, theirs: &Entry) -> bool { let v: Vec<&Entry> = self.sent.iter().filter_map(|f| f.times.iter().find(|t| t.moved_at(at))).map(|t| &t.entry).collect(); known::told(&v, theirs) }
}
impl Moved { fn moved_at(&self, at: i64) -> bool { self.original_start == at } }

/// Whether two versions say the same to the user, whatever their numbers.
pub fn alike(a: &Found, b: &Found) -> bool {
    let plain = |f: &Found| { let p = |e: &Entry| { let mut e = e.clone(); (e.sequence, e.changed, e.served, e.guests_here, e.draft.calendar_id, e.me) = (0, 0, false, false, 0, None); e.more.sort_unstable(); e.without.sort_unstable(); e }; let mut t: Vec<_> = f.times.iter().map(|m| (m.original_start, p(&m.entry))).collect(); t.sort_by_key(|x| x.0); (p(&f.entry), t) };
    plain(a) == plain(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    const T: i64 = 1_767_571_200_000;
    fn draft(calendar_id: i64, title: &str) -> EventDraft { EventDraft { calendar_id, title: title.into(), start: T, end: T + 3_600_000, all_day: false, zone: "UTC".into(), place: String::new(), notes: String::new(), repeats: String::new(), guests: vec![], alerts: vec![], free: false, ..Default::default() } }
    fn world(origin: Origin) -> (Store, i64, i64) {
        let s = Store::open_in_memory().unwrap();
        let k = s.save_calendar_source(&Source { id: 0, origin, account_id: None, title: "x".into(), address: "a".into(), username: String::new(), secret: String::new(), mails: false, checked_at: None, error: None }).unwrap();
        let c = s.found_calendars(k.id, &[remote("one", "One")]).unwrap().remove(0);
        (s, k.id, c.id)
    }
    fn remote(id: &str, name: &str) -> Remote { Remote { remote_id: id.into(), name: name.into(), color: Some(1), writable: true } }
    fn item(id: &str, etag: &str, title: &str, repeats: &str) -> Item { Item { remote_id: id.into(), etag: etag.into(), raw: Some(format!("{title}{repeats}")), what: What::Event { found: Found { uid: format!("{id}@x"), entry: Entry::new(EventDraft { repeats: repeats.into(), ..draft(0, title) }), times: vec![] }, whole: false } } }
    fn titles(s: &Store) -> Vec<String> { s.occurrences(T - 1, T + 30 * 86_400_000).unwrap().into_iter().map(|o| o.event.title).collect() }
    fn said(e: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<String> { std::iter::from_fn(|| e.try_recv().ok()).filter_map(|e| if let Event::Alert { text, .. } = e { Some(text) } else { None }).collect() }

    #[test]
    fn up_and_down() {
        let (s, _, k) = world(Origin::CalDav);
        s.came_down(k, &[item("a", "1", "There", "")], None, "t1").unwrap();
        assert_eq!((titles(&s), s.calendar_sync(k).unwrap()), (vec!["There".to_string()], "t1".to_string()));
        let id = s.add_event(&draft(k, "Here")).unwrap();
        assert!(s.occurrences(T, T + 1).unwrap().iter().any(|o| o.event_id == id && o.pending));
        let p = s.calendar_uploads(k).unwrap().remove(0);
        // Changed again while it was on its way.
        s.change_event(id, T, Scope::All, &draft(k, "Here 2")).unwrap();
        s.went_up(&p, "b", "1", None, false, &[]).unwrap();
        let p = s.calendar_uploads(k).unwrap().remove(0);
        assert_eq!((p.remote_id.as_deref(), p.entry.draft.title.as_str()), (Some("b"), "Here 2"));
        s.went_up(&p, "b", "2", None, false, &[]).unwrap();
        assert!(s.calendar_uploads(k).unwrap().is_empty() && s.occurrences(T, T + 1).unwrap().iter().all(|o| !o.pending));
        // Everything that is there: only "b".
        s.came_down(k, &[], Some(&HashSet::from(["b".to_string()])), "t2").unwrap();
        assert_eq!(titles(&s), ["Here 2"]);
        s.remove_event(id, T, Scope::All).unwrap();
        assert!(titles(&s).is_empty());
        let p = s.calendar_uploads(k).unwrap().remove(0);
        assert!(p.gone);
        s.went_up(&p, "", "", None, false, &[]).unwrap();
        assert!(s.calendar_uploads(k).unwrap().is_empty());
    }
    #[test]
    fn a_lost_answer_makes_no_second_event() {
        let (s, _, k) = world(Origin::CalDav);
        s.add_event(&draft(k, "Once")).unwrap();
        let p = s.calendar_uploads(k).unwrap().remove(0);
        let mut i = item("b", "1", "Once", "");
        if let What::Event { found, .. } = &mut i.what { found.uid = p.uid }
        s.came_down(k, &[i], None, "").unwrap();
        assert_eq!((titles(&s).len(), s.calendar_uploads(k).unwrap()[0].remote_id.as_deref()), (1, Some("b")));
    }
    #[test]
    fn where_both_changed_it_the_service_wins_and_the_user_hears_of_it() {
        let (s, _, k) = world(Origin::CalDav);
        s.came_down(k, &[item("a", "1", "Old", "")], None, "").unwrap();
        let id = s.occurrences(T, T + 1).unwrap()[0].event_id;
        s.change_event(id, T, Scope::All, &draft(k, "Mine")).unwrap();
        let mut e = s.subscribe();
        // Coming down does not take it away silently.
        s.came_down(k, &[item("a", "2", "Theirs", "")], None, "").unwrap();
        s.came_down(k, &[Item { what: What::Gone, ..item("a", "", "", "") }], None, "").unwrap();
        assert_eq!((titles(&s), said(&mut e).len()), (vec!["Mine".to_string()], 0));
        s.lost_to(&s.calendar_uploads(k).unwrap()[0], Some(&item("a", "2", "Theirs", ""))).unwrap();
        assert!(titles(&s) == ["Theirs"] && said(&mut e)[0].contains("Mine") && s.calendar_uploads(k).unwrap().is_empty());
        s.change_event(id, T, Scope::All, &draft(k, "Mine")).unwrap();
        s.lost_to(&s.calendar_uploads(k).unwrap()[0], None).unwrap();
        assert!(titles(&s).is_empty() && said(&mut e)[0].contains("deleted elsewhere"));
    }
    #[test]
    fn what_a_service_refuses_is_not_lost() {
        let (s, k0, k) = world(Origin::CalDav);
        let mut e = s.subscribe();
        s.add_event(&draft(k, "New")).unwrap();
        s.turned_down(&s.calendar_uploads(k).unwrap()[0], None, "No room.").unwrap();
        assert!(s.occurrences(T, T + 1).unwrap()[0].event.calendar_id == s.calendars().unwrap()[0].id && said(&mut e)[0].contains("No room."));
        // Neither when its whole calendar goes away.
        s.add_event(&draft(k, "Late")).unwrap();
        assert_eq!(s.source_uploads(k0).unwrap(), 1);
        s.found_calendars(k0, &[remote("two", "Two")]).unwrap();
        assert_eq!((titles(&s).len(), s.calendars().unwrap().len()), (2, 2));
    }
    #[test]
    fn single_times_come_by_themselves() {
        let (s, _, k) = world(Origin::Google);
        let time = |id: &str, n: i64, cancelled: bool| Item { remote_id: id.into(), etag: "1".into(), raw: None, what: What::Time { of: "a".into(), original_start: T + n * 86_400_000, entry: Entry { cancelled, ..Entry::new(EventDraft { start: T + n * 86_400_000 + 5, end: T + n * 86_400_000 + 9, ..draft(0, "Other") }) } } };
        s.came_down(k, &[time("a_1", 1, false), time("a_2", 2, true), item("a", "1", "Daily", "FREQ=DAILY;COUNT=4")], None, "").unwrap();
        assert_eq!(titles(&s), ["Daily", "Other", "Daily"]);
        // The event alone comes again, and the times stay.
        s.came_down(k, &[item("a", "2", "Daily 2", "FREQ=DAILY;COUNT=4")], None, "").unwrap();
        assert_eq!(titles(&s), ["Daily 2", "Other", "Daily 2"]);
        s.came_down(k, &[Item { what: What::Gone, ..time("a_1", 1, false) }], None, "").unwrap();
        assert_eq!(titles(&s).len(), 3);
        // Without the event it belongs to.
        s.came_down(k, &[Item { what: What::Gone, ..item("a", "", "", "") }, time("z", 3, false)], None, "").unwrap();
        assert_eq!(titles(&s), ["Other"]);
    }
    #[test]
    fn names_that_the_user_gave_stay() {
        let (s, k0, k) = world(Origin::CalDav);
        s.change_calendar(k, "Mine", 7).unwrap();
        s.found_calendars(k0, &[remote("one", "One")]).unwrap();
        assert_eq!(s.calendars().unwrap()[1].name, "Mine");
        // Also when the service gives it another one.
        s.found_calendars(k0, &[Remote { color: Some(9), ..remote("one", "Uno") }]).unwrap();
        assert_eq!((s.calendars().unwrap()[1].name.as_str(), s.calendars().unwrap()[1].color), ("Mine", 7));
        // What was never touched follows.
        s.found_calendars(k0, &[remote("one", "Uno"), remote("two", "Two")]).unwrap();
        s.found_calendars(k0, &[remote("one", "Uno"), Remote { color: Some(9), ..remote("two", "Due") }]).unwrap();
        assert_eq!((s.calendars().unwrap()[2].name.as_str(), s.calendars().unwrap()[2].color), ("Due", 9));
    }
}
