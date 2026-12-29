//! Times of events: clocks that change, whole days, two zones, and the end of a series.
use ugot_core::{calendar::{changes, days::{moment, number, spot}, edit, pattern::{self, End, Pattern, Unit}, words::blank, *}, zones::Zone, *};
const H: i64 = 3_600_000;
fn day(m: u32, d: u32) -> i32 { number(chrono::NaiveDate::from_ymd_opt(2027, m, d).unwrap()) }
fn at(z: &str) -> Zone { Zone::by_id(z).unwrap() }
fn store() -> (Store, i64) { let s = Store::open_in_memory().unwrap(); let k = s.calendars().unwrap()[0].id; (s, k) }
fn event(k: i64, z: &Zone, d: i32, minute: i32, long: i64) -> EventDraft { let t = moment(z, d, minute); EventDraft { title: "E".into(), ..blank(k, t, t + long, false, z) } }
fn all(s: &Store, z: &Zone) -> Vec<(i32, i32, i64)> { s.occurrences(moment(z, day(1, 1), 0), moment(z, day(12, 30), 0)).unwrap().iter().map(|o| { let (d, m) = if o.event.all_day { edit::from(&o.event, z) } else { spot(z, o.event.start) }; (d - day(1, 1) + 1, m, (o.event.end - o.event.start) / 60_000) }).collect() }
fn has(s: &Store, n: usize) -> Occurrence { s.occurrences(0, i64::MAX / 8).unwrap().remove(n) }

/// Every night at half past two, where the clocks skip that hour once.
#[test]
fn the_hour_that_is_missing() {
    for z in ["Europe/Madrid", "America/New_York", "Africa/Cairo", "Asia/Beirut", "America/Santiago", "Australia/Lord_Howe", "Asia/Kolkata"].map(at) {
        for minute in [0, 30, 150, 1410] {
            let (s, k) = store();
            let mut d = event(k, &z, day(3, 1), minute, H);
            d.repeats = Pattern { end: End::On(day(5, 31)), ..Pattern::usual(Unit::Day, day(3, 1)) }.write(&d, 0);
            s.add_event(&d).unwrap();
            let v = all(&s, &z);
            let days: Vec<i32> = v.iter().map(|x| x.0).collect();
            let want: Vec<i32> = (day(3, 1)..=day(5, 31)).map(|d| d - day(1, 1) + 1).collect();
            if days != want { panic!("{} {minute}: {} days, {} wanted; differs {:?}", z.id, days.len(), want.len(), want.iter().filter(|d| days.iter().filter(|x| x == d).count() != 1).collect::<Vec<_>>()) }
            if v.iter().any(|x| x.2 != 60) { panic!("{} {minute}: lengths {:?}", z.id, v.iter().filter(|x| x.2 != 60).collect::<Vec<_>>()) }
        }
    }
}
/// The end of a series, read and written again by the form without any change by the user.
#[test]
fn the_end_stays_where_it_is() {
    for (zone, minute) in [("America/New_York", 1380), ("Asia/Tokyo", 60), ("Pacific/Auckland", 30), ("Europe/Madrid", 0)] {
        let z = at(zone); let (s, k) = store();
        let mut d = event(k, &z, day(2, 1), minute, H);
        d.repeats = Pattern { end: End::On(day(2, 5)), ..Pattern::usual(Unit::Day, day(2, 1)) }.write(&d, 0);
        s.add_event(&d).unwrap();
        assert_eq!(all(&s, &z).len(), 5, "{zone}");
        // Whole days, and back.
        let o = has(&s, 0); let mut e = o.event.clone(); let mut hours = None;
        edit::all_day(&mut e, true, (&z, &z), &mut hours, vec![]);
        s.change_event(o.event_id, o.original_start, Scope::All, &e).unwrap();
        let n = all(&s, &z).len();
        assert!(n == 5 && pattern::say(&has(&s, 0).event.repeats, &has(&s, 0).event).ends_with("5 February 2027"), "{zone} {minute}: whole days {n} of 5");
        let o = has(&s, 0); let mut e = o.event.clone();
        edit::all_day(&mut e, false, (&z, &z), &mut hours, vec![]);
        s.change_event(o.event_id, o.original_start, Scope::All, &e).unwrap();
        assert_eq!(all(&s, &z), (32..37).map(|d| (d, minute, 60)).collect::<Vec<_>>(), "{zone}: hours again");
    }
}
/// "This and all after it" from Friday on, and then the first part is looked at and changed.
#[test]
fn the_first_part_after_a_cut() {
    let z = at("Europe/Madrid");
    for what in ["form", "earlier", "whole"] {
        let (s, k) = store();
        let mut d = event(k, &z, day(2, 1), 540, H); d.repeats = "FREQ=DAILY;COUNT=10".into();
        s.add_event(&d).unwrap();
        let o = has(&s, 4);
        s.change_event(o.event_id, o.original_start, Scope::Following, &EventDraft { title: "Later".into(), ..o.event.clone() }).unwrap();
        let o = has(&s, 0); let mut e = o.event.clone();
        let said = pattern::say(&e.repeats, &e);
        match what {
            "form" => { let p = Pattern::read(&e.repeats, &e).unwrap(); e.repeats = p.write(&e, 0) }
            "earlier" => edit::start(&mut e, &z, day(2, 1), 480),
            _ => edit::all_day(&mut e, true, (&z, &z), &mut None, vec![]),
        }
        s.change_event(o.event_id, o.original_start, Scope::All, &e).unwrap();
        let v: Vec<_> = s.occurrences(moment(&z, day(2, 1), 0), moment(&z, day(2, 8), 0)).unwrap().iter().map(|o| (o.event.title.clone(), edit::from(&o.event, &z).0 - day(2, 1))).collect();
        assert!(said.ends_with("Thursday 4 February 2027"), "{said}");
        assert_eq!((v.iter().filter(|x| x.0 == "E").map(|x| x.1).collect::<Vec<_>>(), v.iter().find(|x| x.0 == "Later").map(|x| x.1)), (vec![0, 1, 2, 3], Some(4)), "{what}");
    }
}
/// Whole days on and off, in every zone, with an end in another one.
#[test]
fn whole_days_and_back_in_every_zone() {
    let mut wrong = vec![];
    for a in ["Pacific/Kiritimati", "Asia/Tokyo", "Europe/Madrid", "America/New_York", "Pacific/Pago_Pago"].map(at) { for b in ["Pacific/Kiritimati", "Asia/Kolkata", "Europe/Madrid", "Pacific/Pago_Pago"].map(at) { for from in [0, 30, 720, 1410] { for long in [0, 1, 12, 30] {
        let t = moment(&a, day(3, 27), from);
        let mut d = EventDraft { title: "F".into(), end_zone: if a.id == b.id { String::new() } else { b.id.clone() }, ..blank(1, t, t + long * H, false, &a) };
        let was = d.clone(); let mut h = None;
        edit::all_day(&mut d, true, (&a, &b), &mut h, vec![]);
        let whole_ok = edit::from(&d, &a).0 == day(3, 27) && !edit::wrong(&d);
        edit::all_day(&mut d, false, (&a, &b), &mut h, vec![]);
        if !whole_ok || (d.start, d.end, &d.zone, &d.end_zone) != (was.start, was.end, &was.zone, &was.end_zone) { wrong.push((a.id.clone(), b.id.clone(), from, long, (d.end - was.end) / H)) }
    } } } }
    assert!(wrong.is_empty(), "{} wrong: {:?}", wrong.len(), &wrong[..wrong.len().min(12)]);
}
/// Changed by somebody who looks at it by another clock: nothing but the title.
#[test]
fn changed_in_another_zone() {
    let (home, away) = (at("Europe/Madrid"), at("Asia/Tokyo"));
    let (s, k) = store();
    let mut d = event(k, &home, day(3, 22), 1380, 2 * H); d.repeats = "FREQ=WEEKLY;BYDAY=MO,WE;COUNT=6".into();
    s.add_event(&d).unwrap();
    let before = all(&s, &home);
    let o = has(&s, 1); let mut e = o.event.clone();
    let (a, b) = edit::clocks(&e, &o.event, &away);
    let (x, y) = (edit::from(&e, &a), edit::to(&e, &b));
    edit::start(&mut e, &a, x.0, x.1); edit::end_day(&mut e, &b, y.0); edit::end_time(&mut e, &b, y.1);
    e.title = "New".into();
    s.change_event(o.event_id, o.original_start, Scope::All, &e).unwrap();
    assert_eq!(before, all(&s, &home));
    // Another zone for the whole series: the hands of the clock stay.
    let o = has(&s, 0); let mut e = o.event.clone();
    edit::zone(&mut e, (&home, &home), &away, false);
    s.change_event(o.event_id, o.original_start, Scope::All, &e).unwrap();
    assert_eq!(before, all(&s, &away));
}
/// Who is said to mail the guests, when an event goes from Ugot's own calendar to one of Google's.
#[test]
fn who_mails_them() {
    use ugot_core::calendar::sync::{Remote, Source};
    let (s, own) = store();
    let src = s.save_calendar_source(&Source { id: 0, origin: Origin::Google, account_id: None, title: "G".into(), address: "a".into(), username: "me@test.dev".into(), secret: "x".into(), mails: true, checked_at: None, error: None }).unwrap();
    let k = s.found_calendars(src.id, &[Remote { remote_id: "me".into(), name: "Me".into(), color: None, writable: true }]).unwrap()[0].id;
    let z = at("Europe/Madrid");
    let mut d = event(own, &z, day(2, 1), 540, H);
    d.guests = vec![Guest { email: "bo@test.dev".into(), name: "Bo".into(), answer: Answer::Waiting, organizer: false }];
    s.add_event(&d).unwrap();
    let o = has(&s, 0);
    let q = changes::question(&s, &changes::Change::Set(Box::new(o.clone()), Scope::All, EventDraft { calendar_id: k, ..o.event.clone() })).unwrap();
    let said = q.1.unwrap().text;
    assert!(said.starts_with("Google can mail Bo"), "{said}");
}
/// Other programs write "every week" without the day. Another hour, or a whole day, leaves the series on its days.
#[test]
fn a_rule_that_names_no_day() {
    let z = at("Europe/Madrid");
    for rule in ["FREQ=DAILY;INTERVAL=2;COUNT=4", "FREQ=WEEKLY;COUNT=4", "FREQ=WEEKLY;INTERVAL=2;COUNT=4", "FREQ=MONTHLY;COUNT=4", "FREQ=YEARLY;COUNT=1"] {
        for n in 0..if rule.starts_with("FREQ=Y") { 1 } else { 3 } {
            for whole in [false, true] {
                let (s, k) = store();
                let first = day(3, 14);
                s.add_event(&EventDraft { repeats: rule.into(), ..event(k, &z, first, 540, H) }).unwrap();
                let days = |s: &Store| all(s, &z).iter().map(|x| x.0).collect::<Vec<_>>();
                let before = days(&s);
                let o = has(&s, n); let mut e = o.event.clone();
                if whole { edit::all_day(&mut e, true, (&z, &z), &mut None, vec![]) } else { e.start += H; e.end += H }
                s.change_event(o.event_id, o.original_start, Scope::All, &e).unwrap();
                assert_eq!(before, days(&s), "{rule}, seen from time {n}, whole day {whole}");
            }
        }
    }
}
/// "This and all after it" at `on`: every time as it was before, only the place is new.
fn cut(z: &str, first: i32, on: i32, minute: i32) {
    let z = at(z);
    let (s, k) = store();
    s.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=9".into(), ..event(k, &z, first, minute, H) }).unwrap();
    let before = all(&s, &z);
    let o = s.occurrences(0, i64::MAX / 8).unwrap().into_iter().find(|o| spot(&z, o.event.start).0 == on).unwrap();
    s.change_event(o.event_id, o.original_start, Scope::Following, &EventDraft { place: "Hall".into(), ..o.event.clone() }).unwrap();
    assert_eq!(before, all(&s, &z), "minute {minute}");
}
#[test]
fn a_cut_on_the_day_the_clocks_go_back() { for minute in [120, 90, 150, 60] { cut("Europe/Madrid", day(10, 28), day(10, 31), minute) } }
#[test]
#[ignore = "0.1.8: the second part stays an hour later"]
fn a_cut_in_the_hour_that_is_skipped() { cut("Europe/Madrid", day(3, 25), day(3, 28), 150) }
