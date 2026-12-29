//! EventKit. Everything here talks to the real calendars of the Mac, so nothing here has a test: what can be decided without it is in
//! `system.rs`.

use super::system::{Access, Shown, SystemCalendars};
use block2::RcBlock;
use objc2::{rc::{autoreleasepool, Retained}, runtime::Bool, sel, AnyThread, ClassType};
use objc2_event_kit::*;
use objc2_foundation::{NSArray, NSDate, NSError, NSNotification, NSNotificationCenter, NSNumber, NSString, NSTimeZone};
use std::{ptr::NonNull, sync::{mpsc, Mutex, MutexGuard}, time::Duration};
use ugot_core::calendar::{ics, repeats::{write_day, write_time, Freq, Rule, Until}, sync::Remote, zones::{self, DAY}, Answer, Entry, EventDraft, Guest};

/// Opened at the first use, which is after the user connected the calendars of the Mac.
#[derive(Default)]
pub struct EventKit { store: Mutex<Option<Store>> }
struct Store(Retained<EKEventStore>);
// SAFETY: it is only reached through the lock, one thread at a time, and nothing that came from it leaves the lock.
unsafe impl Send for Store {}

fn access() -> Access {
    // SAFETY: only reads a number, and never shows the question.
    match unsafe { EKEventStore::authorizationStatusForEntityType(EKEntityType::Event) }.0 {
        0 => Access::NotAsked,
        3 => Access::Allowed,
        // 4: may only add. Seeing them is another question.
        4 => Access::NotAsked,
        _ => Access::Refused,
    }
}
fn said(e: &NSError) -> String { crate::one_line(&e.localizedDescription().to_string(), 200) }
fn ms(d: &NSDate) -> i64 { (d.timeIntervalSince1970() * 1000.0).round() as i64 }
fn date(ms: i64) -> Retained<NSDate> { NSDate::dateWithTimeIntervalSince1970(ms as f64 / 1000.0) }
fn day_of(ms: i64) -> i64 { zones::local(ms, &zones::system()).div_euclid(DAY) }
fn midnight(day_ms: i64) -> i64 { zones::moment(day_ms / 1000, &zones::system()).unwrap_or(day_ms) }

impl EventKit {
    fn open(&self) -> (MutexGuard<'_, Option<Store>>, Retained<EKEventStore>) {
        let mut g = self.store.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: a plain constructor.
        let s = g.get_or_insert_with(|| Store(unsafe { EKEventStore::new() })).0.clone();
        (g, s)
    }
}

// SAFETY of all that follows: plain messages with the types that the headers name, inside the lock and an autorelease pool.
unsafe fn calendar(s: &EKEventStore, id: &str) -> Result<Retained<EKCalendar>, String> { s.calendarWithIdentifier(&NSString::from_str(id)).ok_or_else(|| t!("That calendar is gone").into()) }
/// The same for all times of an event, also for changed ones.
unsafe fn name(e: &EKEvent) -> String {
    let id = e.calendarItemExternalIdentifier().unwrap_or_else(|| e.calendarItemIdentifier()).to_string();
    id.split("/RID=").next().unwrap_or_default().to_string()
}
unsafe fn found(s: &EKEventStore, k: &EKCalendar, from: i64, to: i64) -> Vec<Retained<EKEvent>> {
    let p = s.predicateForEventsWithStartDate_endDate_calendars(&date(from), &date(to), Some(&NSArray::from_slice(&[k])));
    s.eventsMatchingPredicate(&p).to_vec()
}
unsafe fn guest(p: &EKParticipant, organizer: bool) -> Option<Guest> {
    let url = p.URL().absoluteString()?.to_string();
    let email = url.get(..7).filter(|m| m.eq_ignore_ascii_case("mailto:")).map(|_| url[7..].to_lowercase()).filter(|m| ugot_core::actions::valid_email(m))?;
    let answer = match p.participantStatus().0 { 2 => Answer::Yes, 3 => Answer::No, 4 => Answer::Maybe, _ => Answer::Waiting };
    Some(Guest { name: p.name().map(|n| n.to_string()).filter(|n| *n != email).unwrap_or_default(), email, answer, organizer })
}
const DAYS: [&str; 7] = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"];
unsafe fn rule(r: &EKRecurrenceRule, all_day: bool) -> String {
    let mut s = format!("FREQ={};INTERVAL={}", ["DAILY", "WEEKLY", "MONTHLY", "YEARLY"].get(r.frequency().0 as usize).unwrap_or(&"DAILY"), r.interval().max(1));
    if let Some(e) = r.recurrenceEnd() {
        let n = e.occurrenceCount();
        if n > 0 { s += &format!(";COUNT={n}") }
        else if let Some(d) = e.endDate() { s += &if all_day { format!(";UNTIL={}", write_day(day_of(ms(&d)))) } else { format!(";UNTIL={}Z", write_time(ms(&d) / 1000)) } }
    }
    if let Some(d) = r.daysOfTheWeek() { let v: Vec<String> = d.iter().filter_map(|d| { let n = d.weekNumber(); let w = DAYS.get((d.dayOfTheWeek().0 - 1) as usize)?; Some(if n == 0 { w.to_string() } else { format!("{n}{w}") }) }).collect(); if !v.is_empty() { s += &format!(";BYDAY={}", v.join(",")) } }
    for (n, l) in [("BYMONTHDAY", r.daysOfTheMonth()), ("BYMONTH", r.monthsOfTheYear()), ("BYSETPOS", r.setPositions())] { let v: Vec<String> = l.iter().flat_map(|l| l.iter().map(|x| x.as_i64().to_string()).collect::<Vec<_>>()).collect(); if !v.is_empty() { s += &format!(";{n}={}", v.join(",")) } }
    if let Some(w) = usize::try_from(r.firstDayOfTheWeek() - 1).ok().and_then(|n| DAYS.get(n)) { s += &format!(";WKST={w}") }
    Rule::parse(&s).map(|r| r.write()).unwrap_or_default()
}
unsafe fn shown(e: &EKEvent) -> Shown {
    let all_day = e.isAllDay();
    let (from, to) = (ms(&e.startDate()), ms(&e.endDate()));
    let (start, end) = if all_day { let a = day_of(from); (a * DAY * 1000, (day_of((to - 1000).max(from)) + 1).max(a + 1) * DAY * 1000) } else { (from, to.max(from)) };
    let text = |s: Option<Retained<NSString>>| s.map(|s| s.to_string()).unwrap_or_default();
    let (place, notes) = (text(e.location()), text(e.notes()));
    let mut guests: Vec<Guest> = e.organizer().and_then(|o| guest(&o, true)).into_iter().collect();
    let mut me = e.organizer().filter(|o| o.isCurrentUser()).and_then(|o| guest(&o, true)).map(|g| g.email);
    // Some accounts name people by something else than a mail address.
    let (hosts, host_hidden) = (e.organizer().is_some_and(|o| o.isCurrentUser()), e.organizer().is_some() && guests.is_empty());
    for p in e.attendees().iter().flat_map(|a| a.to_vec()) {
        let Some(g) = guest(&p, false) else { continue };
        if p.isCurrentUser() { me = Some(g.email.clone()) }
        match guests.iter_mut().find(|x| x.email == g.email) { Some(x) => x.answer = g.answer, None => guests.push(g) }
    }
    let begin = if all_day { midnight(start) } else { start };
    let mut alerts: Vec<i32> = e.alarms().iter().flat_map(|a| a.to_vec()).filter_map(|a| { let before = match a.absoluteDate() { Some(d) => (begin - ms(&d)) / 60_000, None => (-a.relativeOffset() / 60.0).round() as i64 }; i32::try_from(before).ok() }).collect();
    alerts.sort_unstable(); alerts.dedup();
    let zone = e.timeZone().map(|z| z.name().to_string()).filter(|z| zones::zone(z).is_some()).unwrap_or_else(zones::here);
    let url = e.URL().and_then(|u| u.absoluteString()).map(|s| s.to_string()).unwrap_or_default();
    let repeats = e.recurrenceRules().and_then(|r| r.to_vec().first().map(|r| rule(r, all_day))).unwrap_or_default();
    let join = ics::join_link([url.as_str(), &place, &notes]);
    let served = hosts && e.attendees().iter().flat_map(|a| a.to_vec()).any(|p| !p.isCurrentUser());
    let detached = e.isDetached();
    let original = e.occurrenceDate().map_or(from, |d| ms(&d));
    let draft = EventDraft { calendar_id: 0, title: e.title().to_string(), start, end, all_day, zone: if all_day { String::new() } else { zone }, place, notes, repeats: if detached { String::new() } else { repeats }, guests, alerts, free: e.availability().0 == 1, ..Default::default() };
    Shown { id: name(e), original_start: if all_day { day_of(original) * DAY * 1000 } else { original }, detached, entry: Entry { join, me, served, host_hidden, cancelled: e.status().0 == 3, ..Entry::new(draft) } }
}
unsafe fn made_rule(text: &str) -> Option<Retained<EKRecurrenceRule>> {
    let r = Rule::parse(text)?;
    let numbers = |v: Vec<i64>| (!v.is_empty()).then(|| NSArray::from_retained_slice(&v.into_iter().map(NSNumber::new_i64).collect::<Vec<_>>()));
    let days: Vec<_> = r.by_day.iter().map(|(n, w)| EKRecurrenceDayOfWeek::dayOfWeek_weekNumber(EKWeekday((*w as isize + 1) % 7 + 1), *n as isize)).collect();
    let end = match (&r.count, &r.until) {
        (Some(n), _) => Some(EKRecurrenceEnd::recurrenceEndWithOccurrenceCount((*n).max(1) as usize)),
        (_, Some(u)) => Some(EKRecurrenceEnd::recurrenceEndWithEndDate(&date(match u { Until::Moment(t) => *t, Until::Day(d) => midnight(*d * DAY * 1000) + DAY * 1000 - 1000, Until::Local(t) => midnight(*t * 1000) }))),
        _ => None,
    };
    let freq = EKRecurrenceFrequency(match r.freq { Freq::Daily => 0, Freq::Weekly => 1, Freq::Monthly => 2, Freq::Yearly => 3 });
    let days = (!days.is_empty()).then(|| NSArray::from_retained_slice(&days));
    let (month_days, months, places) = (numbers(r.by_month_day.iter().map(|n| *n as i64).collect()), numbers(r.by_month.iter().map(|n| *n as i64).collect()), numbers(r.by_set_pos.iter().map(|n| *n as i64).collect()));
    Some(EKRecurrenceRule::initRecurrenceWithFrequency_interval_daysOfTheWeek_daysOfTheMonth_monthsOfTheYear_weeksOfTheYear_daysOfTheYear_setPositions_end(EKRecurrenceRule::alloc(), freq, (r.interval as isize).max(1), days.as_deref(), month_days.as_deref(), months.as_deref(), None, None, places.as_deref(), end.as_deref()))
}
/// Only what is different, so that everything Ugot does not know stays as it is.
unsafe fn change(e: &EKEvent, old: Option<&EventDraft>, new: &EventDraft, single: bool) {
    let differs = |f: fn(&EventDraft) -> &str| old.is_none_or(|o| f(o) != f(new));
    if differs(|d| &d.title) { e.setTitle(Some(&NSString::from_str(&new.title))) }
    if differs(|d| &d.place) { e.setLocation(Some(&NSString::from_str(&new.place))) }
    if differs(|d| &d.notes) { e.setNotes(Some(&NSString::from_str(&new.notes))) }
    if old.is_none_or(|o| (o.start, o.end, o.all_day, &o.zone) != (new.start, new.end, new.all_day, &new.zone)) {
        e.setAllDay(new.all_day);
        if new.all_day { e.setTimeZone(None) } else { e.setTimeZone(NSTimeZone::timeZoneWithName(&NSString::from_str(&new.zone)).as_deref()) }
        let (a, b) = if new.all_day { (midnight(new.start), midnight(new.end - DAY * 1000)) } else { (new.start, new.end) };
        e.setStartDate(Some(&date(a)));
        e.setEndDate(Some(&date(b)));
    }
    if old.is_none_or(|o| o.free != new.free) && (new.free || old.is_some()) { e.setAvailability(EKEventAvailability(isize::from(new.free))) }
    if old.is_none_or(|o| o.alerts != new.alerts) { e.setAlarms(Some(&NSArray::from_retained_slice(&new.alerts.iter().map(|m| EKAlarm::alarmWithRelativeOffset(-f64::from(*m) * 60.0)).collect::<Vec<_>>()))) }
    if !single && old.is_none_or(|o| o.repeats != new.repeats) { e.setRecurrenceRules(made_rule(&new.repeats).map(|r| NSArray::from_retained_slice(&[r])).as_deref()) }
}
unsafe fn first_of(s: &EKEventStore, k: &EKCalendar, id: &str) -> Option<Retained<EKEvent>> {
    let mine = |e: &Retained<EKEvent>| e.calendar().is_some_and(|c| c.calendarIdentifier().isEqualToString(&k.calendarIdentifier()));
    let mut all: Vec<_> = s.calendarItemsWithExternalIdentifier(&NSString::from_str(id)).to_vec().into_iter().filter_map(|i| i.downcast::<EKEvent>().ok()).filter(mine).collect();
    if all.is_empty() { all.extend(s.calendarItemWithIdentifier(&NSString::from_str(id)).and_then(|i| i.downcast::<EKEvent>().ok()).filter(mine)) }
    all.sort_by_key(|e| (e.isDetached(), ms(&e.startDate())));
    all.into_iter().next()
}

impl SystemCalendars for EventKit {
    fn access(&self) -> Access { access() }
    fn ask(&self) -> Access {
        if access() != Access::NotAsked { return access() }
        let (tx, rx) = mpsc::channel::<bool>();
        autoreleasepool(|_| {
            let (_lock, s) = self.open();
            let done = RcBlock::new(move |yes: Bool, _: *mut NSError| { let _ = tx.send(yes.as_bool()); });
            // SAFETY: the block lives until it was called, because the system copies it. The newer question came with macOS 14.
            unsafe {
                let p = RcBlock::as_ptr(&done).cast();
                if EKEventStore::class().instance_method(sel!(requestFullAccessToEventsWithCompletion:)).is_some() { s.requestFullAccessToEventsWithCompletion(p) } else { #[allow(deprecated)] s.requestAccessToEntityType_completion(EKEntityType::Event, p) }
            }
        });
        let yes = rx.recv_timeout(Duration::from_secs(600)).unwrap_or(false);
        // The answer comes before the status knows of it: on iOS that still says "not asked" for a moment.
        for _ in 0..30 { if !yes || access() == Access::Allowed { break } std::thread::sleep(Duration::from_millis(100)) }
        // One that was opened before the answer sees nothing.
        *self.store.lock().unwrap_or_else(|e| e.into_inner()) = None;
        match access() { Access::NotAsked => Access::Refused, a => a }
    }
    fn calendars(&self) -> Result<Vec<Remote>, String> {
        let (_lock, s) = self.open();
        autoreleasepool(|_| unsafe {
            Ok(s.calendarsForEntityType(EKEntityType::Event).to_vec().iter().map(|k| Remote {
                remote_id: k.calendarIdentifier().to_string(), name: k.title().to_string(), writable: k.allowsContentModifications(),
                color: k.CGColor().and_then(|c| { let (n, p) = (objc2_core_graphics::CGColor::number_of_components(Some(&c)), objc2_core_graphics::CGColor::components(Some(&c))); if p.is_null() || n < 2 { return None } let v = std::slice::from_raw_parts(p, n); let (r, g, b) = if n < 4 { (v[0], v[0], v[0]) } else { (v[0], v[1], v[2]) }; let x = |f: f64| (f.clamp(0.0, 1.0) * 255.0).round() as u32; Some(x(r) << 16 | x(g) << 8 | x(b)) }),
            }).collect())
        })
    }
    fn events(&self, k: &str, from: i64, to: i64) -> Result<Vec<Shown>, String> {
        let (_lock, s) = self.open();
        autoreleasepool(|_| unsafe { let k = calendar(&s, k)?; Ok(found(&s, &k, from, to).iter().map(|e| shown(e)).collect()) })
    }
    fn first(&self, k: &str, id: &str) -> Result<Option<Shown>, String> {
        let (_lock, s) = self.open();
        autoreleasepool(|_| unsafe { let k = calendar(&s, k)?; Ok(first_of(&s, &k, id).map(|e| shown(&e))) })
    }
    fn put(&self, k: &str, id: Option<&str>, one: Option<(i64, i64)>, to: Option<&Entry>) -> Result<String, String> {
        let (_lock, s) = self.open();
        autoreleasepool(|_| unsafe {
            let k = calendar(&s, k)?;
            let gone = || -> String { t!("That event is gone").into() };
            let e = match (id, one) {
                (None, _) => { let e = EKEvent::eventWithEventStore(&s); e.setCalendar(Some(&k)); e }
                (Some(id), None) => first_of(&s, &k, id).ok_or_else(gone)?,
                (Some(id), Some((at, now))) => found(&s, &k, now - 2 * DAY * 1000, now + 2 * DAY * 1000).into_iter().find(|e| { let x = shown(e); x.id == id && x.original_start == at }).ok_or_else(gone)?,
            };
            let span = if one.is_some() { EKSpan::ThisEvent } else { EKSpan::FutureEvents };
            match to {
                Some(new) => { let old = id.map(|_| shown(&e).entry.draft); change(&e, old.as_ref(), &new.draft, one.is_some()); s.saveEvent_span_commit_error(&e, span, true) }
                None => s.removeEvent_span_commit_error(&e, span, true),
            }.map_err(|e| { s.reset(); said(&e) })?;
            Ok(if to.is_some() { name(&e) } else { id.unwrap_or_default().into() })
        })
    }
    fn watch(&self, heard: Box<dyn Fn() + Send + Sync>) {
        let (_lock, s) = self.open();
        let b = RcBlock::new(move |_: NonNull<NSNotification>| heard());
        // SAFETY: watched for as long as the app runs, so the token is given up on purpose.
        unsafe { std::mem::forget(NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(Some(EKEventStoreChangedNotification), Some(&s), None, &b)) }
    }
}
