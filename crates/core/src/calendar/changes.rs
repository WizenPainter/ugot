//! Changes of events, and their guests: nobody hears about one unless the user pressed the button that says so. Every way of adding,
//! changing, deleting and undoing goes through here, on every device: [`question`], then [`keep`] with the answer, and [`undo`].

use super::{flights::{airports::shown, Part, Trip, Wish}, words::{guest_name, listed, named, span, span_of_days, time_of}, EventDraft, EventUndo, Guest, GuestMail, Occurrence, Origin, Scope, store::Leaves};
use crate::{who, zones::{self, Zone}, Draft, Error, Result, Store};
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub enum Change { Add(EventDraft), Set(Box<Occurrence>, Scope, EventDraft), Remove(Box<Occurrence>, Scope), /// Of a trip, with all events that belong to it.
    Flight(i64, Wish) }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Told { Nobody, /// The service of the calendar mails them.
    Service, /// The user gets a mail to send.
    Letter }
/// What undo has to know about a change: whose event it was, and whether its guests heard.
#[derive(Clone, Debug, Default)]
pub struct Heard { id: i64, calendar: i64, told: bool, /// The guests are one, the host of the event, whose guest the user is.
    host: bool, who: Vec<String>, /// What undo says when an event got its old time again. The words for the change would name the time that is gone.
    back: String }
/// The way back from a change. Without `undo` the event was new.
#[derive(Clone, Debug)]
pub struct Back { undo: Option<EventUndo>, heard: Heard }
impl From<EventUndo> for Back { fn from(u: EventUndo) -> Self { Self { undo: Some(u), heard: Heard::default() } } }

#[derive(Clone, Debug)]
pub struct Question { pub title: String, pub text: String, /// Its words, and what it means. The first is the one that writes to somebody.
    pub ways: Vec<(&'static str, Told)> }

/// What guests see of an event.
fn matters(a: &EventDraft, b: &EventDraft) -> bool {
    let who = |d: &EventDraft| d.guests.iter().map(|g| g.email.to_lowercase()).collect::<HashSet<_>>();
    (&a.title, a.start, a.end, a.all_day, (&a.zone, &a.end_zone), &a.place, &a.notes, &a.repeats, a.calendar_id) != (&b.title, b.start, b.end, b.all_day, (&b.zone, &b.end_zone), &b.place, &b.notes, &b.repeats, b.calendar_id) || who(a) != who(b)
}
fn trip(s: &Store, id: i64) -> Result<Trip> { s.trip(id)?.ok_or_else(|| Error::Invalid(t!("That flight is gone").into())) }
fn event_of(t: &Trip) -> i64 { t.events.iter().find(|e| e.0 == Part::Fly).map_or(0, |e| e.1) }
/// Whose event it is that a question is about.
fn name(s: &Store, c: &Change) -> Result<String> {
    Ok(match c { Change::Add(d) => named(&d.title).to_string(), Change::Set(o, ..) | Change::Remove(o, _) => named(&o.event.title).to_string(), Change::Flight(id, _) => shown(&trip(s, *id)?.flight.number) })
}
/// Who can mail them, the calendar whose service that is, and whom, if anybody would want to know. Of a trip, all that would change is meant.
fn hearing(store: &Store, c: &Change, online: Option<bool>, along: &[i64]) -> Result<(GuestMail, i64, Vec<Guest>)> {
    let (mut mode, calendar, mut all) = hearing_one(store, c, online)?;
    for id in along {
        let guests = store.guests_ready(*id)?;
        if guests.is_empty() { continue }
        match (mode, store.guest_mail(calendar, Some(*id))?) { (_, GuestMail::Always) => mode = GuestMail::Always, (GuestMail::Ugot, m) => mode = m, _ => {} }
        for g in guests { if !all.iter().any(|x| x.email.eq_ignore_ascii_case(&g.email)) { all.push(g) } }
    }
    Ok((mode, calendar, all))
}
fn hearing_one(store: &Store, c: &Change, online: Option<bool>) -> Result<(GuestMail, i64, Vec<Guest>)> {
    let accounts = store.accounts()?;
    let new = |d: &EventDraft| d.guests.iter().filter(|g| !g.organizer && !who::is_me(&g.email, &accounts)).cloned().collect::<Vec<_>>();
    Ok(match c {
        Change::Add(d) => (store.guest_mail(d.calendar_id, None)?, d.calendar_id, new(d)),
        Change::Flight(id, _) => (GuestMail::Ugot, trip(store, *id)?.calendar_id, vec![]),
        Change::Remove(o, _) => (store.guest_mail(o.event.calendar_id, Some(o.event_id))?, o.event.calendar_id, store.guests_ready(o.event_id)?),
        Change::Set(o, _, d) => {
            let mut from = o.event.calendar_id;
            let mut mode = store.guest_mail(o.event.calendar_id, Some(o.event_id))?;
            if mode != GuestMail::Always && d.calendar_id != o.event.calendar_id { (mode, from) = (store.guest_mail(d.calendar_id, None)?, d.calendar_id) }
            let mut all = store.guests_ready(o.event_id)?;
            // Of somebody else's event the user is a guest, who writes to nobody.
            if !all.is_empty() || new(&o.event).is_empty() { for g in new(d) { if !all.iter().any(|x| x.email.eq_ignore_ascii_case(&g.email)) { all.push(g) } } }
            if online.is_none() && !matters(&o.event, d) { all.clear() }
            (mode, from, all)
        }
    })
}
/// The user goes out of somebody else's series, for one time or for all that follow.
fn leaves(s: &Store, c: &Change) -> Result<Option<Leaves>> {
    match c { Change::Remove(o, scope) => s.leaves(o.event_id, o.original_start, *scope, None), Change::Set(o, scope, d) => s.leaves(o.event_id, o.original_start, *scope, Some(&d.repeats)), Change::Add(_) | Change::Flight(..) => Ok(None) }
}
/// macOS lets no app invite anybody, so a meeting that is made anew would be without its guests.
fn no_way_back() -> &'static str { t!("Undo cannot bring it back, because macOS lets no app invite its guests again.") }
fn more_mails() -> &'static str { t!("Some times of this series were moved or deleted, so they may get more than one mail.") }
fn gone_for_good(s: &Store, c: &Change, along: &[i64]) -> bool {
    let gone = |id, t, scope| s.gone_for_good(id, t, scope).unwrap_or(false);
    let rest = || along.iter().any(|id| gone(*id, 0, Scope::All));
    match c { Change::Remove(o, scope) => gone(o.event_id, o.original_start, *scope) || of_flight(s, c).is_some() && rest(), Change::Flight(_, Wish::Remove) => rest(), _ => false }
}
/// How many events go with a flight that is deleted.
fn of_flight(s: &Store, c: &Change) -> Option<usize> {
    let t = match c { Change::Flight(id, Wish::Remove) => s.trip(*id), Change::Remove(o, scope) if o.event.repeats.is_empty() || *scope == Scope::All => s.trip_of(o.event_id).map(|t| t.filter(|t| event_of(t) == o.event_id)), _ => return None }.ok().flatten()?;
    Some(t.events.len() - 1)
}

/// The guests that a change is about, and what to ask before it is kept. Without a question nobody would hear of it: keep it with [`Told::Nobody`].
pub fn question(store: &Store, c: &Change) -> Result<(Vec<Guest>, Option<Question>)> { question_online(store, c, None) }
/// The same where the calendar's service has to make an online meeting, or take it off.
pub fn question_online(store: &Store, c: &Change, online: Option<bool>) -> Result<(Vec<Guest>, Option<Question>)> {
    let along = store.along(c)?;
    let (guests, q) = about_guests(store, c, online, &along)?;
    let Some(open) = opens(store, c, &along)? else { return Ok((guests, q)) };
    let q = match (q, c) {
        (Some(q), _) => Question { text: format!("{open} {}", q.text), ..q },
        (None, Change::Set(o, ..)) => Question { title: t!("Change {}?", named(&o.event.title)), text: open, ways: vec![(t!("Move"), Told::Nobody)] },
        (None, Change::Add(d)) => Question { title: named(&d.title).to_string(), text: open, ways: vec![(t!("Add"), Told::Nobody)] },
        (None, Change::Remove(..) | Change::Flight(..)) => return Ok((guests, None)),
    };
    Ok((guests, Some(q)))
}
/// What to say before a private event goes into a calendar that cannot keep it private.
fn opens(store: &Store, c: &Change, along: &[i64]) -> Result<Option<String>> {
    let to = match c { Change::Add(d) | Change::Set(_, _, d) => d, Change::Remove(..) | Change::Flight(..) => return Ok(None) };
    let Some(k) = store.calendars()?.into_iter().find(|k| k.id == to.calendar_id).filter(|k| !super::edit::keeps(k.origin).private) else { return Ok(None) };
    // Whoever made it public in the same breath knows.
    let private = to.private || match c { Change::Set(o, scope, d) => d.calendar_id != o.event.calendar_id && d.private == o.event.private && store.hides(o, *scope)?, _ => false }
        // The rest of a trip goes along.
        || matches!(c, Change::Set(o, _, d) if d.calendar_id != o.event.calendar_id) && along.iter().any(|id| store.is_hidden(*id).unwrap_or(true));
    Ok(private.then(|| t!("The calendar {} cannot keep an event private, so whoever can see that calendar can read this one.", k.name)))
}
fn about_guests(store: &Store, c: &Change, online: Option<bool>, along: &[i64]) -> Result<(Vec<Guest>, Option<Question>)> {
    let (mode, calendar, guests) = hearing(store, c, online, along)?;
    let last = gone_for_good(store, c, along);
    let name = name(store, c)?;
    let more = of_flight(store, c).filter(|n| *n > 0).map(|n| n!(n, "The {n} event that belongs to it goes too.", "The {n} events that belong to it go too."));
    if let (true, Some(l)) = (guests.is_empty(), leaves(store, c)?) {
        let who = l.host.as_ref().map_or(t!("the host").into(), guest_name);
        let quiet = if matches!(c, Change::Remove(..)) { t!("Delete without telling them") } else { t!("Save without telling them") };
        let title = match c { _ if l.tell => t!("Tell {} that you are not coming?", who), Change::Remove(o, _) => t!("Delete {}?", named(&o.event.title)), Change::Set(o, ..) => t!("Change {}?", named(&o.event.title)), Change::Add(_) | Change::Flight(..) => String::new() };
        let text = match (l.tell, l.quiet) {
            (true, true) => t!("The calendar's server tells {who} if you want that. Otherwise, changes that {who} makes later may no longer arrive here."),
            (true, false) => t!("The calendar's server tells {who}."),
            _ => t!("Neither Ugot nor the calendar's server tells {who} about this. Write to them if they should know. Changes that {who} makes later may no longer arrive here."),
        };
        let ways = [(l.tell, (t!("Delete and tell them"), Told::Service)), (l.quiet, (quiet, Told::Nobody))].into_iter().filter(|w| w.0).map(|w| w.1).collect();
        return Ok((l.host.into_iter().collect(), Some(Question { title, text, ways })))
    }
    if guests.is_empty() && mode != GuestMail::Always {
        let title = match c { Change::Remove(..) => t!("Delete {}?", name), Change::Flight(_, Wish::Remove) => { let title = &name; t!("Delete the flight {title}?") }, _ => return Ok((vec![], None)) };
        // A flight always asks.
        let asks = last || matches!(c, Change::Flight(..)) || more.is_some();
        let text = [more, Some(if last { no_way_back() } else { t!("You can undo this.") }.to_string())].into_iter().flatten().collect::<Vec<_>>().join(" ");
        return Ok((vec![], asks.then(|| Question { title, text, ways: vec![(t!("Delete"), Told::Nobody)] })))
    }
    let who = listed(&guests.iter().map(guest_name).collect::<Vec<_>>());
    let service = match store.calendars()?.iter().find(|k| k.id == calendar).map(|k| k.origin) { Some(Origin::Google) => "Google", Some(Origin::Microsoft) => "Microsoft", Some(Origin::System) => if cfg!(target_os = "ios") { "iOS" } else { "macOS" }, _ => t!("The calendar's server") };
    let text = match mode {
        GuestMail::Always => t!("{service} mails {who} with every change of this event. It cannot be changed without that."),
        GuestMail::Service => t!("{service} can mail {who} about it."),
        GuestMail::Ugot => t!("Ugot can write a message to {who} for you. It leaves only when you send it."),
    };
    let often = match c { Change::Set(o, s, _) | Change::Remove(o, s) => (*s == Scope::Following || *s == Scope::All && matches!(c, Change::Set(..))) && store.mails_often(o.event_id)?, Change::Add(_) | Change::Flight(..) => false };
    let text = if often && mode != GuestMail::Ugot { format!("{text} {}", more_mails()) } else { text };
    let text = if last { format!("{text} {}", no_way_back()) } else { text };
    let text = more.into_iter().chain([text]).collect::<Vec<_>>().join(" ");
    let ours = mode == GuestMail::Ugot;
    let (tell, quiet, title) = match c {
        Change::Add(d) => (if ours { t!("Save and write to them") } else { t!("Save and invite them") }, t!("Save without telling them"), t!("Invite the guests to {}?", named(&d.title))),
        Change::Remove(..) | Change::Flight(_, Wish::Remove) => (if ours { t!("Delete and write to them") } else { t!("Delete and tell the guests") }, t!("Delete without telling them"), t!("Tell the guests that {} is cancelled?", name)),
        Change::Set(..) | Change::Flight(..) => (if ours { t!("Save and write to them") } else { t!("Save and tell the guests") }, t!("Save without telling them"), t!("Tell the guests that {} has changed?", name)),
    };
    let mut ways = vec![(tell, if ours { Told::Letter } else { Told::Service })];
    if mode != GuestMail::Always { ways.push((quiet, Told::Nobody)) }
    Ok((guests, Some(Question { title, text, ways })))
}

/// A change that was kept: what to say, the way back, and the mail to its guests, each for the user to send.
pub struct Kept { pub text: String, pub back: Back, /// The way back leads to the same event. Otherwise do not offer it.
    pub undo: bool, pub letters: Vec<Draft>, /// The event, and when it starts now. Another number is possible.
    pub event: Option<(i64, i64)>, /// The change is kept, but there is no message for the guests.
    pub trouble: Option<String> }
/// Does it. `z` is the clock that times are said by.
pub fn keep(s: &Store, c: &Change, told: Told, guests: &[Guest], z: &Zone) -> Result<Kept> { keep_online(s, c, told, guests, z, None) }
pub fn keep_online(s: &Store, c: &Change, told: Told, guests: &[Guest], z: &Zone, online: Option<bool>) -> Result<Kept> {
    let (service, last) = (told == Told::Service, matches!(c, Change::Remove(..) | Change::Flight(_, Wish::Remove)) && gone_for_good(s, c, &s.along(c)?));
    let host = guests.iter().all(|g| g.organizer) && leaves(s, c)?.is_some();
    let mut heard = Heard { told: service, host, who: guests.iter().map(guest_name).collect(), ..Default::default() };
    let (text, undo, event) = match c {
        Change::Add(d) => {
            let id = s.add_event_online(d, service, online)?;
            (heard.id, heard.calendar) = (id, d.calendar_id);
            (format!("{} · {}", named(&d.title), time_of(z, d)), None, Some((id, d.start)))
        }
        Change::Set(o, scope, d) => {
            let u = s.change_event_online(o.event_id, o.original_start, *scope, d, service, online)?;
            (heard.id, heard.calendar) = (o.event_id, o.event.calendar_id);
            let same = (o.event.start, o.event.end, o.event.all_day) == (d.start, d.end, d.all_day);
            if !same { heard.back = t!("Undone: {} is {} again||an event, its time", named(&o.event.title), time_of(z, &o.event)) }
            (if same { t!("Event changed").to_string() } else { t!("{} is now {}||an event, its time", named(&d.title), time_of(z, d)) }, Some(u), Some((o.event_id, d.start)))
        }
        Change::Remove(o, scope) => {
            let u = if service { s.remove_event_and_tell(o.event_id, o.original_start, *scope) } else { s.remove_event(o.event_id, o.original_start, *scope) }?;
            (heard.id, heard.calendar) = (o.event_id, o.event.calendar_id);
            (t!("{} deleted||an event", named(&o.event.title)), Some(u), None)
        }
        Change::Flight(id, w) => {
            let t = trip(s, *id)?;
            let number = shown(&t.flight.number);
            let u = s.grant(*id, w, service)?;
            (heard.id, heard.calendar) = (event_of(&t), t.calendar_id);
            let text = match w { Wish::Remove => t!("Flight {} deleted", number), Wish::News => t!("The calendar has the new times").into(), _ => t!("Flight {} changed", number) };
            (text, Some(u), s.trip(*id)?.map(|t| (event_of(&t), t.times.0)))
        }
    };
    // It is kept already: a letter that cannot be written is no reason to say that nothing happened.
    let mut trouble = None;
    let letters = if told != Told::Letter { vec![] } else { match &undo { Some(u) => s.news_by_event(u), None => s.invite_guests(heard.id).map(|d| d.map(|d| (heard.id, d)).into_iter().collect()) }.unwrap_or_else(|e| { trouble = Some(e.to_string()); vec![] }) };
    let letters = letters.into_iter().map(|(id, l)| {
        let (was, now) = match c {
            Change::Add(d) => (None, Some(d.clone())),
            Change::Set(o, _, d) if id == o.event_id || undo.as_ref().is_some_and(|u| u.made.first() == Some(&id)) => (Some(o.event.clone()), Some(d.clone())),
            Change::Remove(o, _) if id == o.event_id => (Some(o.event.clone()), None),
            _ => (undo.as_ref().and_then(|u| u.before.iter().find(|r| r.id == id)).map(|r| r.entry.draft.clone()), s.draft_of(id).unwrap_or_default()),
        };
        letter(s, was.as_ref(), now.as_ref(), l)
    }).collect();
    let hears = if guests.is_empty() { t!("the host").to_string() } else { listed(&heard.who) };
    Ok(Kept { text: if service && host { t!("{text} · {hears} will be told") } else if service { t!("{text} · the guests will be told") } else { text }, undo: !last, back: Back { undo, heard }, letters, event, trouble })
}
/// The engine's mail, which carries the event for other calendars, with the time as it is where the guests are.
fn letter(store: &Store, was: Option<&EventDraft>, now: Option<&EventDraft>, l: Draft) -> Draft {
    let off = l.attachments.iter().any(|a| a.mime.contains("CANCEL"));
    let Some(d) = (if off { was } else { now }).or(was).or(now) else { return l };
    let first = match (was, now) {
        (_, None) => t!("This will not take place:"), _ if off => t!("You are no longer expected at this:"),
        (None, _) => t!("I would like to invite you:"),
        // Who comes in later has not heard of it before.
        (Some(was), _) if !was.guests.iter().any(|g| l.to.iter().any(|t| t.to_lowercase().contains(&g.email.to_lowercase()))) => t!("I would like to invite you:"),
        _ => t!("This has changed:"),
    };
    let mut when = vec![];
    if d.all_day { when.push(span_of_days(d.start, d.end)) } else {
        let mut zones: Vec<Zone> = l.to.iter().filter_map(|g| Some(zones::of(store, g)?.0)).collect();
        zones.push(Zone::here());
        for z in zones { let line = t!("{} {}||time, place", span(&z, d.start, d.end), z.place()); if !when.contains(&line) { when.push(line) } }
    }
    // A link in the notes would be easily missed.
    let way = store.way_in(d).filter(|u| !d.place.contains(u.as_str())).unwrap_or_default();
    let body = [vec![first.to_string(), String::new(), named(&d.title)], when, vec![d.place.clone(), way].into_iter().filter(|p| !p.is_empty()).collect()].concat().join("\n");
    Draft { body, ..l }
}

/// Takes back the answer to an invitation that still waits in the outbox. False when it has left already.
pub fn take_answer_back(s: &Store, out: i64, u: EventUndo) -> Result<bool> {
    let due = s.outbox()?.into_iter().find(|o| o.id == out).map_or(0, |o| o.send_at);
    let Some(d) = s.cancel_send(out)? else { return Ok(false) };
    // Where it cannot be taken back the answer stays, so the host has to hear it after all, when it would have gone.
    if let Err(e) = s.undo_event(u) { s.enqueue(&d, due.max(crate::now_ms()))?; return Err(e) }
    // Ugot wrote it, so it is not kept as a draft either.
    s.delete_draft(d.id)?;
    Ok(true)
}

pub enum Undone { /// With what to say.
    Done(String), /// The guests have heard about it already and would hear again: only [`undo_and_tell`] takes it back.
    Ask(Question) }
fn take_back(s: &Store, b: &Back, tell: bool) -> Result<()> {
    match (b.undo.clone(), tell) {
        (Some(u), false) => s.undo_event(u), (Some(u), true) => s.undo_event_and_tell(u),
        (None, false) => s.remove_event(b.heard.id, 0, Scope::All).map(|_| ()), (None, true) => s.remove_event_and_tell(b.heard.id, 0, Scope::All).map(|_| ()),
    }
}
/// `text` is what was said when it was done.
fn said(text: &str, h: &Heard) -> String { if h.back.is_empty() { t!("Undone: {text}") } else { h.back.clone() } }
pub fn undo(s: &Store, text: &str, b: &Back) -> Result<Undone> {
    let h = &b.heard;
    // Whether the service has told them already, so that they would have to hear again.
    let passed = match &b.undo { Some(u) => s.undo_tells(u)?, None => { let p = s.calendar_uploads(h.calendar)?; h.told && !p.iter().any(|p| p.id == h.id) } };
    if !passed {
        match take_back(s, b, false) {
            Ok(()) => return Ok(Undone::Done(if h.host && s.is_quiet(h.id)? { format!("{}. {}", said(text, h), t!("Changes by the host may still not arrive here.")) } else { said(text, h) })),
            Err(_) if s.guest_mail(h.calendar, Some(h.id)).is_ok_and(|m| m == GuestMail::Always) => {}
            Err(e) => return Err(e),
        }
    }
    if h.host {
        let who = if h.who.is_empty() { t!("The host").into() } else { listed(&h.who) };
        return Ok(Undone::Ask(Question { title: t!("Undo this?").into(), text: t!("{who} already heard that you are not coming. Undo brings it back only here. Write to them if you are coming after all."), ways: vec![(t!("Undo"), Told::Nobody)] }))
    }
    let text = t!("{} already heard about it, so taking it back means another mail to them.", listed(&h.who));
    let text = if s.mails_often(h.id)? { format!("{text} {}", more_mails()) } else { text };
    Ok(Undone::Ask(Question { title: t!("Undo this and mail the guests again?").into(), text, ways: vec![(t!("Undo and tell the guests"), Told::Service)] }))
}
pub fn undo_and_tell(s: &Store, text: &str, b: &Back) -> Result<String> { take_back(s, b, true)?; Ok(said(text, &b.heard)) }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::{words::blank, Answer};
    #[test]
    fn guests_hear_only_what_they_would_see() {
        let d = blank(1, 0, 3_600_000, false, &Zone::fixed(0).unwrap());
        assert!(!matters(&d, &EventDraft { alerts: vec![5], free: true, ..d.clone() }));
        assert!(matters(&d, &EventDraft { start: 60_000, ..d.clone() }) && matters(&d, &EventDraft { title: "x".into(), ..d.clone() }));
        let g = |email: &str, answer| Guest { email: email.into(), name: String::new(), answer, organizer: false };
        use Answer::*;
        let with = |g| EventDraft { guests: vec![g], ..d.clone() };
        assert!(matters(&d, &with(g("ana@x.example", Waiting))) && !matters(&with(g("ana@x.example", Waiting)), &with(g("Ana@x.example", Yes))));
    }
    #[test]
    fn nobody_hears_unasked() {
        let s = Store::open_in_memory().unwrap();
        let (cal, z) = (s.calendars().unwrap()[0].id, Zone::fixed(0).unwrap());
        let d = EventDraft { title: "Plan".into(), ..blank(cal, 1_800_000_000_000, 1_800_003_600_000, false, &z) };
        let (g, q) = question(&s, &Change::Add(d.clone())).unwrap();
        assert!(g.is_empty() && q.is_none());
        let with = EventDraft { guests: vec![Guest { email: "ana@x.example".into(), name: "Ana".into(), answer: Answer::Waiting, organizer: false }], ..d };
        let (g, q) = question(&s, &Change::Add(with.clone())).unwrap();
        assert_eq!((g.len(), q.unwrap().ways.iter().map(|w| w.1).collect::<Vec<_>>()), (1, vec![Told::Letter, Told::Nobody]));
        let k = keep(&s, &Change::Add(with), Told::Nobody, &g, &z).unwrap();
        assert!(k.letters.is_empty() && s.outbox().unwrap().is_empty() && s.drafts().unwrap().is_empty());
        assert!(matches!(undo(&s, "Plan", &k.back).unwrap(), Undone::Done(t) if t == "Undone: Plan"));
        assert!(s.occurrences(1_799_999_999_999, 1_800_003_600_000).unwrap().is_empty());
    }
    #[test]
    fn a_private_event_is_not_opened_without_a_word() {
        use crate::calendar::sync::{Remote, Source};
        let s = Store::open_in_memory().unwrap();
        let own = s.add_calendar("Home").unwrap();
        let src = s.save_calendar_source(&Source { id: 0, origin: Origin::System, account_id: None, title: "x".into(), address: "a".into(), username: String::new(), secret: String::new(), mails: true, checked_at: None, error: None }).unwrap().id;
        let mac = s.found_calendars(src, &[Remote { remote_id: "r".into(), name: "Mac".into(), color: None, writable: true }]).unwrap()[0].id;
        let (t, z) = (1_800_000_000_000, Zone::fixed(0).unwrap());
        let d = |k: i64, private| EventDraft { title: "Doctor".into(), private, ..blank(k, t, t + 3_600_000, false, &z) };
        let asked = |c: &Change| question(&s, c).unwrap().1.map(|q| (q.text.contains("Mac"), q.ways.iter().map(|w| w.1).collect::<Vec<_>>()));
        let yes = Some((true, vec![Told::Nobody]));
        assert_eq!((asked(&Change::Add(d(mac, true))), asked(&Change::Add(d(mac, false))), asked(&Change::Add(d(own, true)))), (yes.clone(), None, None));
        for (private, want) in [(true, yes), (false, None)] {
            let id = s.add_event(&d(own, private)).unwrap();
            let o = s.occurrences(t, t + 1).unwrap().into_iter().find(|o| o.event_id == id).unwrap();
            let to = EventDraft { calendar_id: mac, ..o.event.clone() };
            assert_eq!(asked(&Change::Set(Box::new(o.clone()), Scope::All, to.clone())), want);
            assert_eq!(asked(&Change::Set(Box::new(o.clone()), Scope::All, EventDraft { private: false, ..to })), None, "the user made it public");
            assert_eq!(asked(&Change::Set(Box::new(o.clone()), Scope::All, EventDraft { title: "x".into(), ..o.event.clone() })), None);
            s.change_event(id, o.original_start, Scope::All, &EventDraft { calendar_id: mac, ..o.event.clone() }).unwrap();
            assert!(s.occurrences(t, t + 1).unwrap().iter().all(|o| o.event.calendar_id != mac || !o.event.private), "it is shown as the calendar has it");
        }
    }
    /// Before the first contact nobody knows whether the server writes to the host. Then nothing is promised.
    #[test]
    fn a_host_is_promised_no_word_from_an_unknown_server() {
        use crate::calendar::{sync::{Item, Remote, Source, What}, Entry, Found};
        let s = Store::open_in_memory().unwrap();
        let src = s.save_calendar_source(&Source { id: 0, origin: Origin::CalDav, account_id: None, title: "x".into(), address: "a".into(), username: "me@test.dev".into(), secret: String::new(), mails: false, checked_at: None, error: None }).unwrap().id;
        let k = s.found_calendars(src, &[Remote { remote_id: "r".into(), name: "x".into(), color: None, writable: true }]).unwrap()[0].id;
        let t = 1_800_000_000_000;
        let g = |email: &str, organizer| Guest { email: email.into(), name: String::new(), answer: Answer::Yes, organizer };
        let d = EventDraft { title: "Choir".into(), repeats: "FREQ=DAILY;COUNT=5".into(), guests: vec![g("bo@test.dev", true), g("me@test.dev", false)], ..blank(k, t, t + 3_600_000, false, &Zone::fixed(0).unwrap()) };
        let f = Found { uid: "a".into(), entry: Entry { me: Some("me@test.dev".into()), ..Entry::new(d) }, times: vec![] };
        let raw = crate::calendar::ics::write(&[f.clone()], "");
        s.came_down(k, &[Item { remote_id: "a.ics".into(), etag: "1".into(), raw: Some(raw), what: What::Event { found: f, whole: true } }], None, "").unwrap();
        let o = s.occurrences(t, t + 9 * 86_400_000).unwrap().remove(1);
        let ways = || question(&s, &Change::Remove(Box::new(o.clone()), Scope::This)).unwrap().1.map(|q| q.ways.iter().map(|w| w.1).collect::<Vec<_>>());
        assert_eq!(ways(), Some(vec![Told::Nobody]));
        s.server_serves(src, true).unwrap();
        assert_eq!(ways(), Some(vec![Told::Service, Told::Nobody]));
        s.server_serves(src, false).unwrap();
        assert_eq!(ways(), None);
    }
}
