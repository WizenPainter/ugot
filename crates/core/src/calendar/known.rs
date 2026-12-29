//! What Ugot knows about an event, and what nobody has told it yet. A change that goes up holds only what the user changed: a field that
//! this version reads in another way than the one before, or that no version has read, is never taken for a wish.

use super::{repeats::{Freq, Rule, Until}, edit::keeps, export::private, ics, store::Row, zones, Entry, EventDraft, Origin};
use crate::{colors, Result};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Of [`EventDraft`]. Not the guests: whom the service knows is a question of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field { Title, Place, Notes, Start, End, AllDay, Zone, EndZone, Repeats, Alerts, Free, Private, Color }
use Field::*;
const ALL: [Field; 13] = [Title, Place, Notes, Start, End, AllDay, Zone, EndZone, Repeats, Alerts, Free, Private, Color];
/// Ugot 0.1.6 did not read these.
const LATER: [Field; 3] = [Private, Color, EndZone];

impl Field {
    fn copy(self, from: &EventDraft, to: &mut EventDraft) {
        match self {
            Title => to.title.clone_from(&from.title), Place => to.place.clone_from(&from.place), Notes => to.notes.clone_from(&from.notes),
            Start => to.start = from.start, End => to.end = from.end, AllDay => to.all_day = from.all_day, Zone => to.zone.clone_from(&from.zone), EndZone => to.end_zone.clone_from(&from.end_zone),
            Repeats => to.repeats.clone_from(&from.repeats), Alerts => to.alerts.clone_from(&from.alerts), Free => to.free = from.free, Private => to.private = from.private, Color => to.color = from.color,
        }
    }
    fn same(self, a: &EventDraft, b: &EventDraft) -> bool {
        match self {
            Title => a.title == b.title, Place => a.place == b.place, Notes => a.notes == b.notes, Start => a.start == b.start, End => a.end == b.end, AllDay => a.all_day == b.all_day, Zone => a.zone == b.zone,
            EndZone => a.end_zone == b.end_zone, Repeats => a.repeats == b.repeats, Alerts => a.alerts == b.alerts, Free => a.free == b.free, Private => a.private == b.private, Color => a.color == b.color,
        }
    }
}
/// The rule with all that its start says for it: "every week" is on the weekday it begins on, and a service may write that out.
fn meant(d: &EventDraft) -> Option<Rule> {
    let mut r = Rule::parse(&d.repeats)?;
    let z = if d.all_day { zones::utc() } else { zones::zone(&d.zone).unwrap_or_else(zones::utc) };
    let first = zones::local(d.start, &z).div_euclid(zones::DAY);
    let (_, month, day) = zones::date(first);
    if r.freq == Freq::Daily && r.interval == 1 && !r.by_day.is_empty() { r.freq = Freq::Weekly }
    let bare = r.by_day.is_empty() && r.by_month_day.is_empty();
    if r.freq == Freq::Weekly && bare { r.by_day.push((0, zones::weekday(first))) }
    if matches!(r.freq, Freq::Monthly | Freq::Yearly) && bare { r.by_month_day.push(day as i32) }
    if r.freq == Freq::Yearly && r.by_month.is_empty() && r.by_day.is_empty() { r.by_month.push(month) }
    r.by_day.sort_unstable();
    if let Some(u) = r.until { r.until = Some(Until::through(u.last(d.start, &z), true, &z)) }
    Some(r)
}
/// Whether both repeat alike, however a service writes that.
pub fn same_rule(a: &EventDraft, b: &EventDraft) -> bool { a.repeats == b.repeats || meant(a).is_some() && meant(a) == meant(b) }
/// Making a draft fit to be stored changes nothing that the user did not touch.
pub(super) fn untouched(given: &EventDraft, shown: &EventDraft, d: &mut EventDraft) { for f in [Title, Place, Notes, Alerts, Color] { if f.same(given, shown) { f.copy(shown, d) } } }

/// Notes in `now` what the user left as it is at the service, since the last time that both had the same. `was` is what was stored until now.
/// What is new there is the user's from beginning to end.
pub(super) fn note(was: Option<&Row>, now: &mut Row) {
    let was = was.filter(|w| w.remote_id.is_some() && now.remote_id.is_some());
    let left = |a: &Entry, waits: bool, b: &Entry, of: &[Field]| -> Vec<Field> { of.iter().copied().filter(|f| f.same(&a.draft, &b.draft) && (*f != Repeats || meant(&a.draft) == meant(&b.draft)) && (!waits || a.kept.contains(f))).collect() };
    now.entry.kept = was.filter(|_| now.dirty != 0).map(|w| left(&w.entry, w.dirty != 0, &now.entry, &ALL)).unwrap_or_default();
    // A series that moves loses its single times there, so they are said in full.
    let moves = now.dirty != 0 && ![Start, AllDay, Zone, Repeats].iter().all(|f| now.entry.kept.contains(f));
    // Nothing that merely stood here: a deleted one comes back in full, and one that was like its series is known only as far as that.
    for t in &mut now.times {
        let at = t.moved.original_start;
        t.moved.entry.kept = was.filter(|_| t.dirty != 0 && !moves).map(|w| { let old = w.times.iter().find(|x| x.moved.original_start == at); if old.is_some_and(|o| o.moved.entry.cancelled) { return vec![] } left(&w.at(at), old.map_or(w.dirty, |o| o.dirty) != 0, &t.moved.entry, &LATER) }).unwrap_or_default();
    }
}
/// Before it becomes another event: whether it is private is what the user leaves to the service.
pub(super) fn leave_private(r: &mut Row, given: &EventDraft, shown: &EventDraft) {
    let same = Private.same(given, shown);
    let one = |e: &mut Entry, waits: bool| { let left = same && (!waits || e.kept.contains(&Private)); e.kept.clear(); if left { e.kept.push(Private) } };
    one(&mut r.entry, r.dirty != 0);
    for t in &mut r.times { one(&mut t.moved.entry, t.dirty != 0) }
}

impl Entry {
    /// What to ask of a service that has `there` now: as here, but nothing else about what the user did not change.
    pub fn over(&self, there: &Entry) -> Entry {
        let mut e = self.clone();
        for f in self.kept.iter().chain(&self.unknown) { f.copy(&there.draft, &mut e.draft) }
        // A copy of an older Ugot does not say it. Better too much than seen by others.
        if there.unknown.contains(&Private) && self.kept.iter().chain(&self.unknown).any(|f| *f == Private) { e.draft.private = true }
        let d = &mut e.draft;
        if d.all_day || d.end_zone == d.zone { d.end_zone.clear() }
        (e.kept, e.unknown) = (vec![], vec![]);
        e
    }
    /// For a service that has nothing of it any more: nothing counts as said already.
    pub fn in_full(&self) -> Entry { Entry { kept: vec![], ..self.clone() } }
    /// The user has chosen these.
    pub(super) fn learned(&mut self, was: &EventDraft, now: &EventDraft) { self.unknown.retain(|f| f.same(was, now)) }
    /// Whether others might not be meant to see it. `raw`: what its service had said.
    pub(super) fn maybe_private(&self, raw: Option<&str>) -> bool { self.draft.private || self.unknown.contains(&Private) || self.kept.contains(&Private) && private(raw) }
    /// It becomes an event of its own at `to`. Where nobody can say whether it was private, better too much than seen by others. `raw`: what
    /// its service had said.
    pub(super) fn settle(&mut self, to: Origin, raw: Option<&str>) {
        if (self.unknown.contains(&Private) || self.kept.contains(&Private) && private(raw)) && keeps(to).private { self.draft.private = true }
        (self.kept, self.unknown) = (vec![], vec![]);
    }
}

/// Whether every part of `theirs` is from one of these. What Ugot knows nothing about cannot tell them apart.
pub(super) fn told(all: &[&Entry], theirs: &Entry) -> bool {
    let words = |a: &str, b: &str| a.split_whitespace().eq(b.split_whitespace());
    let part = |f: Field, e: &Entry| {
        let (a, b) = (&e.draft, &theirs.draft);
        e.unknown.contains(&f) || f.same(a, b) || match f {
            Title => words(&a.title, &b.title), Place => words(&a.place, &b.place), Notes => words(&a.notes, &b.notes),
            Repeats => meant(a).is_some_and(|r| Some(r) == meant(b)),
            Alerts => { let s = |v: &[i32]| { let mut v = v.to_vec(); v.sort_unstable(); v.dedup(); v }; s(&a.alerts) == s(&b.alerts) }
            _ => false,
        }
    };
    let guests = |e: &Entry| { let mut v: Vec<_> = e.draft.guests.iter().filter(|g| !g.organizer).map(|g| (g.email.clone(), g.answer)).collect(); v.sort_by(|a, b| a.0.cmp(&b.0)); v };
    let days = |v: &[i64]| { let mut v = v.to_vec(); v.sort_unstable(); v };
    let any = |f: &dyn Fn(&Entry) -> bool| all.iter().any(|e| f(e));
    if theirs.cancelled { return any(&|e| e.cancelled) }
    any(&|e| !e.cancelled) && ALL.into_iter().all(|f| any(&|e| part(f, e))) && any(&|e| e.guests_here || guests(e) == guests(theirs))
        && any(&|e| days(&e.more) == days(&theirs.more)) && any(&|e| days(&e.without) == days(&theirs.without)) && any(&|e| e.online.is_some() || e.join == theirs.join)
}

// ----------------------------------------------------------------- what the services say

/// `None`: not said.
#[derive(Debug, Clone, Default)]
pub struct Facts { pub private: Option<bool>, pub color: Option<Option<u32>>, pub end_zone: Option<String> }
fn text(v: &Value) -> &str { v.as_str().unwrap_or_default() }
fn other(start: &str, end: &str) -> String { let (a, b) = (zones::named(start), zones::named(end)); if end.is_empty() || a == b { String::new() } else { b } }
/// An event as Google writes it. It leaves out what is as usual.
pub fn google(v: &Value) -> Facts {
    Facts {
        private: Some(matches!(text(&v["visibility"]), "private" | "confidential")),
        color: Some(v["colorId"].as_str().and_then(|n| n.parse::<usize>().ok()).and_then(|n| colors::GOOGLE.get(n.checked_sub(1)?).map(|c| c.1))),
        end_zone: Some(if v["start"]["date"].is_string() { String::new() } else { other(text(&v["start"]["timeZone"]), text(&v["end"]["timeZone"])) }),
    }
}
/// An event as Microsoft writes it, which says only what it was asked for.
pub fn microsoft(v: &Value) -> Facts {
    Facts {
        private: v["sensitivity"].as_str().map(|s| matches!(s, "private" | "confidential" | "personal")),
        color: Some(None),
        end_zone: v["originalEndTimeZone"].as_str().map(|z| if v["isAllDay"] == true { String::new() } else { other(text(&v["originalStartTimeZone"]), z) }),
    }
}
fn facts(d: &EventDraft) -> Facts { Facts { private: Some(d.private), color: Some(d.color), end_zone: Some(d.end_zone.clone()) } }

/// The event itself, and its single times where they are in the same file.
fn read(origin: Origin, uid: &str, raw: &str) -> Option<(Facts, BTreeMap<i64, Facts>)> {
    if !raw.trim_start().starts_with('{') {
        let f = ics::read(raw, "UTC").ok()?.events.into_iter().find(|e| e.uid == uid)?;
        return Some((facts(&f.entry.draft), f.times.iter().map(|m| (m.original_start, facts(&m.entry.draft))).collect()))
    }
    let v: Value = serde_json::from_str(raw).ok()?;
    match origin {
        Origin::Google => Some((google(&v), BTreeMap::new())),
        Origin::Microsoft => Some((microsoft(&v), v["exceptionOccurrences"].as_array().into_iter().flatten().filter_map(|x| Some((zones::rfc3339(x["originalStart"].as_str()?)?, microsoft(x)))).collect())),
        _ => None,
    }
}
/// `json` as it is stored, which may be from a version that knew less.
fn fill(json: &str, facts: &Facts, sure: bool) -> Option<Entry> {
    let had: Value = serde_json::from_str(json).ok()?;
    let mut e: Entry = serde_json::from_value(had.clone()).ok()?;
    let d = &mut e.draft;
    for f in LATER {
        let name = match f { Private => "private", Color => "color", _ => "end_zone" };
        if had["draft"].get(name).is_some() { continue }
        let said = match f {
            Private => facts.private.map(|p| d.private = p),
            Color => facts.color.map(|c| d.color = c),
            _ => facts.end_zone.as_ref().map(|z| d.end_zone.clone_from(z)),
        };
        if said.is_none() || !sure { e.unknown.push(f) }
    }
    if d.all_day || d.end_zone == d.zone { d.end_zone.clear() }
    Some(e)
}

/// Once, when a database of 0.1.6 is opened, and before anything can go up: what the services had said all along about the fields that it
/// did not read. Changes that still wait are among them. Where nothing was kept the field is unknown, and comes with the next look.
pub(crate) fn heal(c: &Connection) -> Result<()> {
    type Old = (Origin, String, String, Option<String>, bool);
    let ids: Vec<i64> = c.prepare("SELECT e.id FROM events e JOIN calendars k ON k.id = e.calendar_id WHERE k.origin != 'system' AND (e.raw IS NOT NULL OR e.remote_id IS NOT NULL)")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    for id in ids {
        let (origin, uid, json, raw, far): Old = c.prepare_cached("SELECT k.origin, e.uid, e.json, e.raw, e.remote_id IS NOT NULL FROM events e JOIN calendars k ON k.id = e.calendar_id WHERE e.id = ?")?.query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        let there = raw.as_deref().and_then(|r| read(origin, &uid, r));
        // Only here, with a file that says nothing.
        if there.is_none() && !far { continue }
        let (main, times) = there.unwrap_or_default();
        let Some(e) = fill(&json, &main, true) else { continue };
        c.prepare_cached("UPDATE events SET json = ? WHERE id = ?")?.execute(params![serde_json::to_string(&e)?, id])?;
        let own: Vec<(i64, String)> = c.prepare_cached("SELECT original_start, json FROM event_times WHERE event_id = ?")?.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        for (at, json) in own {
            // Google has single times apart, and what it said about them was not kept. They are most likely as the others.
            let Some(e) = fill(&json, times.get(&at).unwrap_or(&main), origin != Origin::Google) else { continue };
            c.prepare_cached("UPDATE event_times SET json = ? WHERE event_id = ? AND original_start = ?")?.execute(params![serde_json::to_string(&e)?, id, at])?;
        }
    }
    // These are asked for all of it once more.
    c.execute(&format!("UPDATE calendars SET sync = '' WHERE id IN (SELECT calendar_id FROM events WHERE {DOUBT} OR id IN (SELECT event_id FROM event_times WHERE {DOUBT}))"), [])?;
    Ok(())
}
/// Something of it is unknown. Within a text the quotes would be written otherwise.
pub(super) const DOUBT: &str = r#"instr(json, '"unknown":[') > 0"#;
/// Whether what a service sends is news although its version is the one that is here.
pub(super) fn doubted(r: &Row) -> bool { !r.entry.unknown.is_empty() || r.times.iter().any(|t| !t.moved.entry.unknown.is_empty()) }
