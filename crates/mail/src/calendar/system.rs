//! The calendars that this Mac has already, behind a trait so that tests never touch the real ones.
//!
//! macOS gives out every time of a repeating event by itself. Here they become one event again, with the times that differ.

use super::{Calendars, Down, There, Up};
use crate::{Error, Result};
use sha2::{Digest, Sha256};
use std::{collections::{BTreeMap, HashMap, HashSet}, sync::Arc};
use ugot_core::{calendar::{repeats::{Rule, Series}, sync::{Item, Push, Remote, What}, zones, Entry, Found, Moved}, now_ms, Store};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access { /// Asking shows the question of macOS.
    NotAsked, Allowed, /// Only the user can change that, in System Settings.
    Refused, /// Not a Mac.
    Unavailable }

/// One time of an event.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown { pub id: String, pub entry: Entry, /// The start that the rule gave it.
    pub original_start: i64, /// Changed by itself.
    pub detached: bool }

#[doc(hidden)]
pub trait SystemCalendars: Send + Sync {
    fn access(&self) -> Access;
    /// Shows the question if it was never answered, and waits for the answer.
    fn ask(&self) -> Access;
    fn calendars(&self) -> Result<Vec<Remote>, String>;
    /// Every time in at most four years.
    fn events(&self, calendar: &str, from: i64, to: i64) -> Result<Vec<Shown>, String>;
    /// The event itself: its first time.
    fn first(&self, calendar: &str, id: &str) -> Result<Option<Shown>, String>;
    /// `id` `None`: a new one. `one`: only this time of it, by its original start and where it is now. `to` `None`: take it away.
    /// Gives the id.
    fn put(&self, calendar: &str, id: Option<&str>, one: Option<(i64, i64)>, to: Option<&Entry>) -> Result<String, String>;
    /// Calls back whenever another app, or a sync, changed something.
    fn watch(&self, heard: Box<dyn Fn() + Send + Sync>);
}
#[doc(hidden)]
#[derive(Clone)]
pub struct System(pub Option<Arc<dyn SystemCalendars>>);
impl Default for System {
    #[cfg(target_os = "macos")]
    fn default() -> Self { Self(Some(Arc::new(super::eventkit::EventKit::default()))) }
    #[cfg(not(target_os = "macos"))]
    fn default() -> Self { Self(None) }
}
impl std::fmt::Debug for System { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("System") } }
impl System {
    pub(crate) fn access(&self) -> Access { self.0.as_ref().map_or(Access::Unavailable, |s| s.access()) }
    pub(crate) fn ask(&self) -> Access { self.0.as_ref().map_or(Access::Unavailable, |s| s.ask()) }
}
pub(crate) fn refused() -> Error { Error::SignIn(t!("macOS does not let Ugot see your calendars. Allow it in System Settings under Privacy & Security, Calendars, and try again.").into()) }

pub(crate) struct OnThisMac(pub System, pub Store);
type Real = dyn SystemCalendars;
const YEAR: i64 = 365 * 86_400_000;

impl OnThisMac {
    /// Never on a thread that others wait for.
    async fn with<T: Send + 'static>(&self, f: impl FnOnce(&Real) -> Result<T, String> + Send + 'static) -> Result<T> {
        let s = self.0.0.clone().ok_or_else(refused)?;
        tokio::task::spawn_blocking(move || if s.access() == Access::Allowed { f(&*s).map_err(Error::Server) } else { Err(refused()) }).await.unwrap_or(Err(Error::Closed))
    }
}

/// Has to stay the same from one Ugot to the next, or everything looks changed elsewhere, and what waits here is lost. So what
/// 0.1.6 knew is written as it wrote it, and what came later only where there is something to say.
pub(super) fn version(f: &Found) -> String {
    let e = |e: &Entry| (e.draft.end_zone.clone(), e.draft.private, e.draft.color);
    let later: Vec<_> = f.times.iter().map(|m| (m.original_start, e(&m.entry))).chain([(i64::MIN, e(&f.entry))]).filter(|x| x.1 != Default::default()).collect();
    let more = if later.is_empty() { String::new() } else { format!("{later:?}") };
    hash(&format!("{:?}{more}", first::Found::from(f)))
}
fn hash(s: &str) -> String { Sha256::digest(s).iter().take(16).map(|b| format!("{b:02x}")).collect() }
/// As the iPhone builds before 0.1.7 wrote it: they did not know of a hidden host, nor of what came later.
fn on_iphone(f: &Found) -> String { hash(&format!("{:?}", first::Found::from(f)).replace(", host_hidden: false }", " }").replace(", host_hidden: true }", " }")) }
/// An event with the fields that it had in 0.1.6, by the same names and in the same order. Never add one here.
mod first {
    #![allow(dead_code)]
    use ugot_core::calendar as now;
    #[derive(Debug)] pub struct Found { uid: String, entry: Entry, times: Vec<Moved> }
    #[derive(Debug)] struct Moved { original_start: i64, entry: Entry }
    #[derive(Debug)] struct Entry { draft: EventDraft, more: Vec<i64>, without: Vec<i64>, join: Option<String>, me: Option<String>, sequence: i64, changed: i64, cancelled: bool, guests_here: bool, served: bool, host_hidden: bool }
    #[derive(Debug)] struct EventDraft { calendar_id: i64, title: String, start: i64, end: i64, all_day: bool, zone: String, place: String, notes: String, repeats: String, guests: Vec<Guest>, alerts: Vec<i32>, free: bool }
    #[derive(Debug)] struct Guest { email: String, name: String, answer: now::Answer, organizer: bool }
    impl From<&now::Found> for Found { fn from(f: &now::Found) -> Self { Self { uid: f.uid.clone(), entry: entry(&f.entry), times: f.times.iter().map(|m| Moved { original_start: m.original_start, entry: entry(&m.entry) }).collect() } } }
    fn entry(e: &now::Entry) -> Entry {
        let d = &e.draft;
        let guests = d.guests.iter().map(|g| Guest { email: g.email.clone(), name: g.name.clone(), answer: g.answer, organizer: g.organizer }).collect();
        let draft = EventDraft { calendar_id: d.calendar_id, title: d.title.clone(), start: d.start, end: d.end, all_day: d.all_day, zone: d.zone.clone(), place: d.place.clone(), notes: d.notes.clone(), repeats: d.repeats.clone(), guests, alerts: d.alerts.clone(), free: d.free };
        Entry { draft, more: e.more.clone(), without: e.without.clone(), join: e.join.clone(), me: e.me.clone(), sequence: e.sequence, changed: e.changed, cancelled: e.cancelled, guests_here: e.guests_here, served: e.served, host_hidden: e.host_hidden }
    }
}
/// Whether `f` is what was here under `etag`. Its link may be one that Ugot did not know as a call before.
fn is(f: &Found, etag: &str) -> bool {
    let plain = || { let mut f = f.clone(); f.entry.join = None; for m in &mut f.times { m.entry.join = None } f };
    [f, &plain()].iter().any(|f| version(f) == etag || on_iphone(f) == etag)
}
fn item(found: Found) -> Item { Item { remote_id: found.uid.clone(), etag: version(&found), raw: None, what: What::Event { found, whole: true } } }

/// Puts the times of one event together again. `from..to` is where they were looked for.
fn together(first: Shown, times: Vec<Shown>, from: i64, to: i64) -> Found {
    let (mut entry, d) = (first.entry, times);
    let zone = zones::zone(&entry.draft.zone).unwrap_or_else(zones::utc);
    if let Some(rule) = Rule::parse(&entry.draft.repeats) {
        let there: HashSet<i64> = d.iter().map(|t| t.original_start).collect();
        let s = Series { first: entry.draft.start, all_day: entry.draft.all_day, zone: &zone, rule: Some(&rule), last: None, more: &[], without: &[] };
        // One that the rule has and macOS does not show was taken away. At the edges a changed one may just be outside.
        entry.without = s.starts(from.max(entry.draft.start), to, 5000).into_iter().filter(|t| !there.contains(t)).collect();
    }
    let mut times: Vec<Moved> = d.into_iter().filter(|t| t.detached).map(|t| Moved { original_start: t.original_start, entry: t.entry }).collect();
    times.sort_by_key(|t| t.original_start);
    times.dedup_by_key(|t| t.original_start);
    Found { uid: first.id, entry, times }
}

fn window() -> (i64, i64) { let day = 86_400_000; let now = now_ms() / day * day; (now - 4 * YEAR, now + 4 * YEAR) }
fn all(s: &Real, calendar: &str) -> Result<Vec<Found>, String> {
    let (from, to) = window();
    let mid = from + (to - from) / 2;
    let mut by: BTreeMap<String, Vec<Shown>> = BTreeMap::new();
    for (a, b) in [(from, mid), (mid, to)] { for e in s.events(calendar, a, b)? { let v = by.entry(e.id.clone()).or_default(); if !v.iter().any(|o| o.original_start == e.original_start) { v.push(e) } } }
    let mut out = vec![];
    for (id, times) in by {
        let alone = times.len() == 1 && times[0].entry.draft.repeats.is_empty() && !times[0].detached;
        let first = if alone { Some(times[0].clone()) } else { s.first(calendar, &id)? };
        let Some(first) = first.or_else(|| times.first().cloned()) else { continue };
        out.push(together(first, times, from, to));
    }
    Ok(out)
}
fn one(s: &Real, calendar: &str, id: &str) -> Result<Option<Found>, String> { Ok(all(s, calendar)?.into_iter().find(|f| f.uid == id)) }

impl Calendars for OnThisMac {
    async fn list(&self) -> Result<Vec<Remote>> { self.with(|s| s.calendars()).await }
    async fn down(&self, calendar: &str, _: &str, _: &HashMap<String, String>) -> Result<Down> {
        let k = calendar.to_string();
        let items: Vec<Item> = self.with(move |s| all(s, &k)).await?.into_iter().map(item).collect();
        Ok(Down { all: Some(items.iter().map(|i| i.remote_id.clone()).collect()), items, sync: String::new() })
    }
    async fn up(&self, calendar: &str, p: &Push) -> Result<Up> {
        let (k, mut p, store) = (calendar.to_string(), p.clone(), self.1.clone());
        self.with(move |s| {
            // Without a version Ugot ended just after it was made, and it may lack a part.
            let new = p.remote_id.is_none() || p.etag.is_empty();
            let theirs = match &p.remote_id { Some(id) => one(s, &k, id)?, None => None };
            match (&p.remote_id, &theirs) {
                (None, _) if p.gone => return Ok(Up::Done(There::default())),
                (Some(_), None) => return Ok(if p.gone { Up::Done(There::default()) } else { Up::Clash(None) }),
                (Some(_), Some(t)) if !new && !is(t, &p.etag) && !p.wrote(None, t) => return Ok(Up::Clash(theirs.map(item))),
                _ => {}
            }
            if p.gone { return Ok(match s.put(&k, p.remote_id.as_deref(), None, None) { Ok(_) => Up::Done(There::default()), Err(e) => Up::No(e, theirs.map(item)) }) }
            if let Some(t) = &theirs {
                for m in p.times.iter_mut().map(|x| &mut x.moved) { m.entry = m.entry.over(t.times.iter().find(|o| o.original_start == m.original_start).map_or(&t.entry, |o| &o.entry)) }
                p.entry = p.entry.over(&t.entry);
            }
            if !p.entry.more.is_empty() { return Ok(Up::No(t!("The calendar of macOS keeps no single extra times.").into(), theirs.map(item))) }
            let write = || -> Result<String, String> {
                let mut id = p.remote_id.clone();
                if p.dirty || id.is_none() { id = Some(s.put(&k, id.as_deref(), None, Some(&p.entry))?) }
                let id = id.unwrap_or_default();
                if p.remote_id.is_none() { store.got_name(&p, &id).map_err(|e| e.to_string())? }
                // A new one comes with gaps that the event itself cannot say.
                if new { for t in p.entry.without.iter().filter(|t| !theirs.as_ref().is_some_and(|f| f.entry.without.contains(t))) { s.put(&k, Some(&id), Some((*t, *t)), None)?; } }
                for t in p.times.iter().filter(|t| t.dirty) {
                    let at = t.moved.original_start;
                    let old = theirs.iter().flat_map(|f| &f.times).find(|o| o.original_start == at).map_or(at, |o| o.entry.draft.start);
                    let cancelled = t.moved.entry.cancelled;
                    if cancelled && theirs.as_ref().is_some_and(|f| f.entry.without.contains(&at)) { continue }
                    s.put(&k, Some(&id), Some((at, old)), (!cancelled).then_some(&t.moved.entry))?;
                }
                Ok(id)
            };
            let done = write();
            let now = |id: &str| one(s, &k, id);
            Ok(match done {
                Ok(id) => { let f = now(&id)?; Up::Done(There { etag: f.as_ref().map(version).unwrap_or_default(), served: f.as_ref().is_some_and(|f| f.entry.served), now: f.map(item).into_iter().collect(), id, ..There::default() }) }
                // Part of it may be there.
                Err(e) => Up::No(e, match &p.remote_id { Some(id) => now(id)?.map(item), None => None }),
            })
        }).await
    }
}
