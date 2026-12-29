//! Trips in the database. The events of a trip are usual events; what belongs together is kept beside them, and here the rest follows
//! when one of them is moved, copied into another calendar or deleted.

use super::{live::{Busy, Live, Seen, Status}, mail::{self, Hint, Said}, plan::{self, plan, Choices, Connection, Luggage, Plan, STAY}, Flight, Logo, Sketch};
use crate::{calendar::{changes::Change, flights::airports::shown, store::{added, changed, entries, guest_mail, load, removed}, usual, GuestMail, EventDraft, EventUndo, Scope}, format::hour, now_ms, Error, Event, Result, Store};
use rusqlite::{params, Connection as Db, OptionalExtension};
use serde::{Deserialize, Serialize};

const MIN: i64 = 60_000;
pub(super) const DAY: i64 = 86_400_000;
const USUAL: &str = "flight_choices";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part { /// The way to the airport.
    Go, /// Being there.
    Be, Fly, /// From landing until one is outside.
    Out }
/// What Ugot wrote into an event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Written { title: String, place: String, notes: String, start: i64, end: i64 }
#[derive(Debug, Clone, PartialEq, Eq)]
struct Piece { part: Part, event_id: i64, written: Written }
/// A trip as it is stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Saved {
    #[serde(skip)] id: i64,
    flight: Flight, choices: Choices,
    #[serde(default)] live: Option<Live>, #[serde(default)] busy: Option<Busy>,
    /// Times of the data service that the user took into the calendar.
    #[serde(default)] taken: Option<(i64, i64)>,
    /// When the newest mail about it was sent, and by whom.
    #[serde(default)] mail: Option<(i64, String)>,
    #[serde(skip)] pieces: Vec<Piece>,
}

/// A flight in the calendar, with everything for its card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trip {
    pub id: i64, pub calendar_id: i64, pub flight: Flight, pub choices: Choices,
    /// Worked out anew with what is known now. It can recommend something else than is in the calendar: [`Trip::there`].
    pub plan: Plan,
    /// The events there are, the one of the flight always among them.
    pub events: Vec<(Part, i64)>,
    /// When the calendar has the user at the airport.
    pub there: Option<i64>,
    /// Departure and arrival as in the calendar.
    pub times: (i64, i64),
    pub live: Option<Live>, pub busy: Option<Busy>,
    /// What the data service says that the calendar does not have, in sentences. [`Store::take_news`] brings it in.
    pub news: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfferState {
    /// Not in the calendar. Where something is [`Sketch::missing`], the user has to fill it in and it is added with [`Store::add_flight`].
    New,
    Known,
    /// In the calendar with other times, airports or another number.
    Changed,
    /// It is called off, and in the calendar.
    Cancelled,
    /// Called off, and not in the calendar.
    Gone,
    /// The calendar has it from a newer mail.
    Old,
}
/// A flight that a mail names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub message_id: i64,
    /// Which one of this mail.
    pub n: usize,
    pub state: OfferState, pub flight: Sketch,
    /// The one in the calendar.
    pub trip: Option<i64>,
    pub from: String,
    /// It would change a flight that came from another sender. Worth a word to the user.
    pub other_sender: bool,
    /// What the mail says about luggage. Offer it with its line; never set it by itself.
    pub luggage: Option<Hint>,
}

impl EventUndo {
    /// One way back for several changes. How a thing was at first counts.
    pub fn join(&mut self, o: EventUndo) {
        for r in o.before { if !self.made.contains(&r.id) && !self.before.iter().any(|b| b.id == r.id) { self.before.push(r) } }
        for t in o.trips { if !self.trips.iter().any(|x| x.0 == t.0) { self.trips.push(t) } }
        self.made.extend(o.made);
        self.answers.extend(o.answers);
        self.told |= o.told;
    }
}

// ----------------------------------------------------------------- rows

pub(super) fn trip(c: &Db, id: i64) -> Result<Option<Saved>> {
    let Some(mut s) = c.prepare_cached("SELECT json FROM trips WHERE id = ?")?.query_row([id], |r| crate::store::json::<Saved>(r, "json")).optional()? else { return Ok(None) };
    s.id = id;
    s.pieces = c.prepare_cached("SELECT part, event_id, json FROM trip_events WHERE trip_id = ?")?.query_map([id], |r| {
        let part: String = r.get(0)?;
        Ok(Piece { part: match part.as_str() { "go" => Part::Go, "be" => Part::Be, "out" => Part::Out, _ => Part::Fly }, event_id: r.get(1)?, written: crate::store::json(r, "json")? })
    })?.collect::<rusqlite::Result<_>>()?;
    Ok(Some(s))
}
fn save(c: &Db, s: &mut Saved) -> Result<()> {
    s.id = c.prepare_cached("INSERT INTO trips (id, departs, json) VALUES (NULLIF(?1, 0), ?2, ?3) ON CONFLICT(id) DO UPDATE SET departs = ?2, json = ?3 RETURNING id")?.query_row(params![s.id, s.flight.departs, serde_json::to_string(s)?], |r| r.get(0))?;
    c.prepare_cached("DELETE FROM trip_events WHERE trip_id = ?")?.execute([s.id])?;
    for p in &s.pieces { c.prepare_cached("INSERT OR REPLACE INTO trip_events (event_id, trip_id, part, json) VALUES (?, ?, ?, ?)")?.execute(params![p.event_id, s.id, match p.part { Part::Go => "go", Part::Be => "be", Part::Fly => "fly", Part::Out => "out" }, serde_json::to_string(&p.written)?])?; }
    Ok(())
}
fn of_event(c: &Db, event: i64) -> Result<Option<i64>> { Ok(c.prepare_cached("SELECT trip_id FROM trip_events WHERE event_id = ?")?.query_row([event], |r| r.get(0)).optional()?) }
/// Those that are in the calendar.
fn between(c: &Db, from: i64, to: i64) -> Result<Vec<Saved>> {
    let ids: Vec<i64> = c.prepare_cached("SELECT t.id FROM trips t JOIN trip_events x ON x.trip_id = t.id AND x.part = 'fly' JOIN events e ON e.id = x.event_id AND e.gone = 0 WHERE t.departs >= ? AND t.departs < ? ORDER BY t.departs, t.id LIMIT 2000")?.query_map([from, to], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    ids.into_iter().filter_map(|id| trip(c, id).transpose()).collect()
}
impl Saved {
    pub(super) fn sketch(&self) -> Sketch { self.flight.sketch() }
    fn new(flight: Flight, choices: Choices) -> Self { Self { id: 0, flight, choices, live: None, busy: None, taken: None, mail: None, pieces: vec![] } }
    fn piece(&self, p: Part) -> Option<&Piece> { self.pieces.iter().find(|x| x.part == p) }
    fn times(&self) -> (i64, i64) { self.taken.unwrap_or((self.flight.departs, self.flight.arrives)) }
    /// What goes into the calendar: only what the user has seen and taken.
    fn plan(&self) -> Plan { plan(&Flight { arrives: self.times().1, ..self.flight.clone() }, &self.choices, None, None) }
    /// The clocks of the start and the end. The second is empty where it is the same.
    fn clocks(&self, part: Part) -> (String, String) {
        let of = |s: &super::Stop| s.airport().map(|a| a.zone.to_string()).unwrap_or_default();
        let (a, b) = (of(&self.flight.from), of(&self.flight.to));
        match part { Part::Out => (b, String::new()), Part::Fly if a != b => (a, b), _ => (a, String::new()) }
    }
    /// How the event of a part should be.
    fn want(&self, part: Part, p: &Plan) -> Option<Written> {
        let (f, c, (departs, arrives)) = (&self.flight, &self.choices, self.times());
        let at = |ms, s| hour(plan::clock(ms, s));
        let called = |s: &super::Stop| s.airport().map_or(s.code.clone(), |a| format!("{} ({})", a.called(), a.code));
        let list = |r: &[plan::Reason]| r.iter().map(|r| t!("{} min: {}||minutes, why", r.minutes, r.text)).collect::<Vec<_>>().join("\n");
        let w = |title: String, place: String, notes: String, start: i64, end: i64| Some(Written { title, place, notes, start, end: end.max(start + 5 * MIN) });
        match part {
            Part::Go => { let leave = p.leave.filter(|_| c.go)?; w(t!("Leave for the airport: {}", f.from.city()), String::new(), String::new(), leave, p.there) }
            Part::Be => {
                if !c.be { return None }
                let first = if c.there.is_some() { t!("You chose this time. Recommended was {}.", at(p.recommended, &f.from)) } else { t!("Recommended, not a promise. What it is made of:").into() };
                let last = match p.closes { Some((t, true)) => t!("Check-in and luggage close at {}, as you entered it.", at(t, &f.from)), Some((t, false)) => t!("Check-in and luggage usually close around {}. Your airline says when exactly.", at(t, &f.from)), None => String::new() };
                w(t!("At the airport: {}", f.from.city()), called(&f.from), format!("{first}\n{}\n{last}", list(&p.reasons)), p.there, departs)
            }
            Part::Fly => {
                let m = (arrives - departs) / MIN;
                let mut n = vec![t!("Leaves {} at {} and lands in {} at {}, by the clocks there.", f.from.city(), at(departs, &f.from), f.to.city(), at(arrives, &f.to)), t!("Flight time: {}", length(m as i32))];
                for s in [&f.from, &f.to] { if !s.terminal.is_empty() { n.push(t!("{}: terminal {}||airport", s.city(), s.terminal)) } }
                if !f.seat.is_empty() { n.push(t!("Seat {}", f.seat)) }
                w(f.title(), called(&f.from), n.join("\n"), departs, arrives)
            }
            Part::Out => { if !c.out { return None } w(if c.luggage == Luggage::HandOnly { t!("Way out: {}||of an airport", f.to.city()) } else { t!("Luggage and way out: {}", f.to.city()) }, called(&f.to), list(&p.after), arrives, p.outside) }
        }
    }
    fn news(&self) -> Vec<String> {
        let Some(l) = &self.live else { return vec![] };
        let (f, s, (departs, arrives)) = (&self.flight, &l.seen, self.times());
        match s.status { Status::Cancelled => return vec![t!("{} is cancelled, says {}.", shown(&f.number), l.source)], Status::Diverted => return vec![t!("{} goes to another airport, says {}.", shown(&f.number), l.source)], _ => {} }
        let (d, a) = (s.departs.unwrap_or(s.flight.departs), s.arrives.unwrap_or(s.flight.arrives));
        // Minutes come and go.
        let off = |x: i64, y: i64| (x - y).abs() >= 5 * MIN;
        let mut out = vec![];
        if off(d, departs) { out.push(t!("Leaves at {} instead of {}.", hour(plan::clock(d, &f.from)), hour(plan::clock(departs, &f.from)))) }
        if off(a, arrives) { out.push(t!("Lands at {} instead of {}.", hour(plan::clock(a, &f.to)), hour(plan::clock(arrives, &f.to)))) }
        out
    }
}
/// "11 h 45 min"
fn length(m: i32) -> String { match (m / 60, m % 60) { (0, m) => t!("{m} min"), (h, 0) => t!("{h} h"), (h, m) => t!("{h} h {m} min") } }

// ----------------------------------------------------------------- the events of a trip

/// How the trip was, for undo.
fn before(c: &Db, u: &mut EventUndo, id: i64) -> Result<()> { if !u.trips.iter().any(|t| t.0 == id) { u.trips.push((id, trip(c, id)?)) } Ok(()) }
/// Of an event that changed twice only the first state counts, and one that was made here has none.
fn tidy(u: &mut EventUndo) { let mut seen: Vec<i64> = u.made.clone(); u.before.retain(|r| !seen.contains(&r.id) && { seen.push(r.id); true }) }
/// With an undo of its own, because the first thing in it is what is being changed.
fn change(c: &Db, u: &mut EventUndo, id: i64, d: &EventDraft, start: i64) -> Result<i64> {
    let mut one = EventUndo::default();
    let tell = tells(c, u, id)?;
    changed(c, &mut one, id, start, Scope::All, d, tell, None)?;
    let new = one.made.first().copied().unwrap_or(id);
    (u.before.extend(one.before), u.made.extend(one.made));
    Ok(new)
}
/// Whether the user wants the service to tell the guests, and this event has any.
fn tells(c: &Db, u: &EventUndo, id: i64) -> Result<bool> { Ok(u.told && load(c, id)?.is_some_and(|r| entries(&r).any(|e| !e.draft.guests.is_empty()) && guest_mail(c, r.calendar_id, Some(&r)).is_ok_and(|m| m != GuestMail::Ugot))) }
fn delete(c: &Db, u: &mut EventUndo, id: i64, start: i64) -> Result<()> { let mut one = EventUndo::default(); let tell = tells(c, u, id)?; removed(c, &mut one, id, start, Scope::All, tell)?; u.before.extend(one.before); Ok(()) }
/// Makes the events as the trip wants them. `calendar`: where all of them go, if that is new. What the user wrote into them stays.
fn lay(c: &Db, u: &mut EventUndo, s: &mut Saved, calendar: Option<i64>) -> Result<()> {
    let p = s.plan();
    let home = match (calendar, s.piece(Part::Fly)) { (Some(k), _) => k, (None, Some(x)) => load(c, x.event_id)?.map_or(0, |r| r.calendar_id), _ => 0 };
    let leads = if s.want(Part::Go, &p).is_some() { Part::Go } else { Part::Be };
    for part in [Part::Go, Part::Be, Part::Fly, Part::Out] {
        let want = s.want(part, &p);
        let have = s.pieces.iter().position(|x| x.part == part);
        let row = match have { Some(i) => load(c, s.pieces[i].event_id)?.filter(|r| !r.gone), None => None };
        match (want, have, row) {
            (Some(w), Some(i), Some(r)) => {
                let (old, mut d) = (s.pieces[i].written.clone(), r.entry.draft.clone());
                let start = d.start;
                if (w.start, w.end) != (old.start, old.end) && !d.all_day && !r.repeats() { (d.start, d.end) = (w.start, w.end); (d.zone, d.end_zone) = s.clocks(part) }
                for (now, old, new) in [(&mut d.title, &old.title, &w.title), (&mut d.place, &old.place, &w.place), (&mut d.notes, &old.notes, &w.notes)] { if now.trim() == old.trim() { *now = new.clone() } }
                if let Some(k) = calendar { d.calendar_id = k }
                if d != r.entry.draft || d.calendar_id != r.calendar_id { if calendar.is_none() { d.calendar_id = r.calendar_id } s.pieces[i].event_id = change(c, u, r.id, &d, start)? }
                s.pieces[i].written = w;
            }
            (Some(w), have, _) => {
                let (zone, end_zone) = s.clocks(part);
                let alerts = if part == Part::Fly { usual_alerts(c, home)? } else if part != leads { vec![] } else if part == Part::Go { vec![15] } else { vec![60] };
                // It says as much about the user as the flight does.
                let private = match s.piece(Part::Fly) { Some(x) => load(c, x.event_id)?.is_some_and(|r| r.entry.maybe_private(r.raw.as_deref())), None => false };
                let id = added(c, &EventDraft { private, calendar_id: home, title: w.title.clone(), start: w.start, end: w.end, all_day: false, zone, place: w.place.clone(), notes: w.notes.clone(), repeats: String::new(), guests: vec![], alerts, end_zone, ..EventDraft::default() }, false, None)?;
                u.made.push(id);
                if let Some(i) = have { s.pieces.remove(i); }
                s.pieces.push(Piece { part, event_id: id, written: w });
            }
            (None, Some(i), row) => { if let Some(r) = row { delete(c, u, r.id, r.entry.draft.start)? } s.pieces.remove(i); }
            (None, None, _) => {}
        }
    }
    save(c, s)?;
    tidy(u);
    Ok(())
}
fn usual_alerts(c: &Db, calendar: i64) -> Result<Vec<i32>> { let s: Option<String> = c.query_row("SELECT value FROM settings WHERE key = ?", [usual::USUAL], |r| r.get(0)).optional()?; Ok(usual::of(s.as_deref(), calendar, false)) }
fn take_out(c: &Db, u: &mut EventUndo, s: &Saved) -> Result<()> {
    before(c, u, s.id)?;
    for p in &s.pieces { if let Some(r) = load(c, p.event_id)?.filter(|r| !r.gone) { delete(c, u, r.id, r.entry.draft.start)? } }
    c.execute("DELETE FROM trips WHERE id = ?", [s.id])?;
    tidy(u);
    Ok(())
}

/// What was deleted elsewhere, such as on a phone, is not wanted any more.
fn prune(c: &Db, s: &mut Saved) -> Result<()> {
    for i in (0..s.pieces.len()).rev() { if s.pieces[i].part != Part::Fly && load(c, s.pieces[i].event_id)?.is_none_or(|r| r.gone) { drop_part(s, i); } }
    Ok(())
}
/// Called after the user changed or deleted events, with what that did. The rest of a trip follows.
pub(crate) fn follow(c: &Db, u: &mut EventUndo) -> Result<()> {
    let ids: Vec<i64> = u.before.iter().map(|r| r.id).collect();
    let made = u.made.clone();
    for id in ids {
        let Some(t) = of_event(c, id)? else { continue };
        before(c, u, t)?;
        let Some(mut s) = trip(c, t)? else { continue };
        let Some(i) = s.pieces.iter().position(|p| p.event_id == id) else { continue };
        let part = s.pieces[i].part;
        let (was, mut now) = (load(c, id)?.filter(|r| !r.gone), None);
        // In another calendar it is a new event.
        let moved = was.is_none() && !made.is_empty();
        if moved { now = load(c, made[0])?; s.pieces[i].event_id = made[0] }
        match was.or(now) {
            None if part == Part::Fly => { take_out(c, u, &s)?; continue }
            None => { drop_part(&mut s, i); save(c, &mut s)? }
            Some(r) => { let calendar = (moved && part == Part::Fly).then_some(r.calendar_id); adopt(&mut s, part, &r.entry.draft, r.repeats()); prune(c, &mut s)?; lay(c, u, &mut s, calendar)? }
        }
    }
    Ok(())
}
/// Learns from where an event is now. True if that is news.
fn adopt(s: &mut Saved, part: Part, d: &EventDraft, repeats: bool) -> bool {
    let Some(i) = s.pieces.iter().position(|p| p.part == part) else { return false };
    let w = s.pieces[i].written.clone();
    if d.all_day || repeats || (d.start, d.end) == (w.start, w.end) { return false }
    let there = s.plan().there;
    let minutes = |a: i64, b: i64| i32::try_from((a - b).div_euclid(MIN)).ok().filter(|m| (0..=1440).contains(m));
    match part {
        Part::Fly => {
            let by = d.start - w.start;
            if d.end <= d.start { return false }
            if let Some(b) = &mut s.flight.boards { *b += by }
            (s.flight.departs, s.flight.arrives, s.taken, s.live, s.busy) = (d.start, d.end, None, None, None);
        }
        Part::Be if d.start != w.start => match minutes(s.flight.departs, d.start) { Some(m) => s.choices.there = Some(m), None => return drop_part(s, i) },
        Part::Go if d.start != w.start => match minutes(there, d.start).filter(|m| *m > 0) { Some(m) => s.choices.travel = Some(m), None => return drop_part(s, i) },
        Part::Out if d.end != w.end => match minutes(d.end, s.times().1) { Some(m) => s.choices.outside = Some(m), None => return drop_part(s, i) },
        _ => return false,
    }
    // So that it is laid anew, with everything that depends on it.
    (s.pieces[i].written.start, s.pieces[i].written.end) = (d.start, d.end);
    true
}
/// Moved so far away that it has nothing to do with the flight any more: a usual event from now on.
fn drop_part(s: &mut Saved, i: usize) -> bool { let p = s.pieces.remove(i); match p.part { Part::Go => s.choices.go = false, Part::Be => s.choices.be = false, _ => s.choices.out = false } true }

/// For undo. What the data service said since then is still true.
pub(crate) fn restore(c: &Db, trips: Vec<(i64, Option<Saved>)>) -> Result<()> {
    for (id, was) in trips {
        let live = trip(c, id)?.and_then(|t| t.live);
        c.execute("DELETE FROM trips WHERE id = ?", [id])?;
        if let Some(mut s) = was { s.live = live.filter(|l| l.seen.flight.number == s.flight.number).or(s.live); save(c, &mut s)? }
    }
    Ok(())
}

// ----------------------------------------------------------------- mail

fn last_day(all: &[Said]) -> i64 { all.iter().filter_map(|s| s.flight.lands_on.max(s.flight.day)).max().unwrap_or(0) * DAY }
/// Notes the flights of a mail that came in.
pub(crate) fn keep(c: &Db, message: i64, html: &str) -> Result<()> {
    if !mail::worth(html) { return Ok(()) }
    let all = mail::read(html);
    if !all.is_empty() { note(c, message, &all)? }
    Ok(())
}
pub(super) fn note(c: &Db, message: i64, all: &[Said]) -> Result<()> { c.execute("INSERT OR IGNORE INTO flight_mails (message_id, last, json) VALUES (?, ?, ?)", params![message, last_day(all), serde_json::to_string(all)?])?; Ok(()) }

/// Whose domain a mail address belongs to: "air.example" for "news@mail.air.example".
fn sender(mail: &str) -> String {
    let h: Vec<&str> = mail.rsplit('@').next().unwrap_or(mail).split('.').collect();
    let two = h.len() > 2 && h[h.len() - 1].len() == 2 && ["co", "com", "net", "org", "gov", "ac", "ne", "or"].contains(&h[h.len() - 2]);
    h[h.len().saturating_sub(if two { 3 } else { 2 })..].join(".")
}
/// Which trip a flight of a mail is about.
fn meant<'a>(all: &[Said], n: usize, trips: &'a [Saved]) -> Option<&'a Saved> {
    let exact = |s: &Sketch, t: &Saved| s.number == t.flight.number && s.from.code == t.flight.from.code && s.day == Some(t.flight.leaves_at().0) && (s.code.is_empty() || t.flight.code.is_empty() || s.code == t.flight.code);
    let f = &all[n].flight;
    if let Some(t) = trips.iter().find(|t| exact(f, t)) { return Some(t) }
    // Another flight of the same mail is that one already.
    let free = || trips.iter().filter(|t| !f.code.is_empty() && t.flight.code == f.code && !all.iter().any(|o| exact(&o.flight, t)));
    let away = |t: &&Saved| f.day.map_or(0, |d| (d - t.flight.leaves_at().0).abs());
    free().filter(|t| t.flight.number == f.number && t.flight.from.code == f.from.code).min_by_key(away).or_else(|| free().filter(|t| t.flight.from.code == f.from.code && t.flight.to.code == f.to.code).min_by_key(away))
}
pub(super) struct Letter { pub id: i64, pub date: i64, pub from: String, pub text: String, pub all: Vec<Said> }
pub(super) fn letter(c: &Db, id: i64) -> Result<Option<Letter>> {
    Ok(c.prepare_cached("SELECT f.json, m.date, m.from_email, substr(b.text, 1, 200000) FROM flight_mails f JOIN messages m ON m.id = f.message_id JOIN bodies b ON b.message_id = m.id WHERE f.message_id = ? AND m.role NOT IN ('gone', 'spam')")?
        .query_row([id], |r| Ok(Letter { id, all: crate::store::json(r, "json")?, date: r.get(1)?, from: r.get(2)?, text: r.get(3)? })).optional()?)
}
fn offers(l: &Letter, trips: &[Saved]) -> Vec<Offer> {
    let hint = mail::luggage(&l.text);
    l.all.iter().enumerate().map(|(n, s)| {
        let t = meant(&l.all, n, trips);
        let same = |t: &Saved| s.flight.flight().is_ok_and(|f| (&f.number, &f.from.code, &f.to.code, f.departs, f.arrives) == (&t.flight.number, &t.flight.from.code, &t.flight.to.code, t.flight.departs, t.flight.arrives));
        let old = |t: &Saved| t.mail.as_ref().is_some_and(|m| m.0 > l.date);
        use OfferState::*;
        let state = match t { None if s.cancelled => Gone, None => New, Some(t) if s.cancelled => if old(t) { Old } else { Cancelled }, Some(t) if same(t) => Known, Some(t) if old(t) || !s.flight.missing().is_empty() => Old, _ => Changed };
        Offer { message_id: l.id, n, state, flight: s.flight.clone(), trip: t.map(|t| t.id), from: l.from.clone(), other_sender: matches!(state, Changed | Cancelled) && t.and_then(|t| t.mail.as_ref()).is_some_and(|m| sender(&m.1) != sender(&l.from)), luggage: hint.clone().filter(|_| state == New) }
    }).collect()
}

/// What the user wants of a flight that is in the calendar.
#[derive(Debug, Clone, PartialEq)]
pub enum Wish { Change(Box<Flight>, Box<Choices>), /// The times that the data service gave.
    News, /// What this mail says about it.
    Mail(Box<Flight>, i64), /// With all that belongs to it.
    Remove }
fn grant(c: &Db, u: &mut EventUndo, id: i64, w: &Wish) -> Result<()> {
    before(c, u, id)?;
    let mut s = trip(c, id)?.ok_or_else(|| Error::Invalid(t!("That flight is gone").into()))?;
    if *w == Wish::Remove { return take_out(c, u, &s) }
    prune(c, &mut s)?;
    match w {
        Wish::Change(f, choices) => { renew(&mut s, f.checked()?); s.choices = choices.checked() }
        Wish::Mail(f, message) => {
            let mut new = Flight::clone(f);
            if new.travellers.is_empty() { new.travellers = s.flight.travellers.clone() }
            if new.seat.is_empty() && new.number == s.flight.number { new.seat = s.flight.seat.clone() }
            renew(&mut s, new);
            if let Some(l) = letter(c, *message)? { s.mail = Some((l.date, l.from)) }
        }
        _ => if let Some(l) = &s.live {
            if matches!(l.seen.status, Status::Cancelled | Status::Diverted) { return Err(Error::Invalid(t!("This flight does not go as planned. Ask the airline, and then change or delete it here.").into())) }
            let f = &l.seen.flight;
            if let Some(b) = &mut s.flight.boards { *b += f.departs - s.flight.departs }
            (s.flight.departs, s.flight.arrives) = (f.departs, f.arrives);
            let now = (l.seen.departs.unwrap_or(f.departs), l.seen.arrives.unwrap_or(f.arrives));
            s.taken = Some(now).filter(|t| *t != (f.departs, f.arrives) && t.1 > t.0);
        }
    }
    lay(c, u, &mut s, None)
}

impl Store {
    pub fn usual_choices(&self) -> Choices { self.setting::<Choices>(USUAL).ok().flatten().unwrap_or_default().usual() }
    pub fn set_usual_choices(&self, c: &Choices) -> Result<()> { self.set_setting(USUAL, &c.usual()) }
    /// `others`: more flights that are about to be added, such as the rest of the same mail.
    pub fn flight_choices(&self, f: &Flight, others: &[Flight]) -> Result<Choices> {
        let known = between(&self.read(), f.departs - 3 * DAY, f.arrives + 2 * DAY)?;
        let all: Vec<&Flight> = known.iter().map(|t| &t.flight).chain(others).filter(|o| (&o.number, o.departs) != (&f.number, f.departs)).collect();
        let c = self.usual_choices();
        let follows = |a: &Flight, b: &Flight| a.to.code == b.from.code && a.arrives <= b.departs && b.departs - a.arrives <= STAY;
        let (before, after) = (all.iter().any(|o| follows(o, f)), all.iter().any(|o| follows(f, o)));
        // One is at the airport already, and stays there.
        Ok(Choices { go: c.go && !before, be: c.be && !before, out: c.out && !after, ..c })
    }
    pub fn flight_plan(&self, f: &Flight, c: &Choices) -> Result<Plan> { Ok(plan(&f.checked()?, c, None, None)) }

    /// `mail`: the one it was found in. Gives the trip.
    pub fn add_flight(&self, calendar_id: i64, f: &Flight, choices: &Choices, mail: Option<i64>) -> Result<(i64, EventUndo)> {
        let mut s = Saved::new(f.checked()?, choices.checked());
        let mut id = 0;
        let u = self.changing(false, |c, u| {
            if let Some(l) = mail.map(|m| letter(c, m)).transpose()?.flatten() { s.mail = Some((l.date, l.from)) }
            save(c, &mut s)?;
            u.trips.push((s.id, None));
            id = s.id;
            lay(c, u, &mut s, Some(calendar_id))
        })?;
        Ok((id, u))
    }
    /// `tell`: the service mails the guests of the events, which the user has been asked about: see [`crate::calendar::changes::question`].
    pub(in crate::calendar) fn grant(&self, id: i64, w: &Wish, tell: bool) -> Result<EventUndo> { self.changing(tell, |c, u| grant(c, u, id, w)) }
    /// The other events that a change takes along: of a trip, its other parts, and of a flight, all that would be different. Tried out, and
    /// nothing of it is kept.
    pub(in crate::calendar) fn along(&self, ch: &Change) -> Result<Vec<i64>> {
        let main = match ch { Change::Add(_) => return Ok(vec![]), Change::Set(o, ..) | Change::Remove(o, _) => Some(o.event_id), Change::Flight(..) => None };
        if let Some(id) = main { if of_event(&self.read(), id)?.is_none() { return Ok(vec![]) } }
        let mut done = Ok(vec![]);
        let _ = self.transact(|c| {
            let mut u = EventUndo { told: true, ..Default::default() };
            let r = match ch {
                Change::Flight(id, w) => grant(c, &mut u, *id, w),
                Change::Set(o, scope, d) => tells(c, &u, o.event_id).and_then(|t| changed(c, &mut u, o.event_id, o.original_start, *scope, d, t, None)).and_then(|()| follow(c, &mut u)),
                Change::Remove(o, scope) => tells(c, &u, o.event_id).and_then(|t| removed(c, &mut u, o.event_id, o.original_start, *scope, t)).and_then(|()| follow(c, &mut u)),
                Change::Add(_) => Ok(()),
            };
            done = r.map(|()| u.before.iter().map(|r| r.id).filter(|id| Some(*id) != main).collect());
            Err::<(), _>(Error::Invalid(String::new()))
        });
        // What is wrong with a single event is said when it is changed.
        if main.is_some() { Ok(done.unwrap_or_default()) } else { done }
    }
    pub fn change_flight(&self, id: i64, f: &Flight, choices: &Choices) -> Result<EventUndo> { self.grant(id, &Wish::Change(Box::new(f.clone()), Box::new(choices.clone())), false) }
    pub fn remove_flight(&self, id: i64) -> Result<EventUndo> { self.grant(id, &Wish::Remove, false) }

    pub fn trip(&self, id: i64) -> Result<Option<Trip>> { let c = self.read(); trip(&c, id)?.map_or(Ok(None), |s| card(&c, s)) }
    pub fn trip_of(&self, event_id: i64) -> Result<Option<Trip>> { let id = of_event(&self.read(), event_id)?; id.map_or(Ok(None), |id| self.trip(id)) }
    /// By departure.
    pub fn trips(&self, from: i64, to: i64) -> Result<Vec<Trip>> { let c = self.read(); between(&c, from, to)?.into_iter().filter_map(|s| card(&c, s).transpose()).collect() }
    /// The events that are flights, with what their badge is made of: the number and the picture.
    pub fn flying(&self, from: i64, to: i64) -> Result<Vec<(i64, String, Logo)>> {
        let c = self.read();
        let all = c.prepare_cached("SELECT x.event_id, t.json FROM trips t JOIN trip_events x ON x.trip_id = t.id AND x.part = 'fly' WHERE t.departs >= ? AND t.departs < ?")?
            .query_map([from, to], |r| { let s: Saved = crate::store::json(r, "json")?; Ok((r.get(0)?, s.flight.number, s.flight.logo)) })?.collect::<rusqlite::Result<_>>()?;
        Ok(all)
    }
    /// Each with the one that comes next.
    pub fn connections(&self, from: i64, to: i64) -> Result<Vec<(i64, i64, Connection)>> {
        let all = between(&self.read(), from, to)?;
        Ok(all.windows(2).filter_map(|w| Some((w[0].id, w[1].id, plan::connection((&w[0].flight, &w[0].choices, w[0].live.as_ref()), (&w[1].flight, &w[1].choices, w[1].live.as_ref()))?))).collect())
    }

    pub fn flights_in(&self, message_id: i64) -> Result<Vec<Offer>> {
        let c = self.read();
        let Some(l) = letter(&c, message_id)? else { return Ok(vec![]) };
        Ok(offers(&l, &around(&c, &l.all)?))
    }
    /// From the newest mail about each, by day.
    pub fn flight_offers(&self, now: i64) -> Result<Vec<Offer>> {
        let c = self.read();
        let ids: Vec<i64> = c.prepare_cached("SELECT f.message_id FROM flight_mails f JOIN messages m ON m.id = f.message_id WHERE f.last >= ? AND NOT f.declined AND m.role NOT IN ('gone', 'spam', 'trash') ORDER BY m.date DESC, m.id DESC LIMIT 200")?.query_map([now - DAY], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        let (mut out, mut seen) = (Vec::<Offer>::new(), vec![]);
        for id in ids {
            let Some(l) = letter(&c, id)? else { continue };
            for o in offers(&l, &around(&c, &l.all)?) {
                let key = (o.flight.number.clone(), o.flight.from.code.clone(), o.flight.day);
                if seen.contains(&key) { continue }
                seen.push(key);
                if matches!(o.state, OfferState::New | OfferState::Changed | OfferState::Cancelled) && o.flight.day.is_none_or(|d| d * DAY >= now - DAY) { out.push(o) }
            }
        }
        out.sort_by_key(|o| (o.flight.day, o.flight.leaves));
        Ok(out)
    }
    /// Does what the user agreed to. `calendar_id` and `choices` are for a new one; one that is there keeps its own.
    pub fn take_flight(&self, message_id: i64, n: usize, calendar_id: i64, choices: &Choices) -> Result<EventUndo> {
        let nothing = || Error::Invalid(t!("This mail cannot change your calendar").into());
        let o = self.flights_in(message_id)?.into_iter().nth(n).ok_or_else(nothing)?;
        match (o.state, o.trip) {
            (OfferState::New, _) => self.add_flight(calendar_id, &o.flight.flight()?, choices, Some(message_id)).map(|r| r.1),
            (OfferState::Cancelled, Some(id)) => self.remove_flight(id),
            (OfferState::Changed, Some(id)) => {
                self.grant(id, &Wish::Mail(Box::new(o.flight.flight()?), message_id), false)
            }
            _ => Err(nothing()),
        }
    }
    pub fn decline_flights(&self, message_id: i64) -> Result<()> { self.write().execute("UPDATE flight_mails SET declined = 1 WHERE message_id = ?", [message_id])?; self.emit(Event::Changed); Ok(()) }
    /// Gives how many mails with flights were found.
    pub fn look_for_flights(&self, since: i64) -> Result<usize> {
        let (mut last, mut found) = (0, 0);
        loop {
            // A few at a time, so that nobody has to wait for the database.
            let ids: Vec<i64> = self.read().prepare_cached("SELECT id FROM messages WHERE id > ? AND date >= ? AND role NOT IN ('gone', 'spam') ORDER BY id LIMIT 200")?.query_map([last, since], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            let Some(l) = ids.last() else { break };
            last = *l;
            for id in ids {
                let html: Option<String> = self.read().prepare_cached("SELECT html FROM bodies WHERE message_id = ? AND instr(html, 'FlightReservation') AND NOT EXISTS (SELECT 1 FROM flight_mails f WHERE f.message_id = bodies.message_id)")?.query_row([id], |r| r.get(0)).optional()?;
                let all = html.map(|h| mail::read(&h)).unwrap_or_default();
                if !all.is_empty() { self.transact(|c| note(c, id, &all))?; found += 1 }
            }
        }
        if found > 0 { self.emit(Event::Changed) }
        Ok(found)
    }

    /// What a data service said about a trip. The calendar stays as it is; what is new and worth telling comes back as a text.
    pub fn seen_flight(&self, id: i64, source: &str, seen: &Seen, at: i64) -> Result<Option<String>> {
        let out = self.transact(|c| {
            let Some(mut s) = trip(c, id)? else { return Ok(None) };
            let (old, old_gate, old_belt) = (s.news(), s.flight.from.gate.clone(), s.flight.belt.clone());
            let f = &seen.flight;
            for (now, new) in [(&mut s.flight.from.terminal, &f.from.terminal), (&mut s.flight.from.gate, &f.from.gate), (&mut s.flight.to.terminal, &f.to.terminal), (&mut s.flight.to.gate, &f.to.gate), (&mut s.flight.desk, &f.desk), (&mut s.flight.belt, &f.belt)] { if !new.is_empty() { *now = super::line(new, 40) } }
            s.live = Some(Live { seen: seen.clone(), source: source.into(), at });
            let mut new = s.news();
            if new == old { new.clear() }
            let g = &s.flight;
            if g.from.gate != old_gate && !seen.status.over() { new.push(t!("Gate {}.", g.from.gate)) }
            if g.belt != old_belt { new.push(t!("Luggage at belt {}.", g.belt)) }
            save(c, &mut s)?;
            Ok(Some(new).filter(|n| !n.is_empty()).map(|n| n.join(" ")))
        })?;
        self.emit(Event::Changed);
        Ok(out)
    }
    /// How busy the airport is that a trip begins at.
    pub fn seen_airport(&self, b: &Busy) -> Result<()> {
        self.transact(|c| { for mut s in between(c, b.at - DAY, b.at + 2 * DAY)? { if s.flight.from.code == b.airport { s.busy = Some(b.clone()); save(c, &mut s)? } } Ok(()) })?;
        self.emit(Event::Changed);
        Ok(())
    }
    pub fn take_news(&self, id: i64) -> Result<EventUndo> { self.grant(id, &Wish::News, false) }
    /// Where the event of a flight was moved elsewhere, such as on a phone with the same calendar, the others follow. Gives how many.
    /// One that was deleted there is only not shown as a flight any more: a service may send it again.
    pub fn settle_trips(&self, now: i64) -> Result<usize> {
        let away = |c: &Db| -> Result<Vec<(Saved, EventDraft)>> {
            let mut out = vec![];
            for s in between(c, now - 2 * DAY, now + 400 * DAY)? {
                let Some(p) = s.piece(Part::Fly) else { continue };
                let Some(r) = load(c, p.event_id)? else { continue };
                if adopt(&mut s.clone(), Part::Fly, &r.entry.draft, r.repeats()) { out.push((s, r.entry.draft)) }
            }
            Ok(out)
        };
        if away(&self.read())?.is_empty() { return Ok(0) }
        let mut n = 0;
        self.changing(false, |c, u| { for (mut s, d) in away(c)? { before(c, u, s.id)?; adopt(&mut s, Part::Fly, &d, false); prune(c, &mut s)?; lay(c, u, &mut s, None)?; n += 1 } Ok(()) })?;
        Ok(n)
    }
}
/// Another time or number is news that no service has said anything about yet.
fn renew(s: &mut Saved, mut f: Flight) {
    if (&f.number, f.departs, f.arrives, &f.from.code, &f.to.code) != (&s.flight.number, s.flight.departs, s.flight.arrives, &s.flight.from.code, &s.flight.to.code) { (s.live, s.taken, s.busy) = (None, None, None) }
    else { if f.desk.is_empty() { f.desk = s.flight.desk.clone() } if f.belt.is_empty() { f.belt = s.flight.belt.clone() } }
    if f.logo.is_empty() && f.number.get(..2) == s.flight.number.get(..2) { f.logo = s.flight.logo.clone() }
    s.flight = f;
}
/// The trips that flights of a mail can be about.
fn around(c: &Db, all: &[Said]) -> Result<Vec<Saved>> { let days = || all.iter().filter_map(|s| s.flight.day); between(c, (days().min().unwrap_or(0) - 370) * DAY, (days().max().unwrap_or(0) + 370) * DAY) }
fn card(c: &Db, mut s: Saved) -> Result<Option<Trip>> {
    let Some(fly) = s.piece(Part::Fly).map(|p| load(c, p.event_id)).transpose()?.flatten().filter(|r| !r.gone) else { return Ok(None) };
    prune(c, &mut s)?;
    let (mut events, mut there) = (vec![], None);
    for p in &s.pieces { events.push((p.part, p.event_id)); if p.part == Part::Be { there = load(c, p.event_id)?.map(|r| r.entry.draft.start) } }
    events.sort_by_key(|e| e.0 as u8);
    let busy = s.busy.clone().filter(|b| plan::fresh(b, now_ms()));
    Ok(Some(Trip { id: s.id, calendar_id: fly.calendar_id, plan: plan(&s.flight, &s.choices, s.live.as_ref(), busy.as_ref()), events, there, times: s.times(), news: s.news(), live: s.live, busy, flight: s.flight, choices: s.choices }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::{flights::Stop, store::put};
    #[test]
    fn a_flight_moved_elsewhere_takes_the_rest_along() {
        let s = Store::open_in_memory().unwrap();
        let departs = now_ms() / DAY * DAY + 5 * DAY;
        let f = Flight { number: "LH100".into(), from: Stop::new("FRA"), to: Stop::new("BER"), departs, arrives: departs + 70 * MIN, boards: None, code: String::new(), travellers: vec![], seat: String::new(), desk: String::new(), belt: String::new(), logo: Default::default() };
        let (id, _) = s.add_flight(s.calendars().unwrap()[0].id, &f, &Choices::default(), None).unwrap();
        let old = s.trip(id).unwrap().unwrap();
        assert_eq!(s.settle_trips(now_ms()).unwrap(), 0);
        let event = |p| old.events.iter().find(|e| e.0 == p).unwrap().1;
        // As a service brings it, past everything that follows a change by the user.
        s.transact(|c| {
            let mut r = load(c, event(Part::Fly))?.unwrap();
            (r.entry.draft.start, r.entry.draft.end) = (departs + 60 * MIN, departs + 130 * MIN);
            put(c, &r)?;
            delete(c, &mut EventUndo::default(), event(Part::Out), departs + 70 * MIN)
        }).unwrap();
        assert_eq!(s.settle_trips(now_ms()).unwrap(), 1);
        let t = s.trip(id).unwrap().unwrap();
        assert_eq!((t.flight.departs - departs, t.there.unwrap() - old.there.unwrap(), t.events.len(), t.choices.out), (60 * MIN, 60 * MIN, 2, false));
        assert_eq!(s.settle_trips(now_ms()).unwrap(), 0);
    }
    #[test]
    fn senders() { assert!(sender("a@mail.air.example") == sender("b@air.example") && sender("a@news.air.co.uk") == "air.co.uk" && sender("x") == "x" && sender("a@evil.example") != sender("a@air.example")) }
}
