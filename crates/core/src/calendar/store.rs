//! Calendars in the database. Every change is made here at once; what a service has to hear about is marked and carried out later.

use super::{ics, sync::{leaving, serves}, repeats::{ends_elsewhere, Rule, Series, Until}, zones::{self, date, local, moment, month_length, weekday, DAY}, *};
use crate::{actions::valid_email, lang, now_ms, script::apart, Error, Event, Result, Store};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{BTreeMap, HashSet};

/// Times of one event in one answer. Enough for every day of a year, with several running at once.
const MOST: usize = 2000;
/// The furthest ahead that an alert may be: six weeks.
const FURTHEST: i32 = 60_480;
const COLORS: [u32; 8] = [0x4A90E2, 0x34A877, 0xE2694A, 0x9B6BDF, 0xD99A2B, 0xD8568F, 0x3AA6B9, 0x7A8794];

/// An event with everything there is about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Row { pub id: i64, pub calendar_id: i64, pub uid: String, pub remote_id: Option<String>, pub etag: String, pub entry: Entry, pub times: Vec<Time>, pub raw: Option<String>, pub ends: Option<i64>, pub dirty: i64, pub gone: bool, pub tell: i64, pub edited: bool }
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Time { pub moved: Moved, pub remote_id: Option<String>, pub etag: String, pub dirty: i64, pub tell: i64 }

/// How things were, so that undo restores that and nothing else.
#[derive(Debug, Clone, Default)]
pub struct EventUndo { pub(super) before: Vec<Row>, pub(super) made: Vec<i64>,
    /// The service was asked to mail the guests about it.
    pub(super) told: bool,
    /// The one time of a series that was deleted.
    pub(super) deleted: Option<i64>,
    pub(super) answers: Vec<Noted>,
    /// Flights as they were; `None` where there was none.
    pub(super) trips: Vec<(i64, Option<super::flights::Saved>)> }
/// An answer to an invitation. `kept`: what was noted beside the mail before.
#[derive(Debug, Clone)]
pub(super) struct Noted { pub mail: i64, pub kept: Option<String>, pub uid: String, pub at: Option<i64>, pub who: String, pub was: Answer, pub now: Answer }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported { pub calendar_id: i64, pub added: usize, pub skipped: usize, /// Here from an earlier reading of the same file, which has a newer version now.
    pub changed: usize, /// Repeat in a way that takes too long to work out, so only their first times are here.
    pub cut: usize }
/// It is time to tell the user about this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert { pub event_id: i64, pub original_start: i64, pub start: i64, pub all_day: bool, pub title: String, pub place: String, pub join: Option<String>, pub minutes: i32 }

const ROW: &str = "SELECT id, calendar_id, uid, remote_id, etag, json, raw, ends, dirty, gone, tell, edited FROM events";
fn row(r: &rusqlite::Row) -> rusqlite::Result<Row> {
    Ok(Row { id: r.get(0)?, calendar_id: r.get(1)?, uid: r.get(2)?, remote_id: r.get(3)?, etag: r.get(4)?, entry: crate::store::json(r, "json")?, times: vec![], raw: r.get(6)?, ends: r.get(7)?, dirty: r.get(8)?, gone: r.get(9)?, tell: r.get(10)?, edited: r.get(11)? })
}
fn times(c: &Connection, id: i64) -> Result<Vec<Time>> {
    let mut s = c.prepare_cached("SELECT original_start, json, remote_id, etag, dirty, tell FROM event_times WHERE event_id = ? ORDER BY 1")?;
    let v = s.query_map([id], |r| Ok(Time { moved: Moved { original_start: r.get(0)?, entry: crate::store::json(r, "json")? }, remote_id: r.get(2)?, etag: r.get(3)?, dirty: r.get(4)?, tell: r.get(5)? }))?.collect::<rusqlite::Result<_>>()?;
    Ok(v)
}
pub(crate) fn load(c: &Connection, id: i64) -> Result<Option<Row>> {
    let Some(mut r) = c.prepare_cached(&format!("{ROW} WHERE id = ?"))?.query_row([id], row).optional()? else { return Ok(None) };
    r.times = times(c, id)?;
    Ok(Some(r))
}
/// Stores all of it, new with id 0. Gives the id.
pub(crate) fn put(c: &Connection, r: &Row) -> Result<i64> {
    let mut r = r.clone();
    let was = if r.id != 0 && r.busy() { load(c, r.id)? } else { None };
    known::note(was.as_ref(), &mut r);
    let (e, d) = (&r.entry, &r.entry.draft);
    let (last, ends) = r.last();
    let last = last.map_or(i64::MAX, |l| l.saturating_add(d.end - d.start));
    let kept = || r.times.iter().filter(|t| !t.moved.entry.cancelled).map(|t| &t.moved.entry.draft);
    let first = kept().map(|t| t.start).chain(e.more.iter().copied()).fold(d.start, i64::min);
    let last = kept().map(|t| t.end).fold(last, i64::max);
    let alert = kept().chain([d]).flat_map(|d| d.alerts.iter().copied()).max();
    let words = kept().chain([d]).flat_map(|d| [d.title.as_str(), &d.place, &d.notes].into_iter().chain(d.guests.iter().flat_map(|g| [g.name.as_str(), &g.email]))).collect::<Vec<_>>().join("\n");
    let words: String = apart(&words).to_lowercase().chars().take(20_000).collect();
    let id: i64 = c.prepare_cached("INSERT INTO events (id, calendar_id, uid, remote_id, etag, first, last, ends, alert, json, words, raw, dirty, gone, edited, tell) VALUES (NULLIF(?1, 0), ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
        ON CONFLICT(id) DO UPDATE SET calendar_id = ?2, uid = ?3, remote_id = ?4, etag = ?5, first = ?6, last = ?7, ends = ?8, alert = ?9, json = ?10, words = ?11, raw = ?12, dirty = ?13, gone = ?14, edited = ?15, tell = ?16, sent = CASE WHEN ?17 THEN sent END RETURNING id")?
        .query_row(params![r.id, r.calendar_id, r.uid, r.remote_id, r.etag, first, last, ends, alert, serde_json::to_string(e)?, words, r.raw, r.dirty, r.gone, r.edited, r.tell, r.busy()], |r| r.get(0))?;
    c.prepare_cached("DELETE FROM event_times WHERE event_id = ?")?.execute([id])?;
    for t in &r.times { c.prepare_cached("INSERT INTO event_times VALUES (?, ?, ?, ?, ?, ?, ?)")?.execute(params![id, t.moved.original_start, serde_json::to_string(&t.moved.entry)?, t.remote_id, t.etag, t.dirty, t.tell])?; }
    Ok(id)
}

pub(crate) fn random_id() -> Result<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| Error::Invalid(e.to_string()))?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}
/// Google makes the UID from the id, so ours has to be the one it would make.
pub(crate) fn new_uid(o: Origin) -> Result<String> { Ok(format!("{}@{}", random_id()?, if o == Origin::Google { "google.com" } else { "ugotmai.co" })) }

impl Row {
    pub(super) fn new(calendar_id: i64, uid: String, entry: Entry) -> Self { Self { id: 0, calendar_id, uid, remote_id: None, etag: String::new(), entry, times: vec![], raw: None, ends: None, dirty: 0, gone: false, tell: 0, edited: false } }
    pub(crate) fn repeats(&self) -> bool { !self.entry.draft.repeats.is_empty() || !self.entry.more.is_empty() }
    /// Every start in `from..to`, also of those that were moved or cancelled.
    fn starts(&self, from: i64, to: i64, most: usize, gaps: bool) -> Vec<i64> {
        let d = &self.entry.draft;
        let (zone, rule) = (zones::zone(&d.zone).unwrap_or(jiff::tz::TimeZone::UTC), Rule::parse(&d.repeats));
        Series { first: d.start, all_day: d.all_day, zone: &zone, rule: rule.as_ref(), last: self.ends, more: &self.entry.more, without: if gaps { &self.entry.without } else { &[] } }.starts(from, to, most)
    }
    /// Its last start, and the same again where it had to be counted out.
    fn last(&self) -> (Option<i64>, Option<i64>) {
        let d = &self.entry.draft;
        let (zone, rule) = (zones::zone(&d.zone).unwrap_or(jiff::tz::TimeZone::UTC), Rule::parse(&d.repeats));
        let last = Series { first: d.start, all_day: d.all_day, zone: &zone, rule: rule.as_ref(), last: None, more: &self.entry.more, without: &[] }.end();
        (last, last.filter(|_| rule.is_some_and(|r| r.count.is_some())))
    }
    /// To ask for many of its starts after it changed: the rule is counted out only once.
    pub(crate) fn probe(&self) -> Row { Row { times: vec![], ends: self.last().1, ..self.clone() } }
    /// Something of it still has to go up.
    pub(crate) fn busy(&self) -> bool { self.dirty != 0 || self.times.iter().any(|t| t.dirty != 0) }
    pub(crate) fn has(&self, t: i64) -> bool { !self.starts(t, t.saturating_add(1), 1, false).is_empty() }
    fn time(&self, t: i64) -> Option<&Time> { self.times.iter().find(|x| x.moved.original_start == t) }
    /// How this one of its times is.
    pub(crate) fn at(&self, t: i64) -> Entry {
        if let Some(x) = self.time(t) { return x.moved.entry.clone() }
        let mut e = self.entry.clone();
        e.draft.end = t.saturating_add(e.draft.end - e.draft.start);
        e.draft.start = t;
        (e.more, e.without) = (vec![], vec![]);
        e
    }
    pub(crate) fn found(&self) -> Found { Found { uid: self.uid.clone(), entry: self.entry.clone(), times: self.times.iter().map(|t| t.moved.clone()).collect() } }
}

pub(super) struct Own { pub mails: HashSet<String> }
impl Own {
    pub fn load(c: &Connection) -> Result<Self> {
        let mut s = c.prepare_cached("SELECT lower(email) FROM accounts UNION SELECT lower(username) FROM calendar_sources")?;
        let mails = s.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(Self { mails })
    }
    pub fn is(&self, e: &Entry, g: &Guest) -> bool { match &e.me { Some(m) => *m == g.email, None => self.mails.contains(&g.email) } }
    /// The user's own answer, where somebody else is the host.
    pub fn answer(&self, e: &Entry) -> Option<Answer> {
        if self.hosts(e) { return None }
        e.draft.guests.iter().find(|g| !g.organizer && self.is(e, g)).map(|g| g.answer)
    }
    /// Nobody else called this together.
    pub fn hosts(&self, e: &Entry) -> bool { !e.host_hidden && e.draft.guests.iter().find(|g| g.organizer).is_none_or(|o| self.is(e, o)) }
}
fn occurrence(r: &Row, e: Entry, t: i64, own: &Own, pending: bool) -> Occurrence {
    let (answer, repeats) = (own.answer(&e), r.entry.draft.repeats.clone());
    Occurrence { event_id: r.id, original_start: t, event: EventDraft { calendar_id: r.calendar_id, repeats, ..e.draft }, answer, cancelled: e.cancelled || r.entry.cancelled, join: e.join, pending }
}
pub(super) fn rows_of(c: &Connection, calendar_id: i64) -> Result<Vec<Row>> {
    let mut s = c.prepare_cached(&format!("{ROW} WHERE calendar_id = ? AND gone = 0 ORDER BY id"))?;
    let mut rows: Vec<Row> = s.query_map([calendar_id], row)?.collect::<rusqlite::Result<_>>()?;
    for r in &mut rows { r.times = times(c, r.id)? }
    Ok(rows)
}
/// Its times that touch `from..to`.
pub(super) fn expand(r: &Row, from: i64, to: i64, own: &Own, out: &mut Vec<Occurrence>) {
    let touches = |s: i64, e: i64| s < to && (e > from || s >= from);
    let of_time = |t: &Time| r.dirty != 0 || t.dirty != 0;
    if !r.repeats() && r.times.is_empty() {
        let d = &r.entry.draft;
        if touches(d.start, d.end) { out.push(occurrence(r, r.entry.clone(), d.start, own, r.dirty != 0)) }
        return
    }
    let long = r.entry.draft.end - r.entry.draft.start;
    for t in r.starts(from.saturating_sub(long), to, MOST, true) {
        if r.time(t).is_none() && touches(t, t.saturating_add(long)) { out.push(occurrence(r, r.at(t), t, own, r.dirty != 0)) }
    }
    for t in &r.times {
        let e = &t.moved.entry;
        if !e.cancelled && touches(e.draft.start, e.draft.end) { out.push(occurrence(r, e.clone(), t.moved.original_start, own, of_time(t))) }
    }
}

// ----------------------------------------------------------------- changing

/// What the user wrote, made fit to be stored. `host_hidden`: it has a host already, whom Ugot cannot read.
pub(super) fn checked(c: &Connection, d: &EventDraft, host_hidden: bool) -> Result<EventDraft> {
    let mut d = d.clone();
    let line = |s: &str| s.split(|c: char| c.is_control()).collect::<Vec<_>>().join(" ").trim().chars().take(2000).collect::<String>();
    (d.title, d.place) = (line(&d.title), line(&d.place));
    d.notes = d.notes.trim_end().chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).take(100_000).collect();
    const YEAR: i64 = 366 * DAY * 1000;
    if d.end < d.start || !(-200 * YEAR..8000 * YEAR).contains(&d.start) || d.end - d.start > 100 * YEAR { return Err(Error::Invalid(t!("The event has to end after it begins").into())) }
    if d.all_day {
        let day = DAY * 1000;
        d.start = d.start.div_euclid(day) * day;
        d.end = ((d.end + day - 1).div_euclid(day) * day).max(d.start + day);
    } else {
        // Nobody plans in seconds, and calendars do not keep less.
        (d.start, d.end) = (d.start.div_euclid(1000) * 1000, d.end.div_euclid(1000) * 1000);
        d.zone = if d.zone.is_empty() { zones::here() } else { zones::zone(&d.zone).and_then(|z| z.iana_name().map(String::from)).ok_or_else(|| Error::Invalid(t!("There is no time zone called {}", d.zone)))? };
        if !d.end_zone.is_empty() { d.end_zone = zones::zone(&d.end_zone).and_then(|z| z.iana_name().map(String::from)).ok_or_else(|| Error::Invalid(t!("There is no time zone called {}", d.end_zone)))? }
    }
    let origin: Option<Origin> = c.query_row("SELECT origin FROM calendars WHERE id = ?", [d.calendar_id], |r| r.get(0)).optional()?;
    super::edit::fit(&mut d, origin.unwrap_or(Origin::Ugot));
    d.private &= super::edit::keeps(origin.unwrap_or(Origin::Ugot)).private;
    if !d.repeats.is_empty() { d.repeats = Rule::parse(&d.repeats).ok_or_else(|| Error::Invalid(t!("Ugot does not know this way of repeating").into()))?.write() }
    d.alerts.retain(|m| (-20_160..=FURTHEST).contains(m));
    d.alerts.sort_unstable(); d.alerts.dedup();
    let mut seen = HashSet::new();
    for g in &mut d.guests { g.email = g.email.trim().to_lowercase(); g.name = line(&g.name); if !valid_email(&g.email) { return Err(Error::Invalid(t!("\"{}\" is not an email address", g.email))) } }
    d.guests.retain(|g| seen.insert(g.email.clone()));
    if !host_hidden && !d.guests.is_empty() && !d.guests.iter().any(|g| g.organizer) {
        if let Some((email, name)) = host(c, d.calendar_id)? { d.guests.retain(|g| g.email != email); d.guests.insert(0, Guest { email, name, answer: Answer::Yes, organizer: true }) }
    }
    Ok(d)
}
/// Under which address the user invites from this calendar.
fn host(c: &Connection, calendar: i64) -> Result<Option<(String, String)>> {
    Ok(c.query_row("SELECT lower(a.email), a.name FROM accounts a LEFT JOIN calendars k ON k.id = ?1 LEFT JOIN calendar_sources s ON s.id = k.source_id
        ORDER BY a.id = k.account_id DESC, lower(a.email) = lower(s.username) DESC, a.position, a.id LIMIT 1", [calendar], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
}
/// Where it is stored, if it may be changed there.
pub(super) fn into(c: &Connection, calendar: i64) -> Result<(Origin, i64)> {
    let r: Option<(Origin, bool)> = c.query_row("SELECT origin, writable FROM calendars WHERE id = ?", [calendar], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    match r { None => Err(Error::Invalid(t!("That calendar is gone").into())), Some((_, false)) => Err(Error::Invalid(t!("This calendar can only be read").into())), Some((o, _)) => Ok((o, i64::from(o != Origin::Ugot))) }
}
pub(super) fn to_change(c: &Connection, id: i64, tell: bool) -> Result<(Row, Origin, i64)> {
    let r = load(c, id)?.filter(|r| !r.gone).ok_or_else(|| Error::Invalid(t!("That event is gone").into()))?;
    let (origin, far) = into(c, r.calendar_id)?;
    if tell { may_tell(c, r.calendar_id, Some(&r))? } else if served(&r) { return Err(Error::Invalid(t!("The service of this calendar would mail the guests by itself as soon as this event changes. Nothing was changed.").into())) }
    if r.uid.contains('#') && origin == Origin::CalDav { return Err(Error::Invalid(t!("This event can only be changed where it comes from").into())) }
    Ok((r, origin, far))
}

/// Somebody else's series on a CalDAV server, which the user leaves in part. Told of it, the server tells the host. Not told, it may keep back
/// what the host changes later. Neither may happen without a word to the user.
#[derive(Clone, Debug)]
pub(super) struct Leaves { /// None where the calendar does not say who it is.
    pub host: Option<Guest>, pub tell: bool, pub quiet: bool }
fn leaves(c: &Connection, r: &Row, t: i64, scope: Scope, rule: Option<&str>) -> Result<Option<Leaves>> {
    if into(c, r.calendar_id)?.0 != Origin::CalDav || r.remote_id.is_none() || r.gone || !r.repeats() || served(r) || Own::load(c)?.hosts(&r.entry) { return Ok(None) }
    let rest = scope == Scope::Following && r.starts(i64::MIN, i64::MAX, 1, true).first().is_some_and(|f| t > *f);
    match rule {
        // All of it goes without a word to the host, and nothing can come later.
        None if scope != Scope::This && !rest => return Ok(None),
        Some(now) if scope == Scope::This || !rest && !ends_elsewhere(&r.entry.draft.repeats, now) => return Ok(None),
        _ => {}
    }
    let serves = serves(c, r.calendar_id)?;
    let there = r.raw.as_deref();
    // The user has been told before.
    let left = r.times.iter().any(|x| x.moved.entry.cancelled && x.dirty != 0 && x.tell == 0) || r.dirty != 0 && r.tell == 0 && there.and_then(|t| ics::read(t, "UTC").ok()).and_then(|f| f.events.into_iter().find(|e| e.uid == r.uid)).is_some_and(|f| ends_elsewhere(&f.entry.draft.repeats, &r.entry.draft.repeats));
    if serves == Some(false) || left || there.is_some_and(ics::is_quiet) { return Ok(None) }
    let host = r.entry.draft.guests.iter().find(|g| g.organizer).filter(|_| !r.entry.host_hidden).cloned();
    // One upload cannot do both.
    let telling = r.tell != 0 || r.times.iter().any(|x| x.tell != 0);
    let one = scope == Scope::This;
    if telling && !one { return Err(Error::Invalid(t!("The host is still being told that you are not coming to another time of this. Try again in a moment.").into())) }
    Ok(Some(Leaves { host, tell: one && there.is_some() && (serves == Some(true) || telling), quiet: !telling }))
}

pub(super) fn entries(r: &Row) -> impl Iterator<Item = &Entry> { r.times.iter().map(|t| &t.moved.entry).chain([&r.entry]) }
fn served(r: &Row) -> bool { entries(r).any(|e| e.served) }
/// Whether the service has passed on to the guests what was done since version `etag`.
fn heard(told: bool, now: &Row, etag: &str) -> bool {
    let waits = now.tell != 0 || now.times.iter().any(|t| t.tell != 0);
    now.etag != etag && (told || served(now)) || told && !waits
}
/// Whether this time is deleted at the service too, in a series that is still the same one. Another rule or other hours would bring it back.
fn deleted_there(now: &Row, before: &Row, t: i64) -> bool {
    let same = |e: &Entry| (e.draft.start, e.draft.all_day, e.draft.zone.clone(), e.draft.repeats.clone());
    same(&now.entry) == same(&before.entry) && (now.entry.without.contains(&t) && now.dirty == 0 || now.time(t).is_some_and(|x| x.moved.entry.cancelled && x.dirty == 0))
}
/// Microsoft has no way back for a deleted time of a series. Said at the undo, before anything looks undone.
fn may_return(c: &Connection, u: &EventUndo) -> Result<()> {
    let (Some(t), Some(before)) = (u.deleted, u.before.first()) else { return Ok(()) };
    let Some(now) = load(c, before.id)?.filter(|r| !r.gone) else { return Ok(()) };
    if into(c, now.calendar_id)?.0 == Origin::Microsoft && deleted_there(&now, before, t) { return Err(Error::Invalid(t!("Microsoft cannot bring back a time that was deleted").into())) }
    Ok(())
}
fn undo_tells(c: &Connection, u: &EventUndo) -> Result<bool> {
    may_return(c, u)?;
    for id in &u.made { if load(c, *id)?.is_some_and(|r| heard(u.told, &r, "")) { return Ok(true) } }
    for r in &u.before { if match load(c, r.id)? { Some(now) => heard(u.told, &now, &r.etag) || u.told && now.gone && leaving(c, now.id)?, None => u.told && r.remote_id.is_some() } { return Ok(true) } }
    Ok(false)
}
/// Microsoft knows yes, maybe and no, but no way back to none of them. `now` is here, and `to` is what it would become.
fn may_unsay(origin: Origin, own: &Own, now: &Row, to: &Row) -> Result<()> {
    if origin != Origin::Microsoft { return Ok(()) }
    let loses = |a: &Entry, b: &Entry| own.answer(a).is_some_and(|a| a != Answer::Waiting) && own.answer(b) == Some(Answer::Waiting);
    let knows = || now.raw.as_deref().and_then(|r| serde_json::from_str::<serde_json::Value>(r).ok()).is_some_and(|v| matches!(v["responseStatus"]["response"].as_str(), Some("accepted" | "tentativelyAccepted" | "declined")));
    let whole = loses(&now.entry, &to.entry) && (now.dirty == 0 || knows());
    if whole || now.times.iter().any(|t| t.dirty == 0 && loses(&t.moved.entry, &to.at(t.moved.original_start))) { return Err(Error::Invalid(t!("Microsoft cannot take an answer back. You can give another one instead.").into())) }
    Ok(())
}
/// Takes an answer from the copy of the event that came from the service. `before`: the event as it was before the answer.
fn take_back(c: &Connection, own: &Own, n: &Noted, before: Option<&Row>) -> Result<()> {
    let id: Option<i64> = c.query_row("SELECT e.id FROM events e JOIN calendars k ON k.id = e.calendar_id WHERE e.uid = ? AND e.gone = 0 ORDER BY k.writable DESC, k.origin = 'ugot', e.id LIMIT 1", [&n.uid], |r| r.get(0)).optional()?;
    let Some(now) = id.map(|id| load(c, id)).transpose()?.flatten() else { return Err(Error::Invalid(t!("This event is not in the calendar any more, so the answer cannot be taken back. You can answer again in the mail.").into())) };
    let (origin, far) = into(c, now.calendar_id)?;
    let mut r = now.clone();
    let who = if own.hosts(&r.entry) { n.who.clone() } else { r.entry.draft.guests.iter().find(|g| !g.organizer && own.is(&r.entry, g)).map_or_else(|| n.who.clone(), |g| g.email.clone()) };
    let was = |e: Option<Entry>| e.and_then(|e| e.draft.guests.iter().find(|g| g.email == n.who || g.email == who).map(|g| g.answer)).unwrap_or(n.was);
    // Only this answer: one that was given since then stays.
    let back = |e: &mut Entry, to: Answer| e.draft.guests.iter_mut().find(|g| g.email == who && g.answer == n.now).map(|g| g.answer = to).is_some();
    match n.at.filter(|t| r.has(*t)) {
        Some(t) => { let mut e = r.at(t); if back(&mut e, was(before.map(|b| b.at(t)))) { set_time(&mut r, t, e, far) } }
        None => {
            if back(&mut r.entry, was(before.map(|b| b.entry.clone()))) { r.dirty += far }
            for t in &mut r.times { if back(&mut t.moved.entry, was(before.map(|b| b.at(t.moved.original_start)))) { t.dirty += far } }
        }
    }
    may_unsay(origin, own, &now, &r)?;
    put(c, &r).map(|_| ())
}
/// Whether the service has guests of this event besides the user, or is about to get them.
fn has_guests(own: &Own, r: &Row) -> bool {
    if r.remote_id.is_none() && r.tell == 0 { return false }
    // Guests that were changed without telling anybody are only here, but the service may still have those from before.
    let there = || Some(serde_json::from_str::<serde_json::Value>(r.raw.as_deref()?).ok()?["attendees"].as_array()?.iter().filter_map(|a| a["email"].as_str().or(a["emailAddress"]["address"].as_str())).any(|e| !own.mails.contains(&e.to_lowercase())));
    entries(r).any(|e| !e.guests_here && e.draft.guests.iter().any(|g| !own.is(e, g))) || there() == Some(true)
}
/// macOS shows apps the guests of a meeting and lets none of them invite anybody.
fn mac_guests(origin: Origin, r: &Row) -> bool { origin == Origin::System && r.remote_id.is_some() && entries(r).any(|e| !e.guests_here && (e.served || e.host_hidden || !e.draft.guests.is_empty())) }
/// In another calendar it is a new event, and the service would take the old one away from the guests without a word.
fn may_move(c: &Connection, own: &Own, r: &Row, to: i64, tell: bool) -> Result<()> {
    if guest_mail(c, r.calendar_id, Some(r))? == GuestMail::Ugot || !has_guests(own, r) { return Ok(()) }
    if let Some(o) = r.entry.draft.guests.iter().find(|g| g.organizer && !own.is(&r.entry, g)) {
        let who = if o.name.is_empty() { &o.email } else { &o.name };
        return Err(Error::Invalid(t!("{who} invited you to this event through this calendar. In another one it would not follow their changes any more, so it stays here.")))
    }
    if tell && guest_mail(c, to, None)? == GuestMail::Service { return Ok(()) }
    Err(Error::Invalid(t!("The service of this calendar keeps the guests of this event. In another calendar they would lose it without a word, so it stays here. Delete it and tell the guests, then make it anew there.").into()))
}
pub(super) fn guest_mail(c: &Connection, calendar: i64, r: Option<&Row>) -> Result<GuestMail> {
    if r.is_some_and(served) { return Ok(GuestMail::Always) }
    let mails: Option<bool> = c.query_row("SELECT s.mails FROM calendars k JOIN calendar_sources s ON s.id = k.source_id WHERE k.id = ? AND k.writable", [calendar], |r| r.get(0)).optional()?;
    Ok(if mails == Some(true) { GuestMail::Service } else { GuestMail::Ugot })
}
fn may_tell(c: &Connection, calendar: i64, r: Option<&Row>) -> Result<()> {
    if guest_mail(c, calendar, r)? == GuestMail::Ugot { return Err(Error::Invalid(t!("The service of this calendar does not mail guests. Send them an invitation yourself.").into())) }
    Ok(())
}
/// These would tell guests by themselves, or cannot have any from another app. They get them only when the user wants them told.
pub(super) fn keeps_here(o: Origin) -> bool { matches!(o, Origin::Google | Origin::Microsoft | Origin::System) }
/// Other guests than before, and nobody is to be told: the service does not hear about them.
fn unheard(e: &mut Entry, before: &EventDraft, o: Origin, tell: bool) {
    let who = |d: &EventDraft| d.guests.iter().map(|g| g.email.clone()).collect::<HashSet<_>>();
    if !tell && keeps_here(o) && who(&e.draft) != who(before) { e.guests_here = true }
}
/// The service gets the guests of what is about to be sent, and tells them.
fn told(r: &mut Row, tell: bool) { if tell { r.tell = r.dirty; if !r.entry.draft.guests.is_empty() { r.entry.guests_here = false } } }
fn time_told(r: &mut Row, t: i64, tell: bool) { if let Some(x) = r.times.iter_mut().find(|x| tell && x.moved.original_start == t) { x.tell = x.dirty; x.moved.entry.guests_here = false } }

/// Moves by as much as the clocks show, so that nine o'clock stays nine o'clock.
fn shift(t: i64, by: i64, from: &jiff::tz::TimeZone, to: &jiff::tz::TimeZone) -> i64 { moment(local(t, from) + by, to).unwrap_or(t) }
fn zone_of(d: &EventDraft) -> jiff::tz::TimeZone { if d.all_day { jiff::tz::TimeZone::UTC } else { zones::zone(&d.zone).unwrap_or(jiff::tz::TimeZone::UTC) } }

/// The rule for an event that moved from one day to another: Mondays become Tuesdays, the first Monday the first Tuesday.
pub fn moved_rule(rule: &str, from: i64, to: i64) -> String {
    let Some(mut r) = Rule::parse(rule).filter(|_| from != to) else { return rule.into() };
    let (_, m, d) = date(to);
    let by = (to - from).rem_euclid(7) as u8;
    match r.freq {
        super::repeats::Freq::Daily => {}
        super::repeats::Freq::Weekly => { for x in &mut r.by_day { x.1 = (x.1 + by) % 7 } r.by_day.sort_by_key(|x| x.1) }
        _ if !r.by_set_pos.is_empty() => {}
        _ => {
            if let [(n, w)] = &mut r.by_day[..] {
                *w = weekday(to);
                let (y, m, d) = date(to);
                if *n > 0 { *n = if d > 28 { -1 } else { ((d - 1) / 7 + 1) as i32 } } else if *n < 0 && d + 7 <= month_length(y, m) { *n = ((d - 1) / 7 + 1) as i32 }
            }
            if let [n] = &mut r.by_month_day[..] { *n = d as i32 }
            if let ([n], super::repeats::Freq::Yearly) = (&mut r.by_month[..], r.freq) { *n = m }
        }
    }
    r.write()
}
/// The nearest start that the rule itself has, because the first one counts even where the rule does not name it.
fn snapped(d: &EventDraft, start: i64) -> i64 {
    let (z, Some(r)) = (zone_of(d), Rule::parse(&d.repeats)) else { return start };
    let r = Rule { count: None, until: None, interval: 1, ..r };
    // Whole weeks before: a rule that names no weekday takes it from there.
    let begin = shift(start, -42 * DAY, &z, &z);
    let s = Series { first: begin, all_day: d.all_day, zone: &z, rule: Some(&r), last: None, more: &[], without: &[] };
    s.starts(begin + 1, start.saturating_add(40 * DAY * 1000), 200).into_iter().filter(|t| (t - start).abs() <= 8 * DAY * 1000).min_by_key(|t| (t - start).abs()).unwrap_or(start)
}

/// All of the series as the user wants it, seen from the one they changed.
fn change_all(r: &mut Row, shown: &EventDraft, d: &EventDraft, far: i64) {
    let old = r.entry.draft.clone();
    let mut new = d.clone();
    let (zo, zn) = (zone_of(shown), zone_of(d));
    let by = local(d.start, &zn) - local(shown.start, &zo);
    if r.repeats() && !d.repeats.is_empty() {
        new.repeats = if d.repeats == old.repeats { moved_rule(&old.repeats, local(shown.start, &zo).div_euclid(DAY), local(d.start, &zn).div_euclid(DAY)) } else { d.repeats.clone() };
        new.start = shift(old.start, by, &zo, &zn);
        if by != 0 || new.repeats != old.repeats { new.start = snapped(&new, new.start) }
        // It ends on the day it ended on, also at another hour, by other clocks, or as whole days.
        if d.repeats == old.repeats { if let Some(mut x) = Rule::parse(&new.repeats) { if let Some(u) = x.until { let day = u.last(old.start, &zo); if new.all_day != old.all_day || u.last(new.start, &zn) != day { x.until = Some(Until::through(day, new.all_day, &zn)); new.repeats = x.write() } } } }
        new.end = new.start + (d.end - d.start);
        let first_by = local(new.start, &zn) - local(old.start, &zo);
        let by = if first_by.div_euclid(DAY) == by.div_euclid(DAY) { by } else { first_by };
        let moved = |t: i64| shift(t, by, &zo, &zn);
        r.entry.more = r.entry.more.iter().map(|t| moved(*t)).collect();
        r.entry.without = r.entry.without.iter().map(|t| moved(*t)).collect();
        let same = |a: &EventDraft| (a.start, a.end);
        for t in &mut r.times {
            let was = t.moved.original_start;
            let m = &mut t.moved;
            m.original_start = moved(was);
            // What was never changed for this one alone changes with the rest.
            let e = &mut m.entry.draft;
            if same(e) == (was, was + old.end - old.start) { (e.start, e.end) = (m.original_start, m.original_start + new.end - new.start) }
            // One that was moved stays on its days, as whole days with the rest or with their hours.
            else if e.all_day != new.all_day {
                let (first, last) = (local(e.start, &zone_of(e)), local(e.end, &zone_of(e)));
                if new.all_day { let from = first.div_euclid(DAY); (e.start, e.end) = (from * DAY * 1000, (last + DAY - 1).div_euclid(DAY).max(from + 1) * DAY * 1000) }
                else { e.start = shift(e.start, local(new.start, &zn).rem_euclid(DAY), &zone_of(e), &zn); e.end = e.start + new.end - new.start }
            }
            if e.title == old.title { e.title = new.title.clone() }
            if e.place == old.place { e.place = new.place.clone() }
            if e.notes == old.notes { e.notes = new.notes.clone() }
            if e.guests == old.guests { e.guests = new.guests.clone() }
            if e.alerts == old.alerts { e.alerts = new.alerts.clone() }
            if e.free == old.free { e.free = new.free }
            if e.private == old.private { e.private = new.private }
            if e.color == old.color { e.color = new.color }
            (e.zone, e.end_zone, e.all_day) = (new.zone.clone(), new.end_zone.clone(), new.all_day);
            m.entry.learned(shown, d);
            t.dirty += far;
        }
        r.entry.draft = new;
        // A new rule may not have them any more.
        let probe = r.probe();
        r.times.retain(|t| !probe.starts(t.moved.original_start, t.moved.original_start + 1, 1, false).is_empty());
    } else {
        (r.times, r.entry.more, r.entry.without) = (vec![], vec![], vec![]);
        if !new.repeats.is_empty() { new.start = snapped(&new, new.start).max(new.start); new.end = new.start + (d.end - d.start) }
        r.entry.draft = new;
    }
    r.entry.learned(shown, d);
    r.entry.join = ics::join_link([r.entry.draft.place.as_str(), &r.entry.draft.notes]).or(r.entry.join.take().filter(|_| r.entry.draft.place == old.place && r.entry.draft.notes == old.notes));
    r.ends = None;
}

/// Only the host counts the versions. If a guest did, the host's next one would look old.
fn touched(r: &mut Row, far: i64, own: &Own) { r.dirty += far; r.edited = true; if own.hosts(&r.entry) { r.entry.changed = now_ms() / 1000 * 1000; r.entry.sequence += 1 } }

/// Ends a series before `t` and gives the rest of it, with the times that were changed, as an event of its own.
fn split(r: &mut Row, t: i64, origin: Origin) -> Result<Row> {
    let d = &r.entry.draft;
    let gone = r.starts(i64::MIN, t, usize::MAX, false).len() as i64 - r.entry.more.iter().filter(|m| **m < t).count() as i64;
    let mut rest = Row::new(r.calendar_id, new_uid(origin)?, r.entry.clone());
    rest.entry.sequence = 0;
    // Through the day before, by the clock of the event. A second before that time would be on the same day, which Microsoft and people take for
    // the last one.
    let z = zone_of(d);
    let last = Until::through(local(t, &z).div_euclid(DAY) - 1, d.all_day, &z);
    let long = d.end - d.start;
    if let Some(rule) = Rule::parse(&d.repeats) {
        rest.entry.draft.repeats = Rule { count: rule.count.map(|n| (n - gone).max(1)), ..rule.clone() }.write();
        r.entry.draft.repeats = Rule { count: None, until: Some(last), ..rule }.write();
    }
    (rest.entry.draft.start, rest.entry.draft.end) = (t, t + long);
    for (a, b) in [(&mut r.entry.more, &mut rest.entry.more), (&mut r.entry.without, &mut rest.entry.without)] { b.retain(|x| *x >= t); a.retain(|x| *x < t) }
    let (before, after) = std::mem::take(&mut r.times).into_iter().partition(|x| x.moved.original_start < t);
    (r.times, rest.times) = (before, after);
    for x in &mut rest.times { (x.remote_id, x.etag, x.dirty, x.tell) = (None, String::new(), 1, 0) }
    r.ends = None;
    Ok(rest)
}

impl Store {
    /// In the order they came, those of Ugot first.
    pub fn calendars(&self) -> Result<Vec<Calendar>> {
        let c = self.read();
        let mut s = c.prepare_cached("SELECT id, origin, account_id, remote_id, name, color, writable, shown, source_id FROM calendars ORDER BY origin != 'ugot', source_id, id")?;
        let mut v: Vec<Calendar> = s.query_map([], |r| Ok(Calendar { id: r.get(0)?, origin: r.get(1)?, account_id: r.get(2)?, remote_id: r.get(3)?, name: r.get(4)?, color: r.get(5)?, writable: r.get(6)?, shown: r.get(7)?, source_id: r.get(8)? }))?.collect::<rusqlite::Result<_>>()?;
        // The one that is always there has no name of its own.
        for k in v.iter_mut().filter(|k| k.origin == Origin::Ugot && k.remote_id.is_empty() && k.name == "Calendar") { k.name = lang::tr(lang::mark("Calendar")).into() }
        Ok(v)
    }
    pub fn show_calendar(&self, id: i64, shown: bool) -> Result<()> {
        self.write().execute("UPDATE calendars SET shown = ? WHERE id = ?", params![shown, id])?;
        self.emit(Event::Changed);
        Ok(())
    }
    /// One more that is only here.
    pub fn add_calendar(&self, name: &str) -> Result<i64> {
        let id = self.transact(|c| add_calendar(c, name, "", None))?;
        self.emit(Event::Changed);
        Ok(id)
    }
    /// What the user calls it here, and its colour. Its service keeps its own.
    pub fn change_calendar(&self, id: i64, name: &str, color: u32) -> Result<()> {
        self.write().execute("UPDATE calendars SET name = CASE WHEN trim(?1) = '' THEN name ELSE trim(?1) END, color = ?2 WHERE id = ?3", params![name, color & 0xFF_FFFF, id])?;
        self.emit(Event::Changed);
        Ok(())
    }
    /// Only one that is Ugot's own, with all that is in it. The first one stays.
    pub fn delete_calendar(&self, id: i64) -> Result<()> {
        let n = self.write().execute("DELETE FROM calendars WHERE id = ? AND origin = 'ugot' AND id != (SELECT MIN(id) FROM calendars WHERE origin = 'ugot')", [id])?;
        if n == 0 { return Err(Error::Invalid(t!("This calendar cannot be deleted here").into())) }
        self.emit(Event::Changed);
        Ok(())
    }

    /// Everything in shown calendars that touches `from..to`, by its start. Whole days are in UTC, so for them the caller compares days:
    /// one just outside the week may be among them.
    pub fn occurrences(&self, from: i64, to: i64) -> Result<Vec<Occurrence>> { self.expanded("e.last >= ?1 AND e.first < ?2 AND k.shown", from, to) }
    fn expanded(&self, which: &str, from: i64, to: i64) -> Result<Vec<Occurrence>> {
        let c = self.read();
        let own = Own::load(&c)?;
        let mut s = c.prepare_cached(&format!("SELECT e.id, e.calendar_id, '', NULL, '', e.json, NULL, e.ends, e.dirty, 0, 0, 0, EXISTS (SELECT 1 FROM event_times t WHERE t.event_id = e.id) FROM events e INDEXED BY events_span JOIN calendars k ON k.id = e.calendar_id WHERE e.gone = 0 AND {which}"))?;
        let mut rows = s.query([from, to])?;
        let mut out = vec![];
        while let Some(r) = rows.next()? {
            let some: bool = r.get(12)?;
            let mut e = row(r)?;
            if some { e.times = times(&c, e.id)? }
            expand(&e, from, to, &own, &mut out);
        }
        out.sort_by_key(|o| (o.event.start, -o.event.end, o.event_id));
        Ok(out)
    }

    /// Mail that goes out or comes back in this time. Not what is only held for a moment so that sending can be undone.
    pub fn planned(&self, from: i64, to: i64) -> Result<Vec<Planned>> {
        let c = self.read();
        let mut out: Vec<(i64, Planned)> = vec![];
        let mut s = c.prepare_cached("SELECT id, planned, json FROM outbox WHERE planned >= ? AND planned < ? AND status != 'sending'")?;
        for r in s.query_map([from, to], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)))? {
            let (outbox_id, at, j) = r?;
            let d: crate::Draft = serde_json::from_str(&j)?;
            out.push((at, Planned::Mail { outbox_id, at, subject: d.subject, to: d.to.into_iter().chain(d.cc).chain(d.bcc).collect() }));
        }
        let mut s = c.prepare_cached("SELECT id, snoozed_until, COALESCE((SELECT subject FROM messages m WHERE m.thread_id = t.id AND m.role != 'gone' ORDER BY date DESC, id DESC LIMIT 1), '') FROM threads t WHERE snoozed_until >= ? AND snoozed_until < ?")?;
        for r in s.query_map([from, to], |r| Ok(Planned::Snoozed { thread_id: r.get(0)?, at: r.get(1)?, subject: r.get(2)? }))? { let p = r?; if let Planned::Snoozed { at, .. } = p { out.push((at, p)) } }
        for r in crate::later::between(&c, from, to)? { out.push((r.due_at, Planned::Reminder { thread_id: r.thread_id, at: r.due_at, subject: r.subject })) }
        out.sort_by_key(|p| p.0);
        Ok(out.into_iter().map(|p| p.1).collect())
    }

    /// Who can mail the guests of this event, or of a new one in this calendar.
    pub fn guest_mail(&self, calendar_id: i64, event: Option<i64>) -> Result<GuestMail> {
        let c = self.read();
        let r = event.map(|id| load(&c, id)).transpose()?.flatten();
        guest_mail(&c, calendar_id, r.as_ref())
    }
    pub fn add_event(&self, d: &EventDraft) -> Result<i64> { self.add_event_online(d, false, None) }
    /// The service mails the guests. Only the user's own click on a button that says so may lead here, and to the others like it.
    pub fn add_event_and_tell(&self, d: &EventDraft) -> Result<i64> { self.add_event_online(d, true, None) }
    /// Both of them, with a wish for an online meeting.
    pub fn add_event_online(&self, d: &EventDraft, tell: bool, online: Option<bool>) -> Result<i64> {
        let id = self.transact(|c| added(c, d, tell, online))?;
        self.emit(Event::Changed);
        Ok(id)
    }

    /// `d` is the one time that the user changed, `original_start` its name. In another calendar it is a new event.
    pub fn change_event(&self, id: i64, original_start: i64, scope: Scope, d: &EventDraft) -> Result<EventUndo> { self.change_event_online(id, original_start, scope, d, false, None) }
    pub fn change_event_and_tell(&self, id: i64, original_start: i64, scope: Scope, d: &EventDraft) -> Result<EventUndo> { self.change_event_online(id, original_start, scope, d, true, None) }
    pub fn change_event_online(&self, id: i64, original_start: i64, scope: Scope, d: &EventDraft, tell: bool, online: Option<bool>) -> Result<EventUndo> {
        self.changing(tell, |c, u| { changed(c, u, id, original_start, scope, d, tell, online)?; super::flights::follow(c, u) })
    }

    pub fn remove_event(&self, id: i64, original_start: i64, scope: Scope) -> Result<EventUndo> { self.remove_told(id, original_start, scope, false) }
    pub fn remove_event_and_tell(&self, id: i64, original_start: i64, scope: Scope) -> Result<EventUndo> { self.remove_told(id, original_start, scope, true) }
    fn remove_told(&self, id: i64, original_start: i64, scope: Scope, tell: bool) -> Result<EventUndo> {
        self.changing(tell, |c, u| { removed(c, u, id, original_start, scope, tell)?; super::flights::follow(c, u) })
    }
    pub(super) fn leaves(&self, id: i64, original_start: i64, scope: Scope, rule: Option<&str>) -> Result<Option<Leaves>> {
        let c = self.read();
        match load(&c, id)? { Some(r) => leaves(&c, &r, original_start, scope, rule), None => Ok(None) }
    }
    /// Whether something of what a change in `scope` is about is private, or may be.
    pub(super) fn hides(&self, o: &Occurrence, scope: Scope) -> Result<bool> {
        Ok(load(&self.read(), o.event_id)?.is_some_and(|r| { let raw = r.raw.as_deref(); if scope == Scope::This { r.at(o.original_start).maybe_private(raw) } else { entries(&r).any(|e| e.maybe_private(raw)) } }))
    }
    /// Whether what the host of this event changes may not arrive any more.
    pub(super) fn is_quiet(&self, id: i64) -> Result<bool> { Ok(load(&self.read(), id)?.and_then(|r| r.raw).is_some_and(|r| ics::is_quiet(&r))) }
    /// Whether the service mails guests more than once for a change to the whole series: Microsoft forgets the special times then, so each is sent again.
    pub fn mails_often(&self, id: i64) -> Result<bool> {
        let c = self.read();
        let Some(r) = load(&c, id)? else { return Ok(false) };
        let origin: Option<Origin> = c.query_row("SELECT origin FROM calendars WHERE id = ?", [r.calendar_id], |r| r.get(0)).optional()?;
        Ok(origin == Some(Origin::Microsoft) && r.repeats() && !(r.times.is_empty() && r.entry.without.is_empty()))
    }
    /// Whether undo cannot bring this one back once it is deleted: the user has to know before.
    pub fn gone_for_good(&self, id: i64, original_start: i64, scope: Scope) -> Result<bool> {
        let c = self.read();
        let Some(r) = load(&c, id)? else { return Ok(false) };
        let origin: Option<Origin> = c.query_row("SELECT origin FROM calendars WHERE id = ?", [r.calendar_id], |r| r.get(0)).optional()?;
        let all = !r.repeats() || match scope { Scope::All => true, Scope::This => false, Scope::Following => r.starts(i64::MIN, i64::MAX, 1, true).first().is_none_or(|f| original_start <= *f) };
        Ok(all && origin.is_some_and(|o| mac_guests(o, &r)))
    }
    pub(super) fn changing(&self, tell: bool, f: impl FnOnce(&Connection, &mut EventUndo) -> Result<()>) -> Result<EventUndo> {
        let mut u = EventUndo { told: tell, ..Default::default() };
        self.transact(|c| {
            f(c, &mut u)?;
            let made = u.made.iter().filter_map(|id| load(c, *id).transpose()).collect::<Result<Vec<_>>>()?;
            u.told = tell && u.before.iter().chain(&made).any(|r| entries(r).any(|e| !e.draft.guests.is_empty()));
            Ok(())
        })?;
        self.emit(Event::Changed);
        Ok(u)
    }

    /// Whether the guests have heard about this from the service, so that only [`Store::undo_event_and_tell`] can take it back.
    /// Ask before that button is shown; [`Store::undo_event`] refuses then.
    pub fn undo_tells(&self, u: &EventUndo) -> Result<bool> { undo_tells(&self.read(), u) }
    /// Everything as it was before, also the answer that is kept beside an invitation. What a service has already heard about, it is told
    /// anew. Refused where the guests have heard about it too: they would be left with something else than the user.
    pub fn undo_event(&self, u: EventUndo) -> Result<()> { self.undo_told(u, false) }
    pub fn undo_event_and_tell(&self, u: EventUndo) -> Result<()> { self.undo_told(u, true) }
    fn undo_told(&self, mut u: EventUndo, tell: bool) -> Result<()> {
        // What the service has not heard about can be taken back without a word to anybody.
        self.transact(|c| {
            if !tell && undo_tells(c, &u)? { return Err(Error::Invalid(t!("The guests have already been told. The service of this calendar would mail them again.").into())) }
            may_return(c, &u)?;
            let own = Own::load(c)?;
            for n in &u.answers {
                // Where the service's own copy took its place since, that one is still the user's calendar and only loses the answer.
                let Some(id) = u.made.first().copied().or(u.before.first().map(|r| r.id)) else { continue };
                if load(c, id)?.is_some_and(|r| !r.gone) { continue }
                take_back(c, &own, n, u.before.first())?;
                (u.made, u.before) = (vec![], vec![]);
            }
            for id in u.made { if let Some(r) = load(c, id)? { let (_, far) = into(c, r.calendar_id)?; let tell = tell && r.remote_id.is_some(); remove(c, r, far, tell)? } }
            for mut r in u.before {
                let (origin, far) = into(c, r.calendar_id)?;
                let gone = || Error::Invalid(t!("macOS has deleted this meeting already, and it lets no app invite the guests again. Make it anew in the Calendar app of this Mac.").into());
                match load(c, r.id)? {
                    Some(now) if now.gone && mac_guests(origin, &r) && leaving(c, r.id)? => return Err(gone()),
                    Some(now) => {
                        may_unsay(origin, &own, &now, &r)?;
                        // Deleted by somebody else since then: that stays, and the rest is undone.
                        if origin == Origin::Microsoft {
                            let lost: Vec<i64> = now.entry.without.iter().copied().chain(now.times.iter().map(|x| x.moved.original_start)).filter(|t| deleted_there(&now, &r, *t)).collect();
                            r.times.retain(|x| !lost.contains(&x.moved.original_start) || x.moved.entry.cancelled);
                            for t in lost { if r.time(t).is_none() && !r.entry.without.contains(&t) { r.entry.without.push(t) } }
                        }
                        meetings::back(origin, &mut r, &now)?;
                        if now.etag != r.etag { r.tell = 0; for t in &mut r.times { t.tell = 0 } }
                        (r.entry.served, r.entry.guests_here) = (now.entry.served, now.entry.guests_here);
                        for t in &mut r.times {
                            let same = now.time(t.moved.original_start);
                            if same.is_none_or(|s| s.moved != t.moved) { t.dirty += far }
                            if let Some(s) = same { (t.remote_id, t.etag) = (s.remote_id.clone(), s.etag.clone()); t.dirty = t.dirty.max(s.dirty + i64::from(s.moved != t.moved) * far) }
                        }
                        // The service has it as a time of its own, so it is told that this one is like the others.
                        if far != 0 { for s in now.times.iter().filter(|s| s.remote_id.is_some() || s.dirty != 0) { if r.time(s.moved.original_start).is_none() && !r.starts(s.moved.original_start, s.moved.original_start + 1, 1, true).is_empty() { let entry = r.at(s.moved.original_start); r.times.push(Time { moved: Moved { original_start: s.moved.original_start, entry }, dirty: s.dirty + 1, ..s.clone() }) } } }
                        (r.remote_id, r.etag, r.raw) = (now.remote_id, now.etag, now.raw);
                        if own.hosts(&r.entry) { r.entry.sequence = r.entry.sequence.max(now.entry.sequence) }
                        r.dirty = now.dirty;
                    }
                    // Deleted there meanwhile: it becomes a new one. Somebody else's keeps its name, or their mails would not find it.
                    None if mac_guests(origin, &r) => return Err(gone()),
                    None => { meetings::again(&mut r); let raw = r.raw.clone(); for e in r.times.iter_mut().map(|t| &mut t.moved.entry).chain([&mut r.entry]) { e.settle(origin, raw.as_deref()) } if r.remote_id.is_some() && (origin != Origin::CalDav || own.hosts(&r.entry)) { r.uid = new_uid(origin)? } r.raw = r.raw.filter(|_| origin == Origin::CalDav); (r.remote_id, r.etag, r.dirty, r.tell) = (None, String::new(), 0, 0); for t in &mut r.times { (t.remote_id, t.etag, t.dirty, t.tell) = (None, String::new(), far, 0) } }
                }
                r.gone = false;
                touched(&mut r, far, &own);
                told(&mut r, tell && far != 0);
                put(c, &r)?;
            }
            super::flights::restore(c, u.trips)?;
            // One that was given since then stays.
            for n in u.answers { c.execute("UPDATE invitations SET answer = ? WHERE message_id = ? AND answer = ?", params![n.kept, n.mail, serde_json::to_string(&n.now)?])?; }
            Ok(())
        })?;
        self.emit(Event::Changed);
        Ok(())
    }

    /// Every word has to be in it, in any order. What comes next stands first, then what was last. Of a repeating event only the nearest time.
    pub fn find_events(&self, text: &str, limit: usize) -> Result<Vec<Occurrence>> {
        let words: Vec<String> = apart(text).to_lowercase().split_whitespace().take(20).map(String::from).collect();
        if words.is_empty() { return Ok(vec![]) }
        let c = self.read();
        let own = Own::load(&c)?;
        let mut s = c.prepare_cached(&format!("{ROW} WHERE gone = 0 AND calendar_id IN (SELECT id FROM calendars WHERE shown) AND NOT EXISTS (SELECT 1 FROM json_each(?) w WHERE instr(words, w.value) = 0)"))?;
        let rows: Vec<Row> = s.query_map([serde_json::to_string(&words)?], row)?.collect::<rusqlite::Result<_>>()?;
        let now = now_ms();
        let mut out = vec![];
        for mut r in rows {
            r.times = times(&c, r.id)?;
            if !r.repeats() { expand(&r, i64::MIN, i64::MAX, &own, &mut out); continue }
            let mut near = vec![];
            for (from, to) in [(now, now + 400 * DAY * 1000), (now - 400 * DAY * 1000, now)] { if near.is_empty() { expand(&r, from, to, &own, &mut near) } }
            if near.is_empty() { expand(&r, i64::MIN, i64::MAX, &own, &mut near) }
            // One that was changed by itself may be the only one with these words.
            let has = |o: &Occurrence| { let d = &o.event; let all = apart(&[d.title.as_str(), &d.place, &d.notes].into_iter().chain(d.guests.iter().flat_map(|g| [g.name.as_str(), &g.email])).collect::<Vec<_>>().join("\n")).to_lowercase(); words.iter().all(|w| all.contains(w)) };
            if !near.iter().any(has) { near.clear(); expand(&Row { entry: Entry { draft: EventDraft { repeats: String::new(), ..r.entry.draft.clone() }, more: vec![i64::MAX], without: vec![], ..r.entry.clone() }, ..r.clone() }, i64::MIN, i64::MAX, &own, &mut near) }
            near.retain(has);
            out.extend(near.into_iter().min_by_key(|o| (o.event.end < now, (o.event.start - now).abs())));
        }
        out.sort_by_key(|o| (o.event.end < now, (o.event.start - now).abs()));
        out.truncate(limit);
        Ok(out)
    }

    /// Reads a calendar file into a calendar of its own, called `name`. What is here already, from this file or any calendar, is left alone.
    pub fn import_ics(&self, name: &str, text: &str) -> Result<Imported> {
        let f = ics::read(text, &zones::here())?;
        let done = self.transact(|c| {
            let name = [name.trim(), f.name.as_str(), "Calendar"].into_iter().find(|n| !n.is_empty()).unwrap_or_default().to_string();
            let mark = format!("file:{name}");
            let there: Option<i64> = c.query_row("SELECT id FROM calendars WHERE origin = 'ugot' AND remote_id = ?", [&mark], |r| r.get(0)).optional()?;
            let mut done = Imported { calendar_id: there.unwrap_or(0), added: 0, skipped: f.unread, changed: 0, cut: f.cut };
            for e in &f.events {
                let known: Option<(i64, i64, bool)> = c.prepare_cached("SELECT id, calendar_id, edited FROM events WHERE uid = ? AND gone = 0 ORDER BY calendar_id = ? DESC LIMIT 1")?.query_row(params![e.uid, done.calendar_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
                if let Some((id, k, edited)) = known {
                    let old = if k == done.calendar_id && !edited { load(c, id)? } else { None };
                    let newer = |o: &Row| (e.entry.sequence, e.entry.changed) > (o.entry.sequence, o.entry.changed) || (e.entry.sequence, e.entry.changed) == (o.entry.sequence, o.entry.changed) && o.found() != placed(e, k);
                    match old.filter(newer) { Some(o) => { put(c, &Row { id, ..from_found(e, k) })?; debug_assert!(o.id == id); done.changed += 1 } None => done.skipped += 1 }
                    continue
                }
                if done.calendar_id == 0 { done.calendar_id = add_calendar(c, &name, &mark, f.color)? }
                put(c, &from_found(e, done.calendar_id))?;
                done.added += 1;
            }
            if done.calendar_id == 0 { done.calendar_id = c.query_row("SELECT COALESCE((SELECT calendar_id FROM events WHERE uid = ?), (SELECT MIN(id) FROM calendars WHERE origin = 'ugot'))", [f.events.first().map_or("", |e| &e.uid)], |r| r.get(0))? }
            Ok(done)
        })?;
        self.emit(Event::Changed);
        Ok(done)
    }
    /// A calendar with everything in it, for the user's own other app. For somebody else there is [`Store::export_calendar`].
    pub fn export_ics(&self, calendar_id: i64) -> Result<String> {
        Ok(ics::write(&rows_of(&self.read(), calendar_id)?.iter().map(Row::found).collect::<Vec<_>>(), ""))
    }

    /// Whom an invitation to this event, or news about it, would be mailed to. Nobody when somebody else is the host.
    /// Whether anything of this event is private, or may be.
    pub(super) fn is_hidden(&self, id: i64) -> Result<bool> { Ok(load(&self.read(), id)?.is_some_and(|r| entries(&r).any(|e| e.maybe_private(r.raw.as_deref())))) }
    pub(super) fn draft_of(&self, id: i64) -> Result<Option<EventDraft>> { Ok(load(&self.read(), id)?.filter(|r| !r.gone).map(|r| r.entry.draft)) }
    pub fn guests_ready(&self, id: i64) -> Result<Vec<Guest>> {
        let c = self.read();
        let own = Own::load(&c)?;
        let Some(r) = load(&c, id)? else { return Ok(vec![]) };
        if !own.hosts(&r.entry) { return Ok(vec![]) }
        let mut all: BTreeMap<String, Guest> = BTreeMap::new();
        for e in r.times.iter().map(|t| &t.moved.entry).chain([&r.entry]) { for g in e.draft.guests.iter().filter(|g| !g.organizer && !own.is(e, g)) { all.insert(g.email.clone(), g.clone()); } }
        Ok(all.into_values().collect())
    }

    /// Those whose time has come since the last call. None twice, and none for what is over, such as after a night without Ugot.
    /// The Mac shows alerts for its own calendars itself, so those are not among them.
    pub fn due_alerts(&self, now: i64) -> Result<Vec<Alert>> {
        const SEEN: &str = "calendar_alerts";
        // Written down only when there was something: nobody else's disk has to wake up every minute.
        let mut last = self.alerts_seen();
        let kept = self.setting::<i64>(SEEN)?;
        let since = last.or(kept).unwrap_or(now - 5 * 60_000).min(now);
        // Whole days begin when they do here, not in London.
        let here = super::zones::system();
        let furthest: i64 = self.read().query_row("SELECT COALESCE(MAX(alert), -1000000) FROM events WHERE alert IS NOT NULL AND last > ?", [since - 15 * DAY * 1000], |r| r.get(0))?;
        let mut out = vec![];
        if furthest > -1_000_000 {
            let to = now.saturating_add(furthest.max(0) * 60_000 + DAY * 1000);
            for o in self.expanded("e.last >= ?1 AND e.first < ?2 AND k.shown AND e.alert IS NOT NULL AND k.origin != 'system'", since - 15 * DAY * 1000, to)? {
                if o.cancelled || o.answer == Some(Answer::No) { continue }
                let d = &o.event;
                let real = |t: i64| if d.all_day { moment(t.div_euclid(1000), &here).unwrap_or(t) } else { t };
                // Several for one event at once are one.
                let due = d.alerts.iter().filter(|m| { let at = real(d.start) - i64::from(**m) * 60_000; at > since && at <= now }).min();
                if let Some(m) = due.filter(|m| real(d.end) > now || **m < 0) { out.push(Alert { event_id: o.event_id, original_start: o.original_start, start: d.start, all_day: d.all_day, title: d.title.clone(), place: d.place.clone(), join: o.join.clone(), minutes: *m }) }
            }
        }
        // The first time too, so that what comes due while Ugot is closed is not missed.
        if !out.is_empty() || kept.is_none() && furthest > -1_000_000 { self.set_setting(SEEN, &now)? }
        *last = Some(now);
        Ok(out)
    }
    /// All that are to come in so many days, by when. For a phone, whose system shows them although Ugot may not run then.
    pub fn alerts_ahead(&self, now: i64, days: i64) -> Result<Vec<(i64, Alert)>> {
        let here = super::zones::system();
        let until = now + days * DAY * 1000;
        let furthest: i64 = self.read().query_row("SELECT COALESCE(MAX(alert), -1000000) FROM events WHERE alert IS NOT NULL AND last > ?", [now - 2 * DAY * 1000], |r| r.get(0))?;
        let mut out = vec![];
        if furthest <= -1_000_000 { return Ok(out) }
        for o in self.expanded("e.last >= ?1 AND e.first < ?2 AND k.shown AND e.alert IS NOT NULL AND k.origin != 'system'", now - 2 * DAY * 1000, until + furthest.max(0) * 60_000 + DAY * 1000)? {
            if o.cancelled || o.answer == Some(Answer::No) { continue }
            let d = &o.event;
            let begins = if d.all_day { moment(d.start.div_euclid(1000), &here).unwrap_or(d.start) } else { d.start };
            for m in &d.alerts {
                let at = begins - i64::from(*m) * 60_000;
                if at > now && at <= until { out.push((at, Alert { event_id: o.event_id, original_start: o.original_start, start: d.start, all_day: d.all_day, title: d.title.clone(), place: d.place.clone(), join: o.join.clone(), minutes: *m })) }
            }
        }
        out.sort_by_key(|(at, a)| (*at, a.event_id));
        Ok(out)
    }
}

pub(super) fn added(c: &Connection, d: &EventDraft, tell: bool, online: Option<bool>) -> Result<i64> {
    let (origin, far) = into(c, d.calendar_id)?;
    if tell { may_tell(c, d.calendar_id, None)? }
    let d = checked(c, d, false)?;
    let mut r = Row::new(d.calendar_id, new_uid(origin)?, Entry { join: ics::join_link([d.place.as_str(), &d.notes]), ..Entry::new(d) });
    r.entry.guests_here = keeps_here(origin);
    let old = r.entry.clone();
    meetings::wish(&mut r.entry, &old, online, origin);
    touched(&mut r, far, &Own::load(c)?);
    told(&mut r, tell);
    r.entry.sequence = 0;
    put(c, &r)
}
#[allow(clippy::too_many_arguments)]
pub(super) fn changed(c: &Connection, u: &mut EventUndo, id: i64, original_start: i64, scope: Scope, d: &EventDraft, tell: bool, online: Option<bool>) -> Result<()> {
    let own = Own::load(c)?;
    let (mut r, origin, far) = to_change(c, id, tell)?;
    let (to, there) = into(c, d.calendar_id)?;
    u.before.push(r.clone());
    let first = r.starts(i64::MIN, i64::MAX, 1, true).first().copied();
    let scope = if !r.repeats() || scope == Scope::Following && first.is_none_or(|f| original_start <= f) { Scope::All } else { scope };
    if r.repeats() && r.starts(original_start, original_start.saturating_add(1), 1, false).is_empty() { return Err(Error::Invalid(t!("That event is gone").into())) }
    let shown = r.at(original_start).draft;
    let moves = d.calendar_id != r.calendar_id;
    let who = |d: &EventDraft| d.guests.iter().map(|g| g.email.trim().to_lowercase()).collect::<HashSet<_>>();
    let others = who(d) != who(&shown);
    if mac_guests(origin, &r) && (others || scope == Scope::Following && !moves) { return Err(Error::Invalid(t!("macOS lets no app invite the guests of a meeting or take them off, and this change would need that. Make it in the Calendar app of this Mac. Nothing was changed.").into())) }
    if others && r.entry.host_hidden {
        if far != 0 { return Err(Error::Invalid(t!("The calendar does not say under which mail address the host of this event can be reached, so its guests can only be changed where it comes from. Nothing was changed.").into())) }
        // Only here: from now on it is the user's own.
        for e in r.times.iter_mut().map(|t| &mut t.moved.entry).chain([&mut r.entry]) { e.host_hidden = false }
    }
    let given = d;
    let mut d = checked(c, d, r.entry.host_hidden)?;
    if !moves { known::untouched(given, &shown, &mut d) }
    known::leave_private(&mut r, given, &shown);
    if moves { may_move(c, &own, &r, d.calendar_id, tell)? }
    if tell && moves { may_tell(c, d.calendar_id, None)? }
    let anew = |mut n: Row| -> Result<Row> {
        if online.is_some() { let old = n.entry.clone(); meetings::wish(&mut n.entry, &old, online, to) }
        meetings::moved(&mut n, to);
        let raw = n.raw.take();
        for e in n.times.iter_mut().map(|t| &mut t.moved.entry).chain([&mut n.entry]) { e.settle(to, raw.as_deref()) }
        (n.id, n.calendar_id, n.uid, n.remote_id, n.etag, n.raw, n.dirty, n.tell, n.entry.served) = (0, d.calendar_id, new_uid(to)?, None, String::new(), None, 0, 0, false);
        for t in &mut n.times { (t.remote_id, t.etag, t.dirty, t.tell, t.moved.entry.served) = (None, String::new(), there, 0, false) }
        n.entry.guests_here = keeps_here(to);
        for t in &mut n.times { t.moved.entry.guests_here = keeps_here(to) }
        touched(&mut n, there, &own);
        told(&mut n, tell);
        n.entry.sequence = 0;
        Ok(n)
    };
    match scope {
        Scope::All => {
            change_all(&mut r, &shown, &d, far);
            if moves { u.made.push(put(c, &anew(r.clone())?)?); return remove(c, u.before[0].clone(), far, tell) }
            meetings::wish(&mut r.entry, &u.before[0].entry, online, origin);
            unheard(&mut r.entry, &u.before[0].entry.draft, origin, tell);
            touched(&mut r, far, &own);
            told(&mut r, tell);
        }
        Scope::This if moves => {
            let mut single = Entry { draft: EventDraft { repeats: String::new(), ..d.clone() }, ..r.at(original_start) };
            single.learned(&shown, &d);
            u.made.push(put(c, &anew(Row { raw: r.raw.clone(), ..Row::new(d.calendar_id, String::new(), single) })?)?);
            u.deleted = Some(original_start);
            cancel(&mut r, original_start, far, tell);
        }
        Scope::This => {
            let mut entry = Entry { draft: EventDraft { repeats: String::new(), ..d.clone() }, ..r.at(original_start) };
            entry.learned(&shown, &d);
            meetings::wish(&mut entry, &r.at(original_start), online, origin);
            entry.sequence += i64::from(own.hosts(&entry));
            unheard(&mut entry, &shown, origin, tell);
            set_time(&mut r, original_start, entry, far);
            time_told(&mut r, original_start, tell);
            r.edited = true;
        }
        Scope::Following => {
            let mut rest = split(&mut r, original_start, to)?;
            rest.raw = r.raw.clone();
            // The rule the user saw is that of the whole.
            let d = EventDraft { repeats: if d.repeats == u.before[0].entry.draft.repeats { rest.entry.draft.repeats.clone() } else { d.repeats.clone() }, ..d.clone() };
            change_all(&mut rest, &shown, &d, there);
            let rest = anew(rest)?;
            u.made.push(put(c, &rest)?);
            touched(&mut r, far, &own);
            told(&mut r, tell);
        }
    }
    debug_assert!(r.id == id && (origin == Origin::Ugot) == (far == 0));
    put(c, &r).map(|_| ())
}
pub(super) fn removed(c: &Connection, u: &mut EventUndo, id: i64, original_start: i64, scope: Scope, tell: bool) -> Result<()> {
    let host = tell && match load(c, id)? { Some(r) => leaves(c, &r, original_start, scope, None)?.is_some_and(|l| l.tell), None => false };
    let (mut r, origin, far) = to_change(c, id, tell && !host)?;
    u.before.push(r.clone());
    let first = r.starts(i64::MIN, i64::MAX, 1, true).first().copied();
    match scope {
        Scope::This if r.repeats() => { u.deleted = Some(original_start); cancel(&mut r, original_start, far, tell) }
        Scope::Following if r.repeats() && first.is_some_and(|f| original_start > f) => { split(&mut r, original_start, origin)?; touched(&mut r, far, &Own::load(c)?); told(&mut r, tell) }
        _ => return remove(c, r, far, tell),
    }
    // Nothing is left of it.
    let empty = r.starts(i64::MIN, i64::MAX, r.times.len() + 1, true).iter().all(|t| r.time(*t).is_some_and(|x| x.moved.entry.cancelled));
    if empty && r.ends.is_none() && Rule::parse(&r.entry.draft.repeats).is_none_or(|x| x.count.is_some() || x.until.is_some()) { return remove(c, r, far, tell) }
    put(c, &r).map(|_| ())
}
/// Takes it away here. A service still has to hear about it.
pub(super) fn remove(c: &Connection, mut r: Row, far: i64, tell: bool) -> Result<()> {
    if far == 0 { c.execute("DELETE FROM events WHERE id = ?", [r.id])?; return Ok(()) }
    r.gone = true;
    r.dirty += 1;
    r.tell = if tell { r.dirty } else { 0 };
    put(c, &r).map(|_| ())
}
pub(super) fn set_time(r: &mut Row, t: i64, entry: Entry, far: i64) {
    let moved = Moved { original_start: t, entry };
    match r.times.iter_mut().find(|x| x.moved.original_start == t) { Some(x) => { x.moved = moved; x.dirty += far } None => { r.times.push(Time { moved, remote_id: None, etag: String::new(), dirty: far, tell: 0 }); r.times.sort_by_key(|x| x.moved.original_start) } }
}
pub(super) fn cancel(r: &mut Row, t: i64, far: i64, tell: bool) { let e = Entry { cancelled: true, ..r.at(t) }; set_time(r, t, e, far); time_told(r, t, tell); r.edited = true }

pub(crate) fn add_calendar(c: &Connection, name: &str, mark: &str, color: Option<u32>) -> Result<i64> {
    let name = name.trim();
    if name.is_empty() { return Err(Error::Invalid(t!("A calendar needs a name").into())) }
    c.execute("INSERT INTO calendars (origin, remote_id, name, color) VALUES ('ugot', ?, ?, ?)", params![mark, name.chars().take(200).collect::<String>(), match color { Some(x) => x, None => next_color(c)? }])?;
    Ok(c.last_insert_rowid())
}
pub(crate) fn next_color(c: &Connection) -> Result<u32> { Ok(COLORS[c.query_row("SELECT COUNT(*) FROM calendars", [], |r| r.get::<_, i64>(0))? as usize % COLORS.len()]) }
fn placed(f: &Found, calendar: i64) -> Found { let mut f = f.clone(); f.entry.draft.calendar_id = calendar; f.times.sort_by_key(|t| t.original_start); for t in &mut f.times { t.entry.draft.calendar_id = calendar } f }
pub(crate) fn from_found(f: &Found, calendar: i64) -> Row {
    let f = placed(f, calendar);
    Row { times: f.times.into_iter().map(|moved| Time { moved, remote_id: None, etag: String::new(), dirty: 0, tell: 0 }).collect(), ..Row::new(calendar, f.uid, f.entry) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A calendar of a service, without one.
    fn service(s: &Store, origin: Origin, mails: bool) -> i64 {
        s.transact(|c| {
            c.execute("INSERT INTO calendar_sources (origin, title, username, mails) VALUES (?, 'x', 'me@test.dev', ?)", params![origin, mails])?;
            c.execute("INSERT INTO calendars (source_id, origin, remote_id, name, color) VALUES (?, ?, 'r', 'x', 0)", params![c.last_insert_rowid(), origin])?;
            Ok(c.last_insert_rowid())
        }).unwrap()
    }
    fn draft(calendar_id: i64) -> EventDraft {
        let g = |e: &str, organizer| Guest { email: e.into(), name: String::new(), answer: Answer::Waiting, organizer };
        EventDraft { calendar_id, title: "Lunch".into(), start: 1_767_571_200_000, end: 1_767_574_800_000, all_day: false, zone: "UTC".into(), place: String::new(), notes: String::new(), repeats: String::new(), guests: vec![g("me@test.dev", true), g("ann@test.dev", false)], alerts: vec![], free: false, ..Default::default() }
    }
    fn get(s: &Store, id: i64) -> Row { load(&s.read(), id).unwrap().unwrap() }
    /// As after an upload: the service has it, and the guests too where it was told to mail them.
    fn uploaded(s: &Store, id: i64, etag: &str) { let r = get(s, id); let served = r.entry.served || r.tell != 0; s.transact(|c| put(c, &Row { remote_id: Some("e".into()), etag: etag.into(), dirty: 0, tell: 0, entry: Entry { served, ..r.entry.clone() }, ..r.clone() })).unwrap(); }

    #[test]
    fn nobody_is_told_without_being_asked_for() {
        let s = Store::open_in_memory().unwrap();
        let k = service(&s, Origin::Google, true);
        let d = draft(k);
        let start = d.start;
        let id = s.add_event(&d).unwrap();
        assert!(get(&s, id).dirty == 1 && get(&s, id).tell == 0 && s.guest_mail(k, Some(id)).unwrap() == GuestMail::Service);
        s.change_event(id, start, Scope::All, &d).unwrap();
        assert_eq!(get(&s, id).tell, 0);
        // The choice stays until the upload is done, whatever else is changed before that.
        s.change_event_and_tell(id, start, Scope::All, &d).unwrap();
        assert_eq!((get(&s, id).dirty, get(&s, id).tell), (3, 3));
        s.change_event(id, start, Scope::All, &d).unwrap();
        assert_eq!((get(&s, id).dirty, get(&s, id).tell), (4, 3));
        // Never told, so deleting it says nothing either.
        s.remove_event(id, start, Scope::All).unwrap();
        assert!(get(&s, id).gone && get(&s, id).tell == 0);
        let id = s.add_event_and_tell(&d).unwrap();
        assert_eq!(get(&s, id).tell, get(&s, id).dirty);
    }

    #[test]
    fn a_service_that_always_mails_is_asked_for_before_anything_changes() {
        let s = Store::open_in_memory().unwrap();
        let k = service(&s, Origin::Microsoft, true);
        let d = draft(k);
        let start = d.start;
        let id = s.add_event(&d).unwrap();
        assert!(get(&s, id).entry.guests_here, "the service must not get guests that nobody wants to mail");
        let id = { s.remove_event(id, start, Scope::All).unwrap(); s.add_event_and_tell(&d).unwrap() };
        assert!(!get(&s, id).entry.guests_here);
        uploaded(&s, id, "1");
        assert_eq!(s.guest_mail(k, Some(id)).unwrap(), GuestMail::Always);
        let was = get(&s, id);
        assert!(s.change_event(id, start, Scope::All, &d).is_err() && s.remove_event(id, start, Scope::All).is_err());
        assert_eq!(get(&s, id), was);
        let u = s.change_event_and_tell(id, start, Scope::All, &EventDraft { title: "Dinner".into(), ..d }).unwrap();
        // Before the upload nobody knows, after it they do.
        s.undo_event(u.clone()).unwrap();
        assert!(get(&s, id).entry.draft.title == "Lunch" && get(&s, id).tell == 0);
        uploaded(&s, id, "2");
        assert!(s.undo_event(u.clone()).is_err());
        s.undo_event_and_tell(u).unwrap();
        assert!(get(&s, id).tell != 0);
        s.remove_event_and_tell(id, start, Scope::All).unwrap();
        assert!(get(&s, id).gone && get(&s, id).tell == get(&s, id).dirty);
    }

    fn upload(s: &Store, k: i64, etag: &str) { for p in s.calendar_uploads(k).unwrap() { s.went_up(&p, "e", etag, None, false, &[]).unwrap() } }
    #[test]
    fn what_guests_have_heard_is_not_taken_back_behind_their_backs() {
        let s = Store::open_in_memory().unwrap();
        let k = service(&s, Origin::Google, true);
        let d = draft(k);
        let start = d.start;
        let id = s.add_event_and_tell(&d).unwrap();
        upload(&s, k, "1");
        // Nobody has heard about it yet.
        let u = s.remove_event_and_tell(id, start, Scope::All).unwrap();
        assert!(!s.undo_tells(&u).unwrap());
        s.undo_event(u).unwrap();
        upload(&s, k, "2");
        let u = s.remove_event_and_tell(id, start, Scope::All).unwrap();
        upload(&s, k, "");
        assert!(s.undo_tells(&u).unwrap() && s.undo_event(u.clone()).is_err() && s.calendar_uploads(k).unwrap().is_empty() && s.occurrences(start, start + 1).unwrap().is_empty());
        s.undo_event_and_tell(u).unwrap();
        let p = s.calendar_uploads(k).unwrap().remove(0);
        assert!(p.tell && p.remote_id.is_none() && !p.entry.guests_here, "a new one, to which they are invited");
        upload(&s, k, "3");
        // The same with a change, also where the service gives the event no new version for it.
        let id = s.occurrences(start, start + 1).unwrap()[0].event_id;
        for etag in ["4", "4"] {
            let u = s.change_event_and_tell(id, start, Scope::All, &EventDraft { title: "Dinner".into(), ..d.clone() }).unwrap();
            upload(&s, k, etag);
            assert!(s.undo_event(u.clone()).is_err() && get(&s, id).entry.draft.title == "Dinner");
            s.undo_event_and_tell(u).unwrap();
            upload(&s, k, etag);
        }
        // Told to nobody, so it can be taken back at any time.
        let u = s.change_event(id, start, Scope::All, &EventDraft { title: "Tea".into(), ..d.clone() }).unwrap();
        upload(&s, k, "5");
        s.undo_event(u).unwrap();
        upload(&s, k, "6");
        let u = s.remove_event(id, start, Scope::All).unwrap();
        upload(&s, k, "");
        s.undo_event(u).unwrap();
        assert_eq!(s.occurrences(start, start + 1).unwrap()[0].event.title, "Lunch");
    }

    #[test]
    fn a_deletion_taken_back_on_its_way_loses_nothing_and_the_user_hears_of_it() {
        for tell in [true, false] {
            let s = Store::open_in_memory().unwrap();
            let k = service(&s, Origin::Google, true);
            let d = draft(k);
            let id = s.add_event_and_tell(&d).unwrap();
            upload(&s, k, "1");
            let mut said = s.subscribe();
            let u = if tell { s.remove_event_and_tell(id, d.start, Scope::All) } else { s.remove_event(id, d.start, Scope::All) }.unwrap();
            let p = s.calendar_uploads(k).unwrap().remove(0);
            s.undo_event(u).unwrap();
            s.went_up(&p, "", "", None, false, &[]).unwrap();
            let r = get(&s, id);
            assert!(!r.gone && r.remote_id.is_none() && r.dirty != 0 && r.tell == 0 && r.entry.guests_here, "{r:?}");
            assert_eq!(std::iter::from_fn(|| said.try_recv().ok()).any(|e| matches!(e, Event::Alert { text, .. } if text.contains("Lunch"))), tell);
        }
    }

    #[test]
    fn an_event_does_not_leave_its_guests_without_a_word() {
        for origin in [Origin::Google, Origin::Microsoft] {
            let s = Store::open_in_memory().unwrap();
            let e = crate::Endpoint::new("h", 1, crate::Security::Tls);
            s.save_account(crate::NewAccount { email: "me@test.dev".into(), name: "Me".into(), provider: crate::Provider::Imap, auth: crate::AuthKind::Password, settings: crate::ServerSettings::imap(e.clone(), e, "me") }).unwrap();
            let (k, home) = (service(&s, origin, true), s.calendars().unwrap()[0].id);
            let d = draft(k);
            let to = |k: i64| EventDraft { calendar_id: k, ..d.clone() };
            let id = s.add_event_and_tell(&d).unwrap();
            uploaded(&s, id, "1");
            let was = get(&s, id);
            for scope in [Scope::All, Scope::This, Scope::Following] {
                assert!(s.change_event(id, d.start, scope, &to(home)).is_err());
                let why = s.change_event_and_tell(id, d.start, scope, &to(home)).unwrap_err().to_string();
                assert!(why.contains("guests"), "{why}");
            }
            assert!(get(&s, id) == was && s.occurrences(d.start, d.start + 1).unwrap().len() == 1);
            // Where they are cancelled and invited again by the service itself, they know.
            s.transact(|c| { c.execute("INSERT INTO calendars (source_id, origin, remote_id, name, color) SELECT source_id, origin, 'r2', 'y', 0 FROM calendars WHERE id = ?", [k])?; Ok(()) }).unwrap();
            let k2 = s.calendars().unwrap().last().unwrap().id;
            assert!(s.change_event(id, d.start, Scope::All, &to(k2)).is_err());
            s.change_event_and_tell(id, d.start, Scope::All, &to(k2)).unwrap();
            assert!(get(&s, id).tell != 0 && get(&s, id).gone && s.calendar_uploads(k2).unwrap()[0].tell);
            // Guests that the service was never told about go along, and without any it moves freely.
            for guests in [d.guests.clone(), vec![]] {
                let n = guests.len();
                let id = s.add_event(&EventDraft { guests, start: d.start + DAY * 1000, end: d.end + DAY * 1000, ..d.clone() }).unwrap();
                let r = get(&s, id);
                let there = EventDraft { calendar_id: home, ..r.entry.draft.clone() };
                // Unless the service still has some from before.
                s.transact(|c| put(c, &Row { remote_id: Some(format!("f{n}")), dirty: 0, raw: Some(r#"{"attendees":[{"email":"me@test.dev"},{"email":"Bo@test.dev"}]}"#.into()), ..r.clone() })).unwrap();
                assert!(s.change_event(id, r.entry.draft.start, Scope::All, &there).is_err());
                s.transact(|c| put(c, &Row { remote_id: Some(format!("f{n}")), dirty: 0, raw: Some(r#"{"attendees":[{"email":"me@test.dev"}]}"#.into()), ..r.clone() })).unwrap();
                let u = s.change_event(id, r.entry.draft.start, Scope::All, &there).unwrap();
                assert_eq!(get(&s, u.made[0]).entry.draft.guests.len(), n);
                s.undo_event(u).unwrap();
                s.remove_event(id, r.entry.draft.start, Scope::All).unwrap();
            }
            // Somebody else's.
            let g = |e: &str, organizer| Guest { email: e.into(), name: String::new(), answer: Answer::Yes, organizer };
            let id = s.transact(|c| put(c, &Row { remote_id: Some("h".into()), etag: "1".into(), ..Row::new(k, "h@x".into(), Entry::new(EventDraft { guests: vec![g("ann@test.dev", true), g("me@test.dev", false)], ..d.clone() })) })).unwrap();
            assert!(s.change_event(id, d.start, Scope::All, &to(home)).unwrap_err().to_string().contains("ann@test.dev"));
        }
    }

    #[test]
    fn a_calendar_knows_its_source() {
        let s = Store::open_in_memory().unwrap();
        let (a, b) = (service(&s, Origin::CalDav, false), service(&s, Origin::CalDav, false));
        let of = |id: i64| s.calendars().unwrap().into_iter().find(|k| k.id == id).unwrap().source_id;
        let all: Vec<_> = s.calendar_sources().unwrap().iter().map(|s| Some(s.id)).collect();
        assert_eq!((vec![of(a), of(b)], s.calendars().unwrap()[0].source_id), (all, None));
    }

    #[test]
    fn a_calendar_that_can_only_be_read_stays_as_it_is() {
        let s = Store::open_in_memory().unwrap();
        let k = service(&s, Origin::Link, false);
        s.write().execute("UPDATE calendars SET writable = 0 WHERE id = ?", [k]).unwrap();
        assert!(s.add_event(&draft(k)).is_err() && s.guest_mail(k, None).unwrap() == GuestMail::Ugot);
    }
}
