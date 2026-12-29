//! What is said about events, the same on every device, and what of the calendar is worth speaking of.

use super::{days::{date, spot, whole_day, DAY, MS, SNAP}, Alert, Answer, EventDraft, Guest, Invitation, InvitationState as Is, Occurrence};
use crate::{format, who, zones::{self, Zone}, Result, Store};


pub fn blank(calendar: i64, start: i64, end: i64, all_day: bool, zone: &Zone) -> EventDraft {
    EventDraft { calendar_id: calendar, title: String::new(), start, end, all_day, zone: zone.id.clone(), place: String::new(), notes: String::new(), repeats: String::new(), guests: vec![], alerts: vec![], free: false, ..Default::default() }
}
pub fn named(title: &str) -> String { if title.trim().is_empty() { t!("(no title)").into() } else { title.into() } }
pub fn guest_name(g: &Guest) -> String { if g.name.trim().is_empty() { g.email.clone() } else { who::clean(&g.name) } }
/// "Ana, Ken and 3 more".
pub fn listed(who: &[String]) -> String {
    match who { [] => t!("the guests").into(), [a] => a.clone(), [a, b] => t!("{a} and {b}"), [a, b, rest @ ..] => n!(rest.len(), "{a}, {b} and {n} more", "{a}, {b} and {n} more") }
}

/// "Thu 17 Dec 13:00–13:45" on the clock there.
pub fn span(z: &Zone, start: i64, end: i64) -> String {
    let (a, b) = (z.clock(start), z.clock(end));
    let to = if a.date() == b.date() || end - start < MS / 2 { format::hour(b) } else { format::day_and_hour(b) };
    format!("{}–{to}", format::day_and_hour(a))
}
/// The first and last day of a whole-day event.
pub fn span_of_days(start: i64, end: i64) -> String {
    let day = |d: i32| format::write_there(date(d).and_time(Default::default()), format::WEEKDAY_AND_DAY);
    let (a, b) = (whole_day(start), whole_day(end) - 1);
    if b <= a { day(a) } else { format!("{} – {}", day(a), day(b)) }
}
pub fn time_of(z: &Zone, d: &EventDraft) -> String { if d.all_day { span_of_days(d.start, d.end) } else { span(z, d.start, d.end) } }
/// The same moment elsewhere: "Thu 17 Dec 20:00–20:45 in Madrid · 7 h ahead".
pub fn span_there(z: &Zone, start: i64, end: i64) -> String {
    let there = t!("{} {}||time, place", span(z, start, end), z.place());
    let d = zones::difference(z.offset(start), Zone::here().offset(start));
    if zones::night(z.clock(start)) { t!("{there} · {d} · it is night there") } else { format!("{there} · {d}") }
}

/// The day an event is on by its own clock, which is the one its rule goes by.
pub fn own_day(d: &EventDraft) -> i32 { if d.all_day { whole_day(d.start) } else { spot(&Zone::by_id(&d.zone).unwrap_or_else(Zone::here), d.start).0 } }
/// How often it can be chosen to repeat, first not at all, with what it has now.
pub fn rules(d: &EventDraft) -> Vec<String> { super::pattern::choices(d) }
pub fn rule_name(rule: &str, d: &EventDraft) -> String { super::pattern::say(rule, d) }

/// Minutes before the start; for a whole day, before its midnight.
pub fn alert(m: i32, all_day: bool) -> String {
    if all_day {
        let (days, minute) = day_alert(m);
        let at = format::hour(date(1).and_time(Default::default()) + chrono::Duration::minutes(i64::from(minute)));
        return match days {
            0 => t!("On the day at {at}"), 1 => t!("The day before at {at}"),
            n if n % 7 == 0 => n!(i64::from(n) / 7, "{n} week before at {at}", "{n} weeks before at {at}"), n => n!(i64::from(n), "{n} day before at {at}", "{n} days before at {at}"),
        };
    }
    match m {
        0 => t!("When it begins").into(),
        m if m > 0 && m % 10_080 == 0 => n!(i64::from(m) / 10_080, "{n} week before", "{n} weeks before"),
        m if m > 0 && m % 1440 == 0 => n!(i64::from(m) / 1440, "{n} day before", "{n} days before"),
        m if m > 0 && m % 60 == 0 => n!(i64::from(m) / 60, "{n} hour before", "{n} hours before"),
        m => n!(i64::from(m), "{n} minute before", "{n} minutes before"),
    }
}
/// An alert of a whole day as so many days before it, and the minute of that day.
pub fn day_alert(m: i32) -> (i32, i32) { let days = (m + DAY - 1).div_euclid(DAY).max(0); (days, (days * DAY - m).clamp(0, DAY - 1)) }
pub fn alert_on_day(days: i32, minute: i32) -> i32 { days * DAY - minute }
/// The alerts to choose from, with those that the event has.
pub fn alerts(d: &EventDraft) -> Vec<i32> {
    let mut all = if d.all_day { vec![-540, 900, 360, 9540] } else { vec![0, 5, 10, 15, 30, 60, 120, 1440, 10_080] };
    for m in &d.alerts { if !all.contains(m) { all.push(*m) } }
    all
}
/// Of a guest.
pub fn answered(a: Answer) -> &'static str { match a { Answer::Yes => t!("comes||a guest"), Answer::Maybe => t!("maybe||a guest"), Answer::No => t!("does not come||a guest"), Answer::Waiting => t!("no answer yet||a guest") } }
/// On a button.
pub fn answer(a: Answer) -> &'static str { match a { Answer::Yes => t!("Yes"), Answer::Maybe => t!("Maybe"), Answer::No => t!("No||an answer"), Answer::Waiting => t!("no answer yet") } }
/// Of the user.
pub fn own_answer(a: Answer) -> &'static str { match a { Answer::Yes => t!("You said that you come"), Answer::Maybe => t!("You said maybe"), Answer::No => t!("You said no"), Answer::Waiting => t!("Not answered yet") } }

/// The clocks of the guests who live by another one than the user, each with first names.
pub fn far(store: &Store, d: &EventDraft) -> Vec<(Zone, Vec<String>)> {
    let (accounts, mut far) = (store.accounts().unwrap_or_default(), Vec::<(Zone, Vec<String>)>::new());
    for g in d.guests.iter().filter(|g| !who::is_me(&g.email, &accounts)) {
        let Some((z, _)) = zones::of(store, &g.email) else { continue };
        let name = who::clean(if g.name.is_empty() { &g.email } else { &g.name }).split(' ').next().unwrap_or_default().to_string();
        match far.iter_mut().find(|o| o.0.offset(d.start) == z.offset(d.start)) { Some(o) => o.1.push(name), None => far.push((z, vec![name])) }
    }
    far
}

// ------------------------------------------------------------------ moving

/// Where an event is once it was carried to a day and minute: `into` is how far behind its beginning it was taken, `whole_days`
/// that it is let go where whole days are. By steps from where it was, so that 9:05 stays at five past.
pub fn carried(z: &Zone, e: &EventDraft, day: i32, minute: i32, into: i32, whole_days: bool) -> (i64, i64, bool) {
    use super::days::{moment, whole};
    let near = |m: i32| (m + SNAP / 2).div_euclid(SNAP) * SNAP;
    if whole_days {
        let long = if e.all_day { whole_day(e.end) - whole_day(e.start) } else { 1 };
        let first = if e.all_day { day - into / DAY } else { day };
        (whole(first), whole(first + long), true)
    } else if e.all_day {
        let start = moment(z, day, minute.div_euclid(SNAP) * SNAP);
        (start, start + i64::from(super::typed::usual()) * 60_000, false)
    } else {
        let (was, m) = spot(z, e.start);
        let by = near(day * DAY + minute - into - (was * DAY + m));
        let start = if by == 0 { e.start } else { moment(z, was, m + by) };
        (start, start + e.end - e.start, false)
    }
}
/// With hours, but a day or longer. It stands among the whole days, and there it goes by days and keeps its hours.
pub fn long(e: &EventDraft) -> bool { !e.all_day && e.end - e.start >= i64::from(DAY) * 60_000 }
/// The beginning or the end of such an event on another day.
pub fn pulled(z: &Zone, e: &EventDraft, top: bool, day: i32) -> (i64, i64) {
    let to = |t: i64| super::days::moment(z, day, spot(z, t).1);
    let least = i64::from(SNAP) * 60_000;
    if top { (if to(e.start) + least <= e.end { to(e.start) } else { e.start }, e.end) } else { (e.start, if to(e.end) >= e.start + least { to(e.end) } else { e.end }) }
}
/// The beginning or the end of an event pulled to a day and minute.
pub fn stretched(z: &Zone, e: &EventDraft, top: bool, day: i32, minute: i32) -> (i64, i64) {
    use super::days::{moment, whole};
    let minute = (minute + SNAP / 2).div_euclid(SNAP) * SNAP;
    match (e.all_day, top) {
        (true, true) => (whole(day.min(whole_day(e.end) - 1)), e.end), (true, false) => (e.start, whole(day.max(whole_day(e.start)) + 1)),
        (false, true) => (moment(z, day, minute).min(e.end - i64::from(SNAP) * 60_000), e.end), (false, false) => (e.start, moment(z, day, minute).max(e.start + i64::from(SNAP) * 60_000)),
    }
}

// ------------------------------------------------------------ what is next

const MINUTE: i64 = 60_000;
/// So long before it a call can be joined, and so long after its beginning an event is still the next one.
pub const NEAR: i64 = 10 * MINUTE;
/// Further ahead nobody needs to hear about it.
pub const AHEAD: i64 = 12 * 60 * MINUTE;

/// The one to speak of. A call that goes on counts until it is over, unless something else begins soon.
pub fn choose(all: &[Occurrence], now: i64) -> Option<&Occurrence> {
    let mine = || all.iter().filter(|o| !o.cancelled && !o.event.all_day && o.answer != Some(Answer::No) && o.event.end > now);
    let soon = mine().filter(|o| o.event.start > now && o.event.start < now + AHEAD).min_by_key(|o| o.event.start);
    let goes = mine().filter(|o| o.event.start <= now && (o.join.is_some() || now - o.event.start < NEAR)).max_by_key(|o| o.event.start);
    if soon.is_some_and(|o| o.event.start - now <= NEAR) { soon } else { goes.or(soon) }
}
/// The link comes from whoever wrote the event.
pub fn call(o: &Occurrence) -> Option<String> { o.join.clone().filter(|u| u.starts_with("https://")) }

/// A notification about an event: what it says, and whether there is a call to join.
pub struct Reminder { pub tag: String, pub title: String, pub body: String, pub joins: bool }
/// `discreet`: no title, when nobody else should read it.
pub fn reminder(a: &Alert, discreet: bool) -> Reminder {
    let one = |s: &str| format::shorten(&s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>(), 120);
    let when = if a.all_day { t!("all day").to_string() } else { format::hour(Zone::here().clock(a.start)) };
    Reminder {
        tag: format!("event:{}:{}", a.event_id, a.start), title: if discreet { t!("An event begins soon").into() } else { one(&named(&a.title)) },
        body: if discreet || a.place.is_empty() { when } else { format!("{when} · {}", one(&a.place)) }, joins: a.join.as_ref().is_some_and(|u| u.starts_with("https://")),
    }
}
/// The event and its start that a tag names. More may follow, where one event has several.
pub fn tagged(tag: &str) -> Option<(i64, i64)> { tag.strip_prefix("event:").and_then(|t| t.split_once(':')).and_then(|(a, b)| Some((a.parse().ok()?, b.split(':').next()?.parse().ok()?))) }

// ------------------------------------------------------- an invitation in mail

/// What stands above a mail that says something about an event.
pub struct Card {
    pub heading: String, pub when: String, /// On the clock of the event, where that is another one.
    pub there: Option<String>, pub place: String, /// "Ana invites".
    pub from: Option<String>, pub host: String, /// Did not come from the host, so there is nothing to press.
    pub doubtful: bool, pub warning: Option<String>, pub known: Option<&'static str>, /// What else is at that time.
    pub beside: Option<String>, /// It does not take place any more.
    pub off: bool, pub answers: bool, /// Without an answer: the button, and what is said when it is done.
    pub take: Option<(&'static str, String)>,
}
/// The titles of what else is on then.
pub fn beside(store: &Store, i: &Invitation) -> Result<Vec<String>> {
    let e = &i.event;
    if e.all_day || e.end <= crate::now_ms() { return Ok(vec![]) }
    Ok(store.occurrences(e.start, e.end)?.into_iter().filter(|o| !o.cancelled && !o.event.all_day && !o.event.free && Some(o.event_id) != i.event_id && o.answer != Some(Answer::No) && o.event.end > e.start && o.event.start < e.end).map(|o| named(&o.event.title)).collect())
}
/// Whether an answer can be given to it.
pub fn may_answer(i: &Invitation) -> bool { i.answer.is_some() && matches!(i.state, Is::New | Is::Known | Is::Changed) }
/// `sender`: whose mail it is. `beside` as above.
pub fn card(i: &Invitation, sender: &str, beside: &[String]) -> Card {
    let (e, z) = (&i.event, Zone::here());
    let host = i.organizer.as_ref().map(guest_name).unwrap_or_default();
    let (doubtful, title, answers) = (i.state == Is::Doubtful, named(&e.title), may_answer(i));
    let heading = match i.state {
        Is::New | Is::Known | Is::Old | Is::Doubtful => title.clone(),
        Is::Changed => t!("Changed: {title}"), Is::Cancelled | Is::Gone => t!("Cancelled: {title}"),
        Is::Answered => { let g = i.guest.as_ref(); let who = g.map(guest_name).unwrap_or_default(); match g.map(|g| g.answer) { Some(Answer::Yes) => t!("{who} comes to {title}"), Some(Answer::No) => t!("{who} does not come to {title}"), _ => t!("{who} may come to {title}") } }
    };
    // One line at most about what to know, the most important first.
    let warning = if doubtful { Some(t!("Be careful: this did not come from the host of the event, so it may be forged. Your calendar stays as it is.").to_string()) }
        else if !i.by_organizer && i.state != Is::Answered && !host.is_empty() { Some(t!("{} sent this, not the host {host}.", sender)) } else { None };
    let open = (matches!(i.state, Is::New | Is::Changed) || i.answer == Some(Answer::Waiting)) && !e.all_day && e.end > crate::now_ms();
    Card {
        heading, when: time_of(&z, e), there: Zone::by_id(&e.zone).filter(|t| !e.all_day && t.offset(e.start) != z.offset(e.start)).map(|t| format!("{} {}", span(&t, e.start, e.end), t.place())), place: e.place.clone(),
        from: (!host.is_empty() && i.state != Is::Answered).then(|| t!("{host} invites")), doubtful, warning,
        known: match i.state { Is::Old => Some(t!("Your calendar has a newer version.")), Is::Gone => Some(t!("It is not in your calendar.")), _ if i.cut => Some(t!("It repeats in a way that Ugot cannot work out to the end, so later times are missing.")), _ => None },
        beside: open.then(|| match beside { [] => t!("You are free then").to_string(), [a] => t!("At the same time: {a}"), [a, rest @ ..] => n!(rest.len(), "At the same time: {a} and {n} more", "At the same time: {a} and {n} more") }),
        off: matches!(i.state, Is::Cancelled | Is::Gone), answers,
        take: match i.state {
            _ if answers || doubtful => None,
            Is::New => Some((t!("Add to calendar"), t!("{title} added||an event"))),
            Is::Changed => Some((t!("Change it in the calendar"), t!("Event changed").into())),
            Is::Cancelled => Some((t!("Take it out of the calendar"), t!("{} deleted||an event", title))),
            Is::Answered => Some((t!("Note it in the calendar"), t!("Answer noted").into())),
            _ => None,
        }, host,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::days::{moment, number, whole};
    fn at(title: &str, start: i64, end: i64, call: bool) -> Occurrence {
        let mut o = Occurrence { event_id: start, original_start: start * MINUTE, event: blank(1, start * MINUTE, end * MINUTE, false, &Zone::here()), answer: None, cancelled: false, join: None, pending: false };
        (o.event.title, o.join) = (title.into(), call.then(|| "https://call.example".into()));
        o
    }
    #[test]
    fn the_one_to_speak_of() {
        let all = [at("Call", 0, 60, true), at("Desk", 20, 40, false), at("Late", 900, 960, false)];
        let name = |m: i64| choose(&all, m * MINUTE).map(|o| o.event.title.clone());
        assert_eq!(name(-5).as_deref(), Some("Call"));
        assert_eq!(name(5).as_deref(), Some("Call"));
        assert_eq!(name(12).as_deref(), Some("Desk"), "begins soon");
        assert_eq!(name(35).as_deref(), Some("Call"), "still goes on");
        assert_eq!(name(70), None, "more than twelve hours ahead");
        let mut no = all.to_vec();
        no[0].answer = Some(Answer::No);
        assert_eq!(choose(&no, 5 * MINUTE).unwrap().event.title, "Desk");
    }
    #[test]
    fn names_are_listed() {
        let names = |n: usize| listed(&["Ana", "Bo", "Cy", "Di"][..n].iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!([names(0), names(1), names(2), names(4)], ["the guests", "Ana", "Ana and Bo", "Ana, Bo and 2 more"]);
    }
    /// Over the night in which the clocks go forward, too: what was at five past nine is at five past.
    #[test]
    fn carrying_and_stretching() {
        let z = Zone::by_id("Europe/London").unwrap();
        let day = number(chrono::NaiveDate::from_ymd_opt(2027, 3, 27).unwrap());
        let e = blank(1, moment(&z, day, 545), moment(&z, day, 605), false, &z);
        // Taken ten minutes in, and let go a day later at 9:17: ten to a quarter past.
        let (a, b, all) = carried(&z, &e, day + 1, 557, 10, false);
        assert_eq!((spot(&z, a), b - a, all), ((day + 1, 545), 3_600_000, false));
        assert_eq!(spot(&z, carried(&z, &e, day, 580, 10, false).0), (day, 575));
        assert_eq!(carried(&z, &e, day, 556, 10, false).0, e.start, "hardly moved");
        assert_eq!(carried(&z, &e, day + 1, 0, 0, true), (whole(day + 1), whole(day + 2), true));
        let long = EventDraft { start: whole(day), end: whole(day + 3), all_day: true, ..e.clone() };
        assert_eq!(carried(&z, &long, day + 3, 0, DAY, true), (whole(day + 2), whole(day + 5), true));
        assert_eq!(stretched(&z, &long, false, day - 9, 0), (whole(day), whole(day + 1)));
        assert_eq!(stretched(&z, &e, false, day, 100), (e.start, e.start + i64::from(SNAP) * MINUTE));
        assert_eq!(spot(&z, stretched(&z, &e, true, day, 480).0), (day, 480));
    }
    #[test]
    fn alerts_in_words() {
        assert_eq!([alert(10, false), alert(60, false), alert(2880, false), alert(10_080, false), alert(90, false)], ["10 minutes before", "1 hour before", "2 days before", "1 week before", "90 minutes before"]);
        // By the clock of the day, however far ahead.
        assert_eq!([-540, 900, 360, 2340, 9540].map(|m| alert(m, true)), ["On the day at 09:00", "The day before at 09:00", "The day before at 18:00", "2 days before at 09:00", "1 week before at 09:00"].map(|t| t.to_string()));
        for (days, minute) in [(0, 540), (1, 1080), (7, 0)] { assert_eq!(day_alert(alert_on_day(days, minute)), (days, minute)) }
    }
    #[test]
    fn a_tag_names_its_event() {
        let a = Alert { event_id: 7, original_start: 5, start: 60, all_day: false, title: "Plan\n".into(), place: "Room 2".into(), join: Some("http://x.example".into()), minutes: 10 };
        let r = reminder(&a, false);
        assert_eq!((tagged(&r.tag), r.title.as_str(), r.joins), (Some((7, 60)), "Plan ", false));
        assert!(!reminder(&a, true).body.contains("Room") && tagged("event:x:1").is_none());
    }
}
