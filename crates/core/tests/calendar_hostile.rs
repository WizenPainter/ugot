//! Calendar files that were made to stop Ugot, and hosts that are hard to read. From the review of 0.1.6; everything is made up.
#![allow(dead_code)]
use ugot_core::{calendar::*, *};
use std::time::{Duration, Instant};

const H: i64 = 3_600_000;
const D: i64 = 24 * H;
const MON: i64 = 1_767_571_200_000;
struct Person { s: Store, a: i64, mail: &'static str, n: std::cell::Cell<i64> }
fn person(mail: &'static str) -> Person {
    let s = Store::open_in_memory().unwrap();
    let e = Endpoint::new("h", 1, Security::Tls);
    let a = s.save_account(NewAccount { email: mail.into(), name: mail[..2].into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e, "me") }).unwrap().id;
    s.add_folder(a, "INBOX", Role::Inbox).unwrap();
    Person { s, a, mail, n: 0.into() }
}
impl Person {
    fn gets_text(&self, from: &str, text: &str) -> i64 {
        self.n.set(self.n.get() + 1);
        let n = self.n.get();
        let me = Address::new("", self.mail);
        self.s.ingest(&IncomingMessage { account_id: self.a, folder_id: self.s.folders(self.a).unwrap()[0].id, uid: n as u32, role: Role::Inbox, seen: true, flagged: false, message_id: format!("<{n}@{from}>"), references: vec![], subject: "x".into(), from: Address::new("", from), reply_to: vec![], to: vec![me], cc: vec![], bcc: vec![],
            date: MON + n, text: String::new(), html: String::new(), attachments: vec![], category: None, unsubscribe: None, list_id: false, bulk: false, extra: Extra { invitation: Some(text.into()), ..Extra::default() } }).unwrap().unwrap()
    }
    fn gets(&self, from: &Person, d: &Draft) -> i64 { assert!(d.to.iter().any(|t| t == self.mail) && d.account_id == from.a); self.gets_text(from.mail, &text(d)) }
    fn sees(&self, m: i64) -> Invitation { self.s.invitation(m).unwrap().unwrap() }
    fn week(&self) -> Vec<(String, i64)> { self.s.occurrences(MON, MON + 7 * D).unwrap().into_iter().filter(|o| !o.cancelled).map(|o| (o.event.title, o.event.start - MON)).collect() }
    fn first(&self) -> Occurrence { self.s.occurrences(MON, MON + 7 * D).unwrap().remove(0) }
    fn plans(&self, title: &str, repeats: &str, guests: &[&str]) -> i64 {
        self.s.add_event(&EventDraft { calendar_id: self.s.calendars().unwrap()[0].id, title: title.into(), start: MON + 9 * H, end: MON + 10 * H, all_day: false, zone: "Europe/Berlin".into(), place: "Main St".into(), notes: "secret plan".into(), repeats: repeats.into(), guests: guests.iter().map(|g| Guest { email: g.to_string(), name: String::new(), answer: Answer::Waiting, organizer: false }).collect(), alerts: vec![30], free: false, ..Default::default() }).unwrap()
    }
    fn answer_of(&self, who: &str) -> Vec<Answer> { self.s.occurrences(MON, MON + 7 * D).unwrap().iter().map(|o| o.event.guests.iter().find(|g| g.email == who).unwrap().answer).collect() }
}
fn text(d: &Draft) -> String { String::from_utf8(d.attachments[0].data.clone()).unwrap() }

fn file(events: &str) -> String { format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//x//y//EN\r\n{events}END:VCALENDAR\r\n") }
/// 400 different "nth weekday of the year".
fn heavy() -> String { (1..=53).flat_map(|n| ["MO", "TU", "WE", "TH", "FR", "SA", "SU"].map(|d| format!("{n}{d}"))).chain((1..=4).flat_map(|n| ["MO", "TU", "WE", "TH", "FR", "SA", "SU"].map(|d| format!("-{n}{d}")))).take(395).collect::<Vec<_>>().join(",") }

/// Opens a conversation with a mail of less than 1 MB, as the app does, while the window asks for its list.
#[test]
fn a_mail_with_odd_zones_does_not_stop_the_window() {
    let me = person("me@test.dev");
    // One zone with 50 rules of its own, which fit no zone there is, and an EXDATE for each.
    let zones: usize = std::env::var("RW_ZONES").ok().and_then(|n| n.parse().ok()).unwrap_or(100);
    let mut t = String::from("METHOD:REQUEST\r\n");
    for z in 0..zones {
        t += &format!("BEGIN:VTIMEZONE\r\nTZID:z{z}\r\n");
        for r in 0..50 { t += &format!("BEGIN:STANDARD\r\nDTSTART:19700101T{:02}{:02}00\r\nTZOFFSETFROM:+0113\r\nTZOFFSETTO:+0113\r\nRRULE:FREQ=DAILY\r\nEND:STANDARD\r\n", r % 24, r) }
        t += "END:VTIMEZONE\r\n";
    }
    t += "BEGIN:VEVENT\r\nUID:h@x\r\nDTSTART:20260105T090000Z\r\nDTEND:20260105T100000Z\r\nSUMMARY:h\r\nORGANIZER:mailto:eve@test.dev\r\nATTENDEE:mailto:me@test.dev\r\n";
    for z in 0..zones { t += &format!("EXDATE;TZID=z{z}:20260106T090000\r\n") }
    t += "END:VEVENT\r\n";
    let t = file(&t);
    assert!(is_invitation(&t), "{}", t.len());
    let began = Instant::now();
    let m = me.gets_text("eve@test.dev", &t);
    eprintln!("{} KB, ingest {:?}", t.len() / 1024, began.elapsed());
    let began = Instant::now();
    me.s.invitation(m).unwrap().unwrap();
    let took = began.elapsed();
    eprintln!("opened: {took:?}");
    assert!(took < Duration::from_secs(2), "{took:?}");
}
/// The same, and the other reader of the window's own lane.
#[test]
fn the_window_waits_meanwhile() {
    let dir = std::env::temp_dir().join(format!("rw-{}", std::process::id()));
    let s = Store::open(&dir.join("mail.db"), &[7; 32]).unwrap();
    let e = Endpoint::new("h", 1, Security::Tls);
    let a = s.save_account(NewAccount { email: "me@test.dev".into(), name: "me".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e, "me") }).unwrap().id;
    s.add_folder(a, "INBOX", Role::Inbox).unwrap();
    let me = Person { s: s.clone(), a, mail: "me@test.dev", n: 0.into() };
    let mut t = String::from("METHOD:REQUEST\r\n");
    for z in 0..20 { t += &format!("BEGIN:VTIMEZONE\r\nTZID:z{z}\r\n"); for r in 0..50 { t += &format!("BEGIN:STANDARD\r\nDTSTART:19700101T{:02}{:02}00\r\nTZOFFSETFROM:+0113\r\nTZOFFSETTO:+0113\r\nRRULE:FREQ=DAILY\r\nEND:STANDARD\r\n", r % 24, r) } t += "END:VTIMEZONE\r\n"; }
    t += "BEGIN:VEVENT\r\nUID:h@x\r\nDTSTART:20260105T090000Z\r\nSUMMARY:h\r\nORGANIZER:mailto:eve@test.dev\r\nATTENDEE:mailto:me@test.dev\r\n";
    for z in 0..20 { t += &format!("EXDATE;TZID=z{z}:20260106T090000\r\n") }
    let m = me.gets_text("eve@test.dev", &file(&(t + "END:VEVENT\r\n")));
    let s2 = s.clone();
    let began = Instant::now();
    let work = std::thread::spawn(move || { s2.invitation(m).unwrap(); began.elapsed() });
    std::thread::sleep(Duration::from_millis(30));
    let asked = Instant::now();
    s.threads(&ThreadQuery::new(View::Inbox)).unwrap();
    let waited = asked.elapsed();
    let all = work.join().unwrap();
    eprintln!("the list came after {waited:?}; the invitation took {all:?}");
    drop((me, s));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(waited < Duration::from_millis(500), "the window stood still for {waited:?}");
}

/// One event in a file, then more of them: how long everything that writes to the store waits.
#[test]
fn a_count_that_never_ends() {
    let s = Store::open_in_memory().unwrap();
    for n in [1, 20] {
        let t: String = (0..n).map(|i| format!("BEGIN:VEVENT\r\nUID:{n}-{i}@x\r\nDTSTART:20260105T090000Z\r\nRRULE:FREQ=YEARLY;BYDAY={};BYSETPOS=1;COUNT=99999999\r\nSUMMARY:h\r\nEND:VEVENT\r\n", heavy())).collect();
        let began = Instant::now();
        s.import_ics("x", &file(&t)).unwrap();
        eprintln!("{n} events, {} KB: {:?}", t.len() / 1024, began.elapsed());
        if n == 20 { assert!(began.elapsed() < Duration::from_secs(2), "{:?}", began.elapsed()) }
    }
}


/// A database as 0.1.5 leaves it: everything but the tables of the last step.
#[test]
fn the_update_keeps_everything_and_copies_it_first() {
    use rusqlite::Connection;
    let dir = std::env::temp_dir().join(format!("rw-up-{}", std::process::id()));
    let (path, key) = (dir.join("mail.db"), [7u8; 32]);
    let open = |p: &std::path::Path| { let c = Connection::open(p).unwrap(); c.execute_batch(&format!("PRAGMA key = \"x'{}'\";", "07".repeat(32))).unwrap(); c };
    {
        let s = Store::open(&path, &key).unwrap();
        let e = Endpoint::new("h", 1, Security::Tls);
        let a = s.save_account(NewAccount { email: "me@test.dev".into(), name: "me".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e, "me") }).unwrap().id;
        for (n, r) in [("INBOX", Role::Inbox), ("Archive", Role::Archive), ("Trash", Role::Trash), ("Sent", Role::Sent)] { s.add_folder(a, n, r).unwrap(); }
        let p = Person { s: s.clone(), a, mail: "me@test.dev", n: 0.into() };
        for i in 0..40 { p.gets_text("ann@test.dev", &format!("no calendar {i}")); }
        let all: Vec<i64> = s.threads(&ThreadQuery { limit: 100, ..ThreadQuery::new(View::Inbox) }).unwrap().threads.iter().map(|t| t.id).collect();
        assert_eq!(all.len(), 40);
        s.act(ugot_core::actions::Action::Archive, &all[..10]).unwrap();
        s.act(ugot_core::actions::Action::Trash, &all[10..15]).unwrap();
        let d = Draft { account_id: a, to: vec!["bo@test.dev".into()], subject: "s".into(), body: "b".into(), ..Draft::default() };
        for _ in 0..3 { s.save_draft(&d).unwrap(); s.enqueue(&d, now_ms() + 7 * D).unwrap(); }
        assert!(s.waiting_changes(a).unwrap() > 0);
    }
    let print = |c: &Connection| -> Vec<(String, Vec<String>)> {
        let t: Vec<String> = c.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'fts%' AND name NOT LIKE 'sqlite%' AND name NOT IN ('calendars', 'calendar_sources', 'events', 'event_times', 'invitations', 'trips', 'trip_events', 'flight_mails', 'unfiled') ORDER BY 1").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        // All that there was before. New columns are left out.
        let columns = |t: &str| c.query_row("SELECT group_concat('\"' || name || '\"') FROM pragma_table_info(?) WHERE name != 'binned_at'", [t], |r| r.get::<_, String>(0)).unwrap();
        t.into_iter().map(|t| { let mut s = c.prepare(&format!("SELECT {} FROM {t}{}", columns(&t), if t == "settings" { " WHERE key != 'binned_since'" } else { "" })).unwrap(); let n = s.column_count(); let mut v: Vec<String> = s.query_map([], |r| Ok((0..n).map(|i| format!("{:?}|", r.get_ref(i).unwrap())).collect())).unwrap().map(|r| r.unwrap()).collect(); v.sort(); (t, v) }).collect()
    };
    let before = {
        let c = open(&path);
        c.execute_batch("DROP TABLE unfiled; DROP TRIGGER messages_binned_new; DROP TRIGGER messages_binned_moved; DROP INDEX messages_binned; ALTER TABLE messages DROP COLUMN binned_at; DROP TABLE flight_mails; DROP TABLE trip_events; DROP TABLE trips; DROP TABLE invitations; DROP TABLE event_times; DROP TABLE events; DROP TABLE calendars; DROP TABLE calendar_sources; PRAGMA user_version = 13;").unwrap();
        print(&c)
    };
    assert!(before.iter().filter(|t| !t.1.is_empty()).count() >= 6, "{:?}", before.iter().map(|t| (&t.0, t.1.len())).collect::<Vec<_>>());
    let s = Store::open_with_copy(&path, &key).unwrap();
    assert_eq!((s.outbox().unwrap().len(), s.calendars().unwrap().len(), s.calendar_sources().unwrap().len()), (3, 1, 0));
    drop(s);
    let after = print(&open(&path));
    for (a, b) in before.iter().zip(&after) { assert_eq!(a, b, "{}", a.0) }
    let kept = copies::kept(&path);
    assert_eq!((kept.len(), kept[0].step), (1, 13));
    assert_eq!(print(&open(&kept[0].path)), before);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The CPU time of this thread, so a busy computer does not count.
#[cfg(target_os = "macos")]
fn cpu() -> Duration { extern "C" { fn clock_gettime_nsec_np(c: i32) -> u64; } Duration::from_nanos(unsafe { clock_gettime_nsec_np(16) }) }
#[cfg(target_os = "linux")]
fn cpu() -> Duration {
    extern "C" { fn clock_gettime(c: i32, t: *mut [i64; 2]) -> i32; }
    let mut t = [0; 2];
    assert_eq!(unsafe { clock_gettime(3, &mut t) }, 0);
    Duration::new(t[0] as u64, t[1] as u32)
}
/// In the system and in the program, in steps of 100 ns.
#[cfg(windows)]
fn cpu() -> Duration {
    #[link(name = "kernel32")]
    extern "system" { fn GetCurrentThread() -> isize; fn GetThreadTimes(t: isize, made: *mut u64, ended: *mut u64, system: *mut u64, own: *mut u64) -> i32; }
    let (mut made, mut ended, mut system, mut own) = (0, 0, 0, 0);
    assert_ne!(unsafe { GetThreadTimes(GetCurrentThread(), &mut made, &mut ended, &mut system, &mut own) }, 0);
    Duration::from_nanos((system + own) * 100)
}

/// A mail of 3 KB: one zone of its own with one rule that has a COUNT. Every look at that rule counts it out from its beginning.
#[test]
fn a_mail_of_3_kb_stops_ugot() {
    let me = person("me@test.dev");
    let rules: usize = std::env::var("RW_RULES").ok().and_then(|n| n.parse().ok()).unwrap_or(1);
    let rule = format!("BEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0113\r\nTZOFFSETTO:+0113\r\nRRULE:FREQ=YEARLY;BYDAY={};BYSETPOS=1;COUNT=99999999\r\nEND:STANDARD\r\n", heavy());
    let t = file(&format!("METHOD:REQUEST\r\nBEGIN:VTIMEZONE\r\nTZID:z\r\n{}END:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:h@x\r\nDTSTART;TZID=z:20260105T090000\r\nSUMMARY:h\r\nORGANIZER:mailto:eve@test.dev\r\nATTENDEE:mailto:me@test.dev\r\nEND:VEVENT\r\n", rule.repeat(rules)));
    let m = me.gets_text("eve@test.dev", &t);
    let (began, c) = (Instant::now(), cpu());
    me.s.invitation(m).unwrap();
    let c = cpu() - c;
    eprintln!("{} KB: {:?}, of the processor {c:?}", t.len() / 1024, began.elapsed());
    assert!(c < Duration::from_secs(1), "{c:?}");
}
/// The same rule, read from a file or a subscribed link: nothing but one ordinary event besides.
#[test]
fn a_file_of_3_kb_stops_ugot() {
    let rule = format!("FREQ=YEARLY;BYDAY={};BYSETPOS=1;COUNT=99999999", heavy());
    let t = file(&format!("BEGIN:VTIMEZONE\r\nTZID:z\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0113\r\nTZOFFSETTO:+0113\r\nRRULE:{rule}\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:h@x\r\nDTSTART;TZID=z:20260105T090000\r\nSUMMARY:h\r\nEND:VEVENT\r\n"));
    let c = cpu();
    let _ = ics::read(&t, "UTC");
    let c = cpu() - c;
    eprintln!("{} KB: {c:?}", t.len() / 1024);
    assert!(c < Duration::from_secs(1), "{c:?}");
}

/// Files of 1 MB, each the worst of its kind, read as a mail and as a file. `cargo test --release` shows what they cost for real.
#[test]
fn the_worst_files() {
    let ev = |uid: usize, more: &str| format!("BEGIN:VEVENT\r\nUID:{uid}@x\r\nDTSTART:20260105T090000Z\r\nSUMMARY:h\r\nORGANIZER:mailto:eve@test.dev\r\nATTENDEE:mailto:me@test.dev\r\n{more}END:VEVENT\r\n");
    let fill = |f: &dyn Fn(usize) -> String| { let (mut s, mut n) = (String::new(), 0); loop { let x = f(n); if s.len() + x.len() > 1_000_000 { return s } s += &x; n += 1 } };
    let zone = |id: usize, rules: &str| format!("BEGIN:VTIMEZONE\r\nTZID:z{id}\r\n{rules}END:VTIMEZONE\r\n");
    let clock = |from: &str, to: &str, start: &str, rule: &str| format!("BEGIN:STANDARD\r\nDTSTART:{start}\r\nTZOFFSETFROM:{from}\r\nTZOFFSETTO:{to}\r\nRRULE:{rule}\r\nEND:STANDARD\r\n");
    // Like Berlin until December, so that every zone is compared to the end.
    let nearly = clock("+0200", "+0100", "19701025T030000", "FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU") + &clock("+0100", "+0200", "19700329T020000", "FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU") + &clock("+0100", "+0300", "19701230T020000", "FREQ=YEARLY;COUNT=99999");
    let heavy = heavy();
    let one = |more: String| ev(0, &more);
    let files: Vec<(&str, String)> = vec![
        ("zones", { let z = fill(&|n| zone(n, &nearly)); z.clone() + &one((0..3000).map(|n| format!("EXDATE;TZID=z{n}:20260106T090000\r\n")).collect()) }),
        ("rules in zones", { let r = clock("+0113", "+0113", "19700101T000000", &format!("FREQ=YEARLY;BYDAY={heavy};BYSETPOS=1;COUNT=99999999")); fill(&|n| zone(n, &r.repeat(10))) + &one((0..50).map(|n| format!("EXDATE;TZID=z{n}:20260106T090000\r\n")).collect()) }),
        ("names of zones", one(fill(&|n| format!("EXDATE;TZID=/a{n}/b/c/d:20260106T090000\r\n")))),
        ("long counts", fill(&|n| ev(n, &format!("RRULE:FREQ=YEARLY;BYDAY={heavy};BYSETPOS=1;COUNT=99999999\r\n")))),
        ("short counts", fill(&|n| ev(n, "RRULE:FREQ=MONTHLY;BYDAY=5MO;COUNT=9999\r\n"))),
        ("never", fill(&|n| ev(n, "RRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30;COUNT=9\r\n"))),
        ("rules", fill(&|n| ev(n, &format!("RRULE:FREQ=YEARLY;BYDAY={heavy}\r\n")))),
        ("single times", ev(0, "RRULE:FREQ=DAILY\r\n") + &fill(&|n| ev(0, &format!("RECURRENCE-ID:{}T090000Z\r\n", repeats::write_day(20_458 + n as i64))))),
        ("guests", fill(&|n| ev(n, &(0..1000).map(|g| format!("ATTENDEE:mailto:{g}@b.cd\r\n")).collect::<String>()))),
        ("links", fill(&|n| ev(n, &format!("DESCRIPTION:{}\r\n", "https://a.zoom.us ".repeat(5000))))),
        ("more times", fill(&|n| ev(n, &format!("RDATE:{}\r\n", (0..5000).map(|d| format!("{}T090000Z", repeats::write_day(20_458 + d))).collect::<Vec<_>>().join(","))))),
        ("depth", "BEGIN:X\r\n".repeat(60_000) + &ev(0, "") + &"END:X\r\n".repeat(60_000)),
    ];
    for (what, t) in files {
        let (me, t) = (person("me@test.dev"), file(&format!("METHOD:REQUEST\r\n{t}")));
        let m = me.gets_text("eve@test.dev", &t);
        let time = |f: &dyn Fn()| { let c = cpu(); f(); cpu() - c };
        let read = time(&|| { let _ = ics::read(&t, "UTC"); });
        let open = time(&|| { let _ = me.s.invitation(m).unwrap(); });
        let import = time(&|| { let _ = me.s.import_ics("x", &t); });
        let week = time(&|| { me.week(); });
        eprintln!("{what}: {} KB, read {read:?}, opened {open:?}, imported {import:?}, a week {week:?}", t.len() / 1024);
        assert!(read < Duration::from_secs(2) && open < Duration::from_secs(4), "{what}");
    }
}

/// A server names people by an address of its own (RFC 6638 allows any calendar user address). The user changes the title.
#[test]
fn an_organizer_without_a_mail_address_stays_the_organizer() {
    let raw = file("BEGIN:VEVENT\r\nUID:a@x\r\nDTSTART:20260105T090000Z\r\nDTEND:20260105T100000Z\r\nSUMMARY:Old\r\nORGANIZER;CN=Ann:/123/principal/\r\nATTENDEE;CN=Ann:/123/principal/\r\nATTENDEE:mailto:me@test.dev\r\nEND:VEVENT\r\n");
    let me = person("me@test.dev");
    let s = &me.s;
    let src = s.save_calendar_source(&sync::Source { id: 0, origin: Origin::CalDav, account_id: Some(me.a), title: "x".into(), address: "a".into(), username: "me@test.dev".into(), secret: String::new(), mails: false, checked_at: None, error: None }).unwrap();
    let k = s.found_calendars(src.id, &[sync::Remote { remote_id: "k".into(), name: "k".into(), color: None, writable: true }]).unwrap()[0].id;
    let found = ics::read(&raw, "UTC").unwrap().events.remove(0);
    s.came_down(k, &[sync::Item { remote_id: "a".into(), etag: "1".into(), raw: Some(raw.clone()), what: sync::What::Event { found, whole: true } }], None, "").unwrap();
    let o = me.first();
    s.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { title: "New".into(), ..o.event }).unwrap();
    let p = s.calendar_uploads(k).unwrap().remove(0);
    let out = ics::edit(&raw, &p.found(), true).unwrap();
    assert!(out.contains("/123/principal/"), "the user became the host of somebody else's event");
}
/// As above, with a guest who does have a mail address: who is the host afterwards?
#[test]
fn a_title_does_not_make_the_user_the_host() {
    for (raw_guests, what) in [("ATTENDEE:mailto:me@test.dev\r\nATTENDEE:mailto:bo@test.dev\r\n", "two guests"), ("ATTENDEE:mailto:me@test.dev\r\n", "only the user")] {
        let raw = file(&format!("BEGIN:VEVENT\r\nUID:a@x\r\nDTSTART:20260105T090000Z\r\nDTEND:20260105T100000Z\r\nSUMMARY:Old\r\nORGANIZER;CN=Ann:/123/principal/\r\n{raw_guests}END:VEVENT\r\n"));
        let me = person("me@test.dev");
        let s = &me.s;
        let src = s.save_calendar_source(&sync::Source { id: 0, origin: Origin::CalDav, account_id: Some(me.a), title: "x".into(), address: "a".into(), username: "me@test.dev".into(), secret: String::new(), mails: false, checked_at: None, error: None }).unwrap();
        let k = s.found_calendars(src.id, &[sync::Remote { remote_id: "k".into(), name: "k".into(), color: None, writable: true }]).unwrap()[0].id;
        let found = ics::read(&raw, "UTC").unwrap().events.remove(0);
        s.came_down(k, &[sync::Item { remote_id: "a".into(), etag: "1".into(), raw: Some(raw.clone()), what: sync::What::Event { found, whole: true } }], None, "").unwrap();
        let o = me.first();
        s.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { title: "New".into(), ..o.event }).unwrap();
        let out = ics::edit(&raw, &s.calendar_uploads(k).unwrap().remove(0).found(), true).unwrap();
        assert!(out.contains("ORGANIZER;CN=Ann") && out.contains("mailto:me@test.dev"), "{what}: only the title was changed");
    }
}
