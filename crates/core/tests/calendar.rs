//! Calendars, with made-up events only.
use ugot_core::{calendar::*, *};

const H: i64 = 3_600_000;
const D: i64 = 24 * H;
/// Monday, 5 January 2026, midnight UTC.
const MON: i64 = 1_767_571_200_000;

fn store() -> Store { Store::open_in_memory().unwrap() }
fn with_account() -> Store {
    let (s, e) = (store(), Endpoint::new("h", 1, Security::Tls));
    s.save_account(NewAccount { email: "me@test.dev".into(), name: "Me".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e, "me") }).unwrap();
    s
}
fn home(s: &Store) -> i64 { s.calendars().unwrap()[0].id }
fn draft(s: &Store, title: &str, start: i64, hours: i64) -> EventDraft {
    EventDraft { calendar_id: home(s), title: title.into(), start, end: start + hours * H, all_day: false, zone: "Europe/Berlin".into(), place: String::new(), notes: String::new(), repeats: String::new(), guests: vec![], alerts: vec![], free: false, ..Default::default() }
}
fn week(s: &Store, n: i64) -> Vec<(String, i64)> { s.occurrences(MON + 7 * n * D, MON + 7 * (n + 1) * D).unwrap().into_iter().map(|o| (o.event.title, o.event.start - MON - 7 * n * D)).collect() }
fn guest(email: &str) -> Guest { Guest { email: email.into(), name: String::new(), answer: Answer::Waiting, organizer: false } }

#[test]
fn an_event_is_added_changed_found_removed_and_everything_can_be_undone() {
    let s = store();
    let id = s.add_event(&draft(&s, "Dentist", MON + 9 * H, 1)).unwrap();
    assert_eq!(week(&s, 0), [("Dentist".to_string(), 9 * H)]);
    let o = s.occurrences(MON, MON + D).unwrap().remove(0);
    assert!(!o.pending && !o.cancelled && o.answer.is_none() && o.event_id == id);
    let u = s.change_event(id, o.original_start, Scope::All, &EventDraft { title: "Doctor".into(), start: MON + 11 * H, end: MON + 12 * H, place: "https://meet.google.com/abc-defg-hij".into(), ..o.event }).unwrap();
    let o = s.occurrences(MON, MON + D).unwrap().remove(0);
    assert!((o.event.title.as_str(), o.event.start, o.join.is_some()) == ("Doctor", MON + 11 * H, true));
    s.undo_event(u).unwrap();
    assert_eq!(week(&s, 0), [("Dentist".to_string(), 9 * H)]);
    let u = s.remove_event(id, MON + 9 * H, Scope::This).unwrap();
    assert!(week(&s, 0).is_empty());
    s.undo_event(u).unwrap();
    assert_eq!(week(&s, 0).len(), 1);
    assert!(s.find_events("dent", 5).unwrap().len() == 1 && s.find_events("xyz", 5).unwrap().is_empty() && s.find_events(" ", 5).unwrap().is_empty());
    s.show_calendar(home(&s), false).unwrap();
    assert!(week(&s, 0).is_empty() && s.find_events("dent", 5).unwrap().is_empty());
}

#[test]
fn edges_of_a_time_and_whole_days() {
    let s = store();
    s.add_event(&draft(&s, "ends", MON - H, 1)).unwrap();
    s.add_event(&draft(&s, "over", MON - H, 2)).unwrap();
    s.add_event(&draft(&s, "moment", MON, 0)).unwrap();
    s.add_event(&draft(&s, "next", MON + 7 * D, 1)).unwrap();
    s.add_event(&EventDraft { all_day: true, end: MON + 3 * D, ..draft(&s, "days", MON + 2 * D + 5 * H, 0) }).unwrap();
    assert_eq!(week(&s, 0), [("over".into(), -H), ("moment".into(), 0), ("days".into(), 2 * D)]);
    let o = s.occurrences(MON + 2 * D, MON + 3 * D).unwrap().remove(0);
    assert_eq!(o.event.end - o.event.start, D);
    for bad in [EventDraft { end: MON - 1, ..draft(&s, "x", MON, 1) }, EventDraft { zone: "Mars/One".into(), ..draft(&s, "x", MON, 1) }, EventDraft { repeats: "FREQ=OFTEN".into(), ..draft(&s, "x", MON, 1) }, EventDraft { guests: vec![guest("no one")], ..draft(&s, "x", MON, 1) }, EventDraft { calendar_id: 99, ..draft(&s, "x", MON, 1) }, draft(&s, "x", i64::MAX - 2 * H, 1), draft(&s, "x", i64::MIN, 1)] {
        assert!(matches!(s.add_event(&bad), Err(Error::Invalid(_))), "{bad:?}");
    }
}

fn weekly(s: &Store) -> i64 { s.add_event(&EventDraft { repeats: "FREQ=WEEKLY;BYDAY=MO".into(), ..draft(s, "Team", MON + 8 * H, 1) }).unwrap() }
fn at(s: &Store, n: i64) -> Occurrence { s.occurrences(MON + 7 * n * D, MON + 7 * (n + 1) * D).unwrap().remove(0) }

#[test]
fn nine_stays_nine_when_the_clocks_change() {
    let s = store();
    weekly(&s);
    assert_eq!(week(&s, 1), [("Team".into(), 8 * H)]);
    assert_eq!(week(&s, 20), [("Team".into(), 7 * H)]);
}
#[test]
fn only_this_one() {
    let s = store();
    let id = weekly(&s);
    let o = at(&s, 2);
    let u = s.change_event(id, o.original_start, Scope::This, &EventDraft { title: "Late".into(), start: o.event.start + D, end: o.event.end + D, ..o.event.clone() }).unwrap();
    assert_eq!((week(&s, 1), week(&s, 2)), (vec![("Team".into(), 8 * H)], vec![("Late".into(), D + 8 * H)]));
    let late = at(&s, 2);
    assert_eq!(late.original_start, o.original_start);
    // Again, and into another week.
    s.change_event(id, late.original_start, Scope::This, &EventDraft { start: MON + 35 * D, end: MON + 35 * D + H, ..late.event }).unwrap();
    assert!(week(&s, 2).is_empty() && week(&s, 5).len() == 2);
    s.remove_event(id, o.original_start, Scope::This).unwrap();
    assert!(week(&s, 2).is_empty() && week(&s, 5).len() == 1);
    s.undo_event(u).unwrap();
    assert_eq!(week(&s, 2), [("Team".into(), 8 * H)]);
    assert!(s.change_event(id, MON + 1, Scope::This, &o.event).is_err());
}
#[test]
fn this_and_all_that_follow() {
    let s = store();
    let id = weekly(&s);
    s.remove_event(id, at(&s, 6).original_start, Scope::This).unwrap();
    let o = at(&s, 3);
    let u = s.change_event(id, o.original_start, Scope::Following, &EventDraft { title: "New".into(), start: o.event.start + D + H, end: o.event.end + D + H, ..o.event }).unwrap();
    assert_eq!((week(&s, 2), week(&s, 3), week(&s, 4)), (vec![("Team".into(), 8 * H)], vec![("New".into(), D + 9 * H)], vec![("New".into(), D + 9 * H)]));
    assert!(week(&s, 6).is_empty() && week(&s, 7).len() == 1);
    s.undo_event(u).unwrap();
    assert!(week(&s, 6).is_empty() && week(&s, 7) == [("Team".into(), 8 * H)]);
    let u = s.remove_event(id, at(&s, 3).original_start, Scope::Following).unwrap();
    assert!(week(&s, 2).len() == 1 && week(&s, 3).is_empty() && week(&s, 50).is_empty());
    s.undo_event(u).unwrap();
    assert_eq!(week(&s, 50).len(), 1);
    // From the first one on is all of them.
    s.remove_event(id, MON + 8 * H, Scope::Following).unwrap();
    assert!((0..60).all(|n| week(&s, n).is_empty()));
}
#[test]
fn a_counted_series_keeps_its_number() {
    let s = store();
    let id = s.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=10".into(), ..draft(&s, "Ten", MON + 8 * H, 1) }).unwrap();
    let all = || s.occurrences(MON, MON + 90 * D).unwrap();
    let o = all().remove(4);
    s.change_event(id, o.original_start, Scope::Following, &EventDraft { title: "Rest".into(), ..o.event }).unwrap();
    let v = all();
    assert_eq!((v.len(), v.iter().filter(|o| o.event.title == "Rest").count()), (10, 6));
}
#[test]
fn all_of_them_move_with_what_was_changed_before() {
    let s = store();
    let id = weekly(&s);
    let o = at(&s, 2);
    s.change_event(id, o.original_start, Scope::This, &EventDraft { title: "Special".into(), ..o.event }).unwrap();
    s.remove_event(id, at(&s, 4).original_start, Scope::This).unwrap();
    // From the third Monday to Wednesday, an hour later, called otherwise.
    let o = at(&s, 1);
    let u = s.change_event(id, o.original_start, Scope::All, &EventDraft { title: "Group".into(), start: o.event.start + 2 * D + H, end: o.event.end + 2 * D + 2 * H, ..o.event }).unwrap();
    for (n, name) in [(0, Some("Group")), (1, Some("Group")), (2, Some("Special")), (3, Some("Group")), (4, None), (5, Some("Group"))] { assert_eq!(week(&s, n), name.map(|t| (t.to_string(), 2 * D + 9 * H)).into_iter().collect::<Vec<_>>(), "{n}") }
    assert_eq!(at(&s, 0).event.repeats, "FREQ=WEEKLY;BYDAY=WE");
    s.undo_event(u).unwrap();
    assert_eq!((week(&s, 2), week(&s, 4)), (vec![("Special".into(), 8 * H)], vec![]));
    // No longer again and again.
    let o = at(&s, 3);
    s.change_event(id, o.original_start, Scope::All, &EventDraft { repeats: String::new(), ..o.event }).unwrap();
    assert_eq!((0..10).map(|n| week(&s, n).len()).sum::<usize>(), 1);
    assert_eq!(week(&s, 3).len(), 1);
}
#[test]
fn to_another_calendar() {
    let s = store();
    let (id, k) = (weekly(&s), s.add_calendar("Club").unwrap());
    let o = at(&s, 1);
    let u = s.change_event(id, o.original_start, Scope::This, &EventDraft { calendar_id: k, ..o.event.clone() }).unwrap();
    let now = at(&s, 1);
    assert!(now.event.calendar_id == k && now.event_id != id && now.event.repeats.is_empty() && week(&s, 1).len() == 1);
    s.undo_event(u).unwrap();
    assert!(at(&s, 1).event_id == id && week(&s, 1).len() == 1);
    s.change_event(id, o.original_start, Scope::All, &EventDraft { calendar_id: k, ..o.event }).unwrap();
    assert!((0..5).all(|n| week(&s, n).len() == 1 && at(&s, n).event.calendar_id == k));
    s.change_calendar(k, "Choir", 0x112233).unwrap();
    let c = s.calendars().unwrap();
    assert_eq!((c.len(), c[1].name.as_str(), c[1].color), (2, "Choir", 0x112233));
    s.delete_calendar(k).unwrap();
    assert!(week(&s, 0).is_empty() && s.delete_calendar(home(&s)).is_err());
}

#[test]
fn guests_and_who_mails_them() {
    let s = with_account();
    let id = s.add_event(&EventDraft { guests: vec![guest("Ann@Test.dev"), guest("ann@test.dev"), guest("bo@test.dev")], ..draft(&s, "Lunch", MON, 1) }).unwrap();
    let o = s.occurrences(MON, MON + D).unwrap().remove(0);
    assert!(o.event.guests.len() == 3 && o.event.guests[0].organizer && o.event.guests[0].email == "me@test.dev" && o.answer.is_none());
    assert_eq!(s.guests_ready(id).unwrap().iter().map(|g| g.email.as_str()).collect::<Vec<_>>(), ["ann@test.dev", "bo@test.dev"]);
    // Ugot's own calendar has no service that could.
    assert_eq!(s.guest_mail(home(&s), Some(id)).unwrap(), GuestMail::Ugot);
    assert!(s.add_event_and_tell(&draft(&s, "x", MON, 1)).is_err() && s.change_event_and_tell(id, MON, Scope::All, &o.event).is_err() && s.remove_event_and_tell(id, MON, Scope::All).is_err());
    assert_eq!(week(&s, 0).len(), 1);
}

#[test]
fn alerts_come_once_and_not_for_what_is_over() {
    let s = store();
    let now = now_ms() / 60_000 * 60_000;
    let id = s.add_event(&EventDraft { alerts: vec![10, 30], ..draft(&s, "Call", now + 60 * 60_000, 1) }).unwrap();
    s.add_event(&EventDraft { alerts: vec![10], ..draft(&s, "Old", now - 20 * H, 1) }).unwrap();
    assert!(s.due_alerts(now).unwrap().is_empty());
    let a = s.due_alerts(now + 30 * 60_000).unwrap();
    assert!(a.len() == 1 && (a[0].event_id, a[0].minutes) == (id, 30));
    assert!(s.due_alerts(now + 31 * 60_000).unwrap().is_empty());
    assert_eq!(s.due_alerts(now + 55 * 60_000).unwrap()[0].minutes, 10);
    // After a night without Ugot.
    s.add_event(&EventDraft { alerts: vec![0], ..draft(&s, "Missed", now + 3 * H, 1) }).unwrap();
    assert!(s.due_alerts(now + 20 * H).unwrap().is_empty());
}
/// It is asked for every minute, also by people who have no calendar.
#[test]
fn looking_for_alerts_writes_only_when_there_was_one() {
    let s = store();
    let now = now_ms() / 60_000 * 60_000;
    let kept = |s: &Store| s.setting::<i64>("calendar_alerts").unwrap();
    s.add_event(&draft(&s, "No alert", now + H, 1)).unwrap();
    for n in 0..3 { assert!(s.due_alerts(now + n * 60_000).unwrap().is_empty()) }
    assert_eq!(kept(&s), None);
    s.add_event(&EventDraft { alerts: vec![10], ..draft(&s, "Call", now + H, 1) }).unwrap();
    for n in 3..6 { s.due_alerts(now + n * 60_000).unwrap(); }
    assert_eq!(kept(&s), Some(now + 3 * 60_000));
    // Made too late for its own alert, it is not told of at once.
    s.add_event(&EventDraft { alerts: vec![30], ..draft(&s, "Soon", now + 20 * 60_000, 1) }).unwrap();
    assert!(s.due_alerts(now + 7 * 60_000).unwrap().is_empty());
    assert_eq!((s.due_alerts(now + 51 * 60_000).unwrap().len(), kept(&s)), (1, Some(now + 51 * 60_000)));
}

#[test]
fn planned_mail_is_there_and_a_moment_to_undo_is_not() {
    let s = with_account();
    let account_id = s.accounts().unwrap()[0].id;
    let d = Draft { account_id, to: vec!["ann@test.dev".into()], subject: "Hello".into(), ..Draft::default() };
    s.enqueue(&d, 10_000).unwrap();
    let at = now_ms() / 1000 * 1000 + 5 * D;
    s.schedule(&d, at).unwrap();
    let p = s.planned(now_ms(), now_ms() + 30 * D).unwrap();
    assert!(p.len() == 1 && matches!(&p[0], Planned::Mail { at: t, subject, to, .. } if *t == at && subject == "Hello" && to == &["ann@test.dev"]), "{p:?}");
    assert!(s.planned(at + 1, at + D).unwrap().is_empty());
}

fn file(events: &str) -> String { format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//x//y//EN\r\nX-WR-CALNAME:Work\r\n{events}END:VCALENDAR\r\n") }
const ONE: &str = "BEGIN:VEVENT\r\nUID:a@test.dev\r\nDTSTAMP:20260101T000000Z\r\nDTSTART;TZID=W. Europe Standard Time:20260105T090000\r\nDTEND;TZID=W. Europe Standard Time:20260105T100000\r\nRRULE:FREQ=WEEKLY;COUNT=4\r\nEXDATE;TZID=W. Europe Standard Time:20260112T090000\r\nSUMMARY:Plan\\, build\r\n  and test\r\nDESCRIPTION:one\\ntwo\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:a@test.dev\r\nRECURRENCE-ID;TZID=W. Europe Standard Time:20260119T090000\r\nDTSTART;TZID=W. Europe Standard Time:20260120T110000\r\nDTEND;TZID=W. Europe Standard Time:20260120T120000\r\nSUMMARY:Moved\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:b@test.dev\r\nDTSTART;VALUE=DATE:20260106\r\nSUMMARY:Holiday\r\nEND:VEVENT\r\n";

#[test]
fn a_file_comes_in_once_and_out_the_same() {
    let s = store();
    let i = s.import_ics("", &file(ONE)).unwrap();
    assert_eq!((i.added, i.skipped, i.changed), (2, 0, 0));
    assert_eq!(week(&s, 0), [("Plan, build and test".into(), 8 * H), ("Holiday".into(), D)]);
    assert_eq!((week(&s, 1).len(), week(&s, 2), week(&s, 3).len(), week(&s, 4).len()), (0, vec![("Moved".into(), D + 10 * H)], 1, 0));
    assert_eq!(s.occurrences(MON, MON + D).unwrap()[0].event.alerts, [15]);
    assert_eq!(s.calendars().unwrap()[1].name, "Work");
    let again = s.import_ics("", &file(ONE)).unwrap();
    assert_eq!((again.calendar_id, again.added, again.skipped, again.changed), (i.calendar_id, 0, 2, 0));
    // From another file, too.
    assert_eq!(s.import_ics("Copy", &file(ONE)).unwrap().added, 0);
    // A newer version of the same.
    let newer = file(&ONE.replace("SUMMARY:Holiday", "SEQUENCE:2\r\nSUMMARY:Feast"));
    assert_eq!(s.import_ics("", &newer).unwrap().changed, 1);
    assert_eq!(week(&s, 0)[1].0, "Feast");
    // What the user changed stays.
    let o = s.find_events("feast", 1).unwrap().remove(0);
    s.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { title: "Mine".into(), ..o.event }).unwrap();
    assert_eq!(s.import_ics("", &newer.replace("SEQUENCE:2", "SEQUENCE:9")).unwrap().changed, 0);
    let out = s.export_ics(i.calendar_id).unwrap();
    assert!(out.lines().all(|l| l.len() <= 75) && out.contains("BEGIN:VTIMEZONE") && out.contains("\r\n"));
    let other = store();
    assert_eq!(other.import_ics("x", &out).unwrap().added, 2);
    let all = |s: &Store| s.occurrences(MON, MON + 60 * D).unwrap().into_iter().map(|o| (o.event.title, o.event.start, o.event.end, o.event.alerts, o.event.notes)).collect::<Vec<_>>();
    assert_eq!(all(&s), all(&other));
}

#[test]
fn files_from_strangers_do_no_harm() {
    let s = store();
    let whole = file(ONE);
    // Cut anywhere, with a byte changed anywhere.
    for i in (0..whole.len()).filter(|i| whole.is_char_boundary(*i)) { let _ = s.import_ics("cut", &whole[..i]); }
    for (i, c) in whole.char_indices() { for x in [":", ";", "\"", "\n", "9", "é", "\0"] { let _ = ugot_core::calendar::ics::read(&format!("{}{x}{}", &whole[..i], &whole[i + c.len_utf8()..]), "UTC"); } }
    for bad in ["", "\0\0\0", "<html>", "BEGIN:VCALENDAR", "END:VCALENDAR", "BEGIN:VEVENT\nEND:VCALENDAR", &"BEGIN:VEVENT\n".repeat(100_000), &"BEGIN:VCALENDAR\n".repeat(50_000), &format!("BEGIN:VCALENDAR\nX:{}\nEND:VCALENDAR", "a".repeat(5_000_000)), &file(&format!("BEGIN:VEVENT\nUID:q\nDTSTART:{}\nEND:VEVENT\n", "9".repeat(5000)))] { let _ = s.import_ics("bad", bad); }
    let t = std::time::Instant::now();
    for rule in ["FREQ=SECONDLY", "FREQ=DAILY;BYMONTH=2;BYMONTHDAY=30", "FREQ=YEARLY;INTERVAL=999999999", "FREQ=DAILY;COUNT=999999999999", "FREQ=YEARLY;BYDAY=9999MO"] {
        let e = format!("BEGIN:VEVENT\nUID:{rule}\nDTSTART:19000101T000000Z\nDTEND:19000101T010000Z\nRRULE:{rule}\nSUMMARY:h\nEND:VEVENT\n");
        let _ = s.import_ics("rules", &file(&e));
        s.occurrences(MON, MON + 7 * D).unwrap();
    }
    assert!(t.elapsed().as_secs() < 5, "{:?}", t.elapsed());
}

/// Twenty thousand events, a tenth of them repeating. The time is only printed, because the machine may be busy.
#[test]
fn a_week_out_of_very_many() {
    let s = store();
    let mut f = String::new();
    for i in 0..20_000i64 {
        let day = ugot_core::calendar::zones::date(20_000 + (i * 7) % 2000);
        let rule = if i % 10 == 0 { ["RRULE:FREQ=WEEKLY\n", "RRULE:FREQ=MONTHLY;BYDAY=2TU\n", "RRULE:FREQ=DAILY;COUNT=30\n", "RRULE:FREQ=YEARLY\n"][(i / 10 % 4) as usize] } else { "" };
        f += &format!("BEGIN:VEVENT\nUID:e{i}\nDTSTART;TZID=Europe/Berlin:{:04}{:02}{:02}T{:02}0000\nDURATION:PT1H\n{rule}SUMMARY:Event {i}\nDESCRIPTION:Some words about it\nEND:VEVENT\n", day.0, day.1, day.2, 8 + i % 10);
    }
    let t = std::time::Instant::now();
    assert_eq!(s.import_ics("many", &file(&f)).unwrap().added, 20_000);
    eprintln!("import of 20,000: {:?}", t.elapsed());
    let mut times: Vec<_> = (0..60).map(|n| { let t = std::time::Instant::now(); let v = s.occurrences(MON + 7 * n * D, MON + 7 * (n + 1) * D).unwrap(); (t.elapsed(), v.len()) }).collect();
    times.sort();
    eprintln!("a week: median {:?}, slowest {:?}; {} times in it", times[30].0, times[59].0, times[30].1);
    let t = std::time::Instant::now();
    assert!(!s.find_events("event 777", 20).unwrap().is_empty());
    eprintln!("finding: {:?}", t.elapsed());
}

#[test]
fn a_file_for_somebody_else_says_only_what_was_chosen() {
    let s = store();
    let ev = |uid: &str, title: &str, day: i64, more: &str| format!("BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:{}Z\r\nDTEND:{}Z\r\nSUMMARY:{title}\r\n{more}END:VEVENT\r\n", ugot_core::calendar::repeats::write_time((MON + day * D) / 1000 + 9 * 3600), ugot_core::calendar::repeats::write_time((MON + day * D) / 1000 + 10 * 3600));
    let text = ev("a", "Dinner", 0, "LOCATION:Main St\r\nDESCRIPTION:the door code is 12\r\nORGANIZER:mailto:me@test.dev\r\nATTENDEE:mailto:ann@test.dev\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n")
        + &ev("b", "Doctor", 1, "CLASS:PRIVATE\r\nLOCATION:Clinic\r\nCOLOR:tomato\r\n") + &ev("c", "Run", 0, "RRULE:FREQ=DAILY\r\n") + &ev("d", "Call", 2, "LOCATION:https://zoom.us/j/123456789?pwd=abc\r\n") + &ev("e", "Off", 2, "STATUS:CANCELLED\r\n");
    let k = s.import_ics("Home / me", &file(&text)).unwrap().calendar_id;
    let get = |o: Export| { let x = s.export_calendar(k, &o).unwrap(); (x.ics.replace("\r\n ", ""), x.events, x.hidden, x.filename) };
    let (t, events, hidden, name) = get(Export::default());
    assert_eq!((events, hidden, name.as_str()), (4, 1, "Home   me.ics"));
    for no in ["door code", "ann@", "me@test.dev", "VALARM", "Doctor", "Clinic", "zoom.us", "Off", "METHOD", "COLOR", "CLASS"] { assert!(!t.contains(no), "{no}: {t}") }
    for yes in ["Dinner", "Main St", "SUMMARY:Busy", "RRULE:FREQ=DAILY", "Call"] { assert!(t.contains(yes), "{yes}: {t}") }
    let (t, _, hidden, _) = get(Export { alerts: true, notes: true, guests: true, private: true, ..Export::default() });
    for yes in ["door code", "ann@", "VALARM", "Doctor", "Clinic", "zoom.us", "CLASS:PRIVATE"] { assert!(t.contains(yes), "{yes}") }
    assert_eq!(hidden, 0);
    let (t, _, _, _) = get(Export { only_busy: true, alerts: true, notes: true, guests: true, private: true, range: None });
    assert_eq!(t.matches("SUMMARY:Busy").count(), 4);
    for no in ["Dinner", "Main St", "door", "ann@", "VALARM", "Run"] { assert!(!t.contains(no), "{no}") }
    // Two days of something that never ends, and nothing about the rest.
    let (t, events, _, _) = get(Export { range: Some((MON, MON + 2 * D)), ..Export::default() });
    assert!(events == 4 && t.matches("SUMMARY:Run").count() == 2 && !t.contains("RRULE") && !t.contains("Call"), "{t}");
    let other = store();
    assert_eq!(other.import_ics("x", &t).unwrap().added, 4);
    assert!(s.export_calendar(k, &Export { range: Some((MON, MON)), ..Export::default() }).is_err() && s.export_calendar(999, &Export::default()).is_err());
    let m = s.mail_calendar(k, &Export::default(), 7).unwrap();
    assert!(m.id == 0 && m.to.is_empty() && m.account_id == 7 && m.attachments.len() == 1 && s.outbox().unwrap().is_empty());
}
