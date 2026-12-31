//! Calendars that live elsewhere, all of them made up: no real account, no real calendar and nothing outside this computer.
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use futures_executor::block_on;
use serde_json::{json, Value};
use std::{collections::BTreeMap, io::{BufRead, BufReader, Read, Write}, net::{TcpListener, TcpStream}, sync::{Arc, Mutex}, time::{Duration, Instant}};
use ugot_core::{calendar::{repeats::{Rule, Series}, sync::{Remote, Source}, zones, *}, *};
use ugot_mail::{calendar::{share::{Joined, Mails, Person as Reader, Right, Shareable, Sharing, Who}, system::{Shown, System, SystemCalendars}, Access, CalendarServer}, Config, Engine, Error, Services};

const H: i64 = 3_600_000;
const D: i64 = 24 * H;
/// Next Monday at midnight UTC, so that everything is inside what the services are asked for.
fn mon() -> i64 { let d = now_ms().div_euclid(D); (d + 7 - i64::from(zones::weekday(d))) * D }
fn draft(calendar_id: i64, title: &str, start: i64) -> EventDraft { EventDraft { calendar_id, title: title.into(), start, end: start + H, all_day: false, zone: "UTC".into(), place: String::new(), notes: String::new(), repeats: String::new(), guests: vec![], alerts: vec![], free: false, ..Default::default() } }

struct Ugot { engine: Engine, store: Store, #[allow(dead_code)] secrets: Arc<MemorySecrets> }
impl Drop for Ugot { fn drop(&mut self) { self.engine.shutdown() } }
fn ugot(services: Services) -> Ugot {
    let (store, secrets) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()));
    let client = || Some(OAuthClient { id: "client-1".into(), secret: None });
    Ugot { engine: Engine::start_with(store.clone(), secrets.clone(), Config { google: client(), microsoft: client(), google_calendar: true, google_sharing: true, ..Config::default() }, services).unwrap(), store, secrets }
}
impl Ugot {
    /// Titles and starts, from Monday.
    fn week(&self) -> Vec<(String, i64)> { let m = mon(); self.store.occurrences(m, m + 7 * D).unwrap().into_iter().map(|o| (o.event.title, o.event.start - m)).collect() }
    fn find(&self, title: &str) -> Occurrence { let m = mon(); self.store.occurrences(m, m + 7 * D).unwrap().into_iter().find(|o| o.event.title == title).unwrap_or_else(|| panic!("no {title} in {:?}", self.week())) }
    fn calendar(&self, name: &str) -> i64 { self.store.calendars().unwrap().into_iter().find(|c| c.name == name).unwrap().id }
    fn refresh(&self, s: &Source) { block_on(self.engine.refresh_calendars(s.id)).unwrap(); }
    fn until(&self, what: &str, f: impl Fn(&Self) -> bool) { until(what, || f(self)) }
}
fn until(what: &str, f: impl Fn() -> bool) { let end = Instant::now() + Duration::from_secs(20); while !f() { assert!(Instant::now() < end, "waited in vain for {what}"); std::thread::sleep(Duration::from_millis(30)) } }
fn alerts(e: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<String> { std::iter::from_fn(|| e.try_recv().ok()).filter_map(|e| if let Event::Alert { text, .. } = e { Some(text) } else { None }).collect() }
fn at(v: &[(&str, i64)]) -> Vec<(String, i64)> { v.iter().map(|(t, s)| (t.to_string(), *s)).collect() }

// ----------------------------------------------------------------- the calendars of a Mac

/// Behaves like EventKit as its documentation tells it: gives out every time by itself.
struct Mac { access: Mutex<Access>, answers: Access, asked: Mutex<usize>, events: Mutex<Vec<(String, String, Entry, Vec<Moved>)>>, heard: Mutex<Vec<Box<dyn Fn() + Send + Sync>>>, refuses: Mutex<Option<String>>, /// Has the first event and does not come back.
    stuck: std::sync::atomic::AtomicBool, /// Has taken something away, and does not say so yet.
    slow: std::sync::atomic::AtomicBool, taken: Mutex<Vec<String>> }
impl Mac {
    fn new(access: Access, answers: Access) -> Arc<Self> { Arc::new(Self { access: access.into(), answers, asked: 0.into(), events: Mutex::default(), heard: Mutex::default(), refuses: Mutex::default(), stuck: false.into(), slow: false.into(), taken: Mutex::default() }) }
    fn has(&self, id: &str, d: EventDraft) { self.events.lock().unwrap().push(("home".into(), id.into(), Entry::new(d), vec![])) }
    fn touch(&self) { for h in self.heard.lock().unwrap().iter() { h() } }
    fn titles(&self) -> Vec<String> { self.events.lock().unwrap().iter().map(|e| e.2.draft.title.clone()).collect() }
}
fn times(e: &Entry, times: &[Moved], from: i64, to: i64) -> Vec<Shown> {
    let (d, zone) = (&e.draft, zones::zone(&e.draft.zone).unwrap());
    let rule = Rule::parse(&d.repeats);
    let all = Series { first: d.start, all_day: d.all_day, zone: &zone, rule: rule.as_ref(), last: None, more: &[], without: &[] }.starts(from, to, 5000);
    all.into_iter().filter_map(|t| match times.iter().find(|m| m.original_start == t) {
        Some(m) if m.entry.cancelled => None,
        Some(m) => Some(Shown { id: String::new(), original_start: t, detached: true, entry: m.entry.clone() }),
        None => { let mut e = e.clone(); (e.draft.end, e.draft.start) = (t + d.end - d.start, t); Some(Shown { id: String::new(), original_start: t, detached: false, entry: e }) }
    }).collect()
}
impl SystemCalendars for Mac {
    fn access(&self) -> Access { *self.access.lock().unwrap() }
    fn ask(&self) -> Access { *self.asked.lock().unwrap() += 1; let mut a = self.access.lock().unwrap(); if *a == Access::NotAsked { *a = self.answers } *a }
    fn calendars(&self) -> Result<Vec<Remote>, String> { let r = |id: &str, writable| Remote { remote_id: id.into(), name: id.into(), color: Some(0x112233), writable }; Ok(vec![r("home", true), r("holidays", false)]) }
    fn events(&self, k: &str, from: i64, to: i64) -> Result<Vec<Shown>, String> {
        assert!(to - from <= 4 * 366 * D, "EventKit cuts longer spans short");
        while self.stuck.load(SeqCst) && !self.titles().is_empty() { std::thread::sleep(Duration::from_millis(10)) }
        Ok(self.events.lock().unwrap().iter().filter(|e| e.0 == k).flat_map(|e| times(&e.2, &e.3, from, to).into_iter().map(|s| Shown { id: e.1.clone(), ..s })).collect())
    }
    fn first(&self, k: &str, id: &str) -> Result<Option<Shown>, String> { Ok(self.events.lock().unwrap().iter().find(|e| e.0 == k && e.1 == id).map(|e| Shown { id: id.into(), original_start: e.2.draft.start, detached: false, entry: e.2.clone() })) }
    fn put(&self, k: &str, id: Option<&str>, one: Option<(i64, i64)>, to: Option<&Entry>) -> Result<String, String> {
        if let Some(why) = self.refuses.lock().unwrap().clone() { return Err(why) }
        let mut all = self.events.lock().unwrap();
        let clean = |e: &Entry| Entry { sequence: 0, changed: 0, more: vec![], without: vec![], guests_here: false, draft: EventDraft { calendar_id: 0, guests: vec![], ..e.draft.clone() }, ..e.clone() };
        let Some(id) = id else { let id = format!("new-{}", all.len()); all.push((k.into(), id.clone(), clean(to.unwrap()), vec![])); return Ok(id) };
        let i = all.iter().position(|e| e.1 == id).ok_or("gone")?;
        match (one, to) {
            (None, None) => { let e = all.remove(i); drop(all); self.taken.lock().unwrap().push(e.2.draft.title); while self.slow.load(SeqCst) { std::thread::sleep(Duration::from_millis(5)) } }
            (None, Some(e)) => { let guests = all[i].2.draft.guests.clone(); all[i].2 = clean(e); all[i].2.draft.guests = guests }
            (Some((t, _)), e) => { all[i].3.retain(|m| m.original_start != t); let entry = e.map(clean).unwrap_or_else(|| Entry { cancelled: true, ..all[i].2.clone() }); all[i].3.push(Moved { original_start: t, entry }) }
        }
        Ok(id.into())
    }
    fn watch(&self, heard: Box<dyn Fn() + Send + Sync>) { self.heard.lock().unwrap().push(heard) }
}
fn with_mac(m: &Arc<Mac>) -> Ugot { ugot(Services { system: System(Some(m.clone())), ..Services::default() }) }

#[test]
fn the_mac_asks_only_when_the_user_wants_its_calendars() {
    let m = Mac::new(Access::NotAsked, Access::Refused);
    let u = with_mac(&m);
    u.engine.sync_calendars();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!((u.engine.system_calendar_access(), *m.asked.lock().unwrap()), (Access::NotAsked, 0));
    let e = block_on(u.engine.add_system_calendars()).unwrap_err();
    assert!(matches!(&e, Error::SignIn(t) if t.contains("System Settings")) && *m.asked.lock().unwrap() == 1);
    assert!(u.store.calendar_sources().unwrap().is_empty() && u.store.calendars().unwrap().len() == 1);
    let none = ugot(Services { system: System(None), ..Services::default() });
    assert!(block_on(none.engine.add_system_calendars()).is_err() && none.engine.system_calendar_access() == Access::Unavailable);
}

#[test]
fn the_calendars_of_a_mac_in_both_directions() {
    let (m, t) = (Mac::new(Access::NotAsked, Access::Allowed), mon() + 9 * H);
    m.has("a", draft(0, "Dentist", t));
    m.has("b", EventDraft { repeats: "FREQ=DAILY".into(), ..draft(0, "Walk", t - 21 * D) });
    m.put("home", Some("b"), Some((t + D, t + D)), None).unwrap();
    m.put("home", Some("b"), Some((t + 2 * D, t + 2 * D)), Some(&Entry::new(draft(0, "Run", t + 2 * D + H)))).unwrap();
    let u = with_mac(&m);
    let s = block_on(u.engine.add_system_calendars()).unwrap();
    assert_eq!(u.week(), at(&[("Dentist", 9 * H), ("Walk", 9 * H), ("Run", 2 * D + 10 * H), ("Walk", 3 * D + 9 * H), ("Walk", 4 * D + 9 * H), ("Walk", 5 * D + 9 * H), ("Walk", 6 * D + 9 * H)]));
    assert!(!u.store.calendars().unwrap().iter().find(|c| c.name == "holidays").unwrap().writable);
    // Another app adds something, and the Mac says so.
    until("the watch", || !m.heard.lock().unwrap().is_empty());
    m.has("c", draft(0, "Call", t + 2 * H));
    m.touch();
    u.until("the call", |u| u.week().iter().any(|e| e.0 == "Call"));
    // The user's changes: one time, one cancelled, a new one, all of one, one taken away.
    let k = u.calendar("home");
    let walk = |n: i64| { let m = mon(); u.store.occurrences(m + n * D, m + (n + 1) * D).unwrap().into_iter().find(|o| o.event.title == "Walk").unwrap() };
    let o = walk(3);
    u.store.change_event(o.event_id, o.original_start, Scope::This, &EventDraft { title: "Swim".into(), ..o.event }).unwrap();
    let o = walk(4);
    u.store.remove_event(o.event_id, o.original_start, Scope::This).unwrap();
    u.store.add_event(&EventDraft { guests: vec![Guest { email: "ann@test.dev".into(), name: String::new(), answer: Answer::Waiting, organizer: false }], ..draft(k, "Lunch", t + 3 * H) }).unwrap();
    let o = u.find("Dentist");
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { place: "Main St".into(), ..o.event }).unwrap();
    let o = u.find("Call");
    u.store.remove_event(o.event_id, o.original_start, Scope::All).unwrap();
    u.until("everything on the Mac", |u| u.store.source_uploads(s.id).unwrap() == 0);
    let before = u.week();
    assert_eq!(before, at(&[("Dentist", 9 * H), ("Walk", 9 * H), ("Lunch", 12 * H), ("Run", 2 * D + 10 * H), ("Swim", 3 * D + 9 * H), ("Walk", 5 * D + 9 * H), ("Walk", 6 * D + 9 * H)]));
    assert_eq!(m.titles(), ["Dentist", "Walk", "Lunch"]);
    assert_eq!(m.events.lock().unwrap()[0].2.draft.place, "Main St");
    u.refresh(&s);
    assert_eq!(u.week(), before);
    // macOS cannot hold guests from another app. Ugot remembers them.
    assert_eq!(u.find("Lunch").event.guests.iter().filter(|g| g.email == "ann@test.dev").count(), 1);
    block_on(u.engine.remove_calendars(s.id)).unwrap();
    assert!(u.week().is_empty() && m.titles().len() == 3);
}

#[test]
fn the_mac_wins_and_its_refusals_are_told() {
    let (m, t) = (Mac::new(Access::Allowed, Access::Allowed), mon() + 9 * H);
    m.has("a", draft(0, "Dentist", t));
    let u = with_mac(&m);
    let s = block_on(u.engine.add_system_calendars()).unwrap();
    let mut e = u.store.subscribe();
    // Changed there and here before either heard of the other.
    m.events.lock().unwrap()[0].2.draft.title = "Doctor".into();
    let o = u.find("Dentist");
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { title: "Hairdresser".into(), ..o.event }).unwrap();
    u.refresh(&s);
    assert_eq!(u.week(), at(&[("Doctor", 9 * H)]));
    assert!(alerts(&mut e).iter().any(|a| a.contains("Hairdresser")));
    *m.refuses.lock().unwrap() = Some("No.".into());
    u.store.add_event(&draft(u.calendar("home"), "New", t + H)).unwrap();
    u.refresh(&s);
    let o = u.find("New");
    assert!(o.event.calendar_id == u.store.calendars().unwrap()[0].id && !o.pending && alerts(&mut e).iter().any(|a| a.contains("No.")));
    // The permission was taken away in System Settings.
    *m.access.lock().unwrap() = Access::Refused;
    assert!(block_on(u.engine.refresh_calendars(s.id)).is_err() && u.store.calendar_sources().unwrap()[0].error.as_deref().unwrap().contains("System Settings"));
    assert_eq!(u.find("Doctor").event.title, "Doctor");
}

// ----------------------------------------------------------------- servers on this computer

struct Req { method: String, path: String, heads: Vec<(String, String)>, body: String }
impl Req {
    fn head(&self, k: &str) -> &str { self.heads.iter().find(|h| h.0 == k).map_or("", |h| &h.1) }
    fn json(&self) -> Value { serde_json::from_str(&self.body).unwrap_or(Value::Null) }
    fn param(&self, k: &str) -> Option<String> { url::Url::parse(&format!("http://x{}", self.path)).unwrap().query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned()) }
    fn plain(&self) -> String { let p = self.path.split('?').next().unwrap(); String::from_utf8(percent(p)).unwrap() }
}
fn percent(s: &str) -> Vec<u8> { let b = s.as_bytes(); let (mut i, mut v) = (0, vec![]); while i < b.len() { if b[i] == b'%' { v.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap()); i += 3 } else { v.push(b[i]); i += 1 } } v }
struct Res { status: u16, heads: Vec<(String, String)>, body: String }
fn res(status: u16, body: impl Into<String>) -> Res { Res { status, heads: vec![], body: body.into() } }
impl Res { fn head(mut self, k: &str, v: impl Into<String>) -> Self { self.heads.push((k.into(), v.into())); self } }
fn js(status: u16, v: Value) -> Res { res(status, v.to_string()) }

/// Answers with `f` and remembers what it was asked. Ends with the test.
struct Web { port: u16, seen: Arc<Mutex<Vec<Req>>> }
impl Web {
    fn start(f: impl Fn(&Req) -> Res + Send + Sync + 'static) -> Self {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let (port, seen, f) = (l.local_addr().unwrap().port(), Arc::<Mutex<Vec<Req>>>::default(), Arc::new(f));
        let log = seen.clone();
        std::thread::spawn(move || for c in l.incoming() { let (Ok(c), log, f) = (c, log.clone(), f.clone()) else { return }; std::thread::spawn(move || one(c, &log, &*f)); });
        Self { port, seen }
    }
    fn url(&self, p: &str) -> String { format!("http://127.0.0.1:{}{p}", self.port) }
    fn count(&self, f: impl Fn(&Req) -> bool) -> usize { self.seen.lock().unwrap().iter().filter(|r| f(r)).count() }
    fn forget(&self) { self.seen.lock().unwrap().clear() }
}
fn one(c: TcpStream, log: &Mutex<Vec<Req>>, f: &dyn Fn(&Req) -> Res) -> Option<()> {
    let mut r = BufReader::new(c.try_clone().ok()?);
    let mut c = c;
    // An answer goes out in several pieces, and Linux would hold back the later ones for 40 ms each time.
    c.set_nodelay(true).ok()?;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 { return None }
        let mut w = line.split(' ');
        let (method, path) = (w.next()?.to_string(), w.next()?.to_string());
        let mut heads = vec![];
        loop { let mut l = String::new(); r.read_line(&mut l).ok()?; let l = l.trim_end(); if l.is_empty() { break } let (k, v) = l.split_once(':')?; heads.push((k.to_lowercase(), v.trim().to_string())) }
        let n = heads.iter().find(|h| h.0 == "content-length").map_or(0, |h| h.1.parse().unwrap());
        let mut body = vec![0; n];
        r.read_exact(&mut body).ok()?;
        let q = Req { method, path, heads, body: String::from_utf8(body).unwrap() };
        let a = f(&q);
        log.lock().unwrap().push(q);
        write!(c, "HTTP/1.1 {} X\r\nContent-Length: {}\r\n{}\r\n{}", a.status, a.body.len(), a.heads.iter().map(|h| format!("{}: {}\r\n", h.0, h.1)).collect::<String>(), a.body).ok()?;
    }
}

// ----------------------------------------------------------------- CalDAV

#[derive(Default)]
struct Dav { n: u64, files: BTreeMap<String, (u64, String)>, gone: Vec<(String, u64)>, /// Knows no sync-collection.
    old: bool, /// Forgot what its marks meant.
    forgets: bool, /// Mails guests by itself, and to whom it would have.
    serves: bool, mailed: Vec<String>, refuses: u16, /// Says no version after storing.
    silent: bool, /// Loses the answer to the next PUT.
    drops: bool }
impl Dav {
    fn put(&mut self, name: &str, text: &str) { self.n += 1; self.files.insert(format!("/cal/me/work/{name}"), (self.n, text.into())); }
    fn text(&self, part: &str) -> String { self.files.values().find(|f| f.1.contains(part)).unwrap_or_else(|| panic!("no {part}")).1.clone() }
}
const DAV: &str = r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav" xmlns:A="http://apple.com/ns/ical/" xmlns:S="http://calendarserver.org/ns/">"#;
fn dav(d: &Mutex<Dav>, q: &Req) -> Res {
    let mut d = d.lock().unwrap();
    if q.path == "/.well-known/caldav" { return res(301, "").head("Location", "/dav/") }
    // me:pw
    if q.head("authorization") != "Basic bWU6cHc=" { return res(401, "") }
    let props = |href: &str, p: &str| format!("<D:response><D:href>{href}</D:href><D:propstat><D:prop>{p}</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>");
    let all = |s: String| res(207, format!("{DAV}{s}</D:multistatus>"));
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;");
    let tag = |n: u64| format!("&quot;{n}&quot;");
    let path = q.plain();
    match (q.method.as_str(), path.as_str()) {
        ("PROPFIND", "/dav/") => all(props("/dav/", "<D:current-user-principal><D:href>/who/me/</D:href></D:current-user-principal>")),
        ("PROPFIND", "/who/me/") => all(props("/who/me/", "<C:calendar-home-set><D:href>/cal/me/</D:href></C:calendar-home-set><C:calendar-user-address-set><D:href>mailto:Me@test.dev</D:href><D:href>/who/me/</D:href></C:calendar-user-address-set>")),
        ("OPTIONS", _) => res(200, "").head("DAV", if d.serves { "1, calendar-access, calendar-auto-schedule" } else { "1, calendar-access" }),
        ("PROPFIND", "/cal/me/") => all(props("/cal/me/", "<D:resourcetype><D:collection/></D:resourcetype>")
            + &props("/cal/me/work/", "<D:resourcetype><D:collection/><C:calendar/></D:resourcetype><D:displayname>Work &amp; more</D:displayname><A:calendar-color>#FF8000FF</A:calendar-color><C:supported-calendar-component-set><C:comp name=\"VEVENT\"/></C:supported-calendar-component-set>")
            + &props("/cal/me/tasks/", "<D:resourcetype><D:collection/><C:calendar/></D:resourcetype><D:displayname>Tasks</D:displayname><C:supported-calendar-component-set><C:comp name=\"VTODO\"/></C:supported-calendar-component-set>")
            + &props("/cal/me/shared/", "<D:resourcetype><D:collection/><C:calendar/></D:resourcetype><D:displayname>Shared</D:displayname><D:current-user-privilege-set><D:privilege><D:read/></D:privilege></D:current-user-privilege-set>")
            + &props("https://evil.example/cal/", "<D:resourcetype><D:collection/><C:calendar/></D:resourcetype><D:displayname>Evil</D:displayname>")),
        ("PROPFIND", p) if q.head("depth") == "0" => all(props(p, &if d.old { format!("<S:getctag>c{}</S:getctag>", d.n) } else { format!("<D:sync-token>t{}</D:sync-token>", d.n) })),
        ("PROPFIND", p) => all(props(p, "<D:resourcetype><D:collection/></D:resourcetype>") + &d.files.iter().filter(|f| f.0.starts_with(p)).map(|(h, f)| props(h, &format!("<D:getetag>{}</D:getetag>", tag(f.0)))).collect::<String>()),
        ("REPORT", p) if q.body.contains("sync-collection") => {
            if d.old || d.forgets { d.forgets = false; return res(403, "<D:error xmlns:D='DAV:'><D:valid-sync-token/></D:error>") }
            let since: u64 = q.body.split("sync-token>t").nth(1).unwrap().split('<').next().unwrap().parse().unwrap();
            let s: String = d.files.iter().filter(|f| f.0.starts_with(p) && f.1.0 > since).map(|(h, f)| props(h, &format!("<D:getetag>{}</D:getetag>", tag(f.0)))).chain(d.gone.iter().filter(|g| g.1 > since && !d.files.contains_key(&g.0)).map(|g| format!("<D:response><D:href>{}</D:href><D:status>HTTP/1.1 404 Not Found</D:status></D:response>", g.0))).collect();
            all(format!("{s}<D:sync-token>t{}</D:sync-token>", d.n))
        }
        ("REPORT", _) => all(d.files.iter().filter(|(h, _)| q.body.contains(&format!("<d:href>{h}</d:href>"))).map(|(h, f)| props(h, &format!("<D:getetag>{}</D:getetag><C:calendar-data>{}</C:calendar-data>", tag(f.0), esc(&f.1)))).collect()),
        ("GET", p) => match d.files.get(p) { Some(f) => res(200, f.1.clone()).head("ETag", format!("\"{}\"", f.0)), None => res(404, "") },
        (m @ ("PUT" | "DELETE"), p) => {
            let now = d.files.get(p).map(|f| format!("\"{}\"", f.0));
            if !q.head("if-match").is_empty() && now.as_deref() != Some(q.head("if-match")) || q.head("if-none-match") == "*" && now.is_some() { return res(412, "") }
            if d.refuses != 0 { return res(d.refuses, "") }
            // One event has one file (RFC 4791, no-uid-conflict).
            let uid = |t: &str| t.replace("\r\n ", "").lines().find(|l| l.starts_with("UID:")).map(String::from);
            if m == "PUT" && d.files.iter().any(|f| f.0 != p && uid(&f.1.1) == uid(&q.body)) { return res(409, "") }
            // Whoever is a guest without this word is mailed by such a server.
            let loud: Vec<String> = if m == "PUT" { q.body.clone() } else { d.files.get(p).map(|f| f.1.clone()).unwrap_or_default() }.replace("\r\n ", "").lines().filter(|l| l.starts_with("ATTENDEE") && !l.contains("SCHEDULE-AGENT=CLIENT") && !l.contains("me@test.dev")).map(String::from).collect();
            if d.serves { d.mailed.extend(loud) }
            d.n += 1;
            let n = d.n;
            if m == "DELETE" { d.gone.push((p.into(), n)); let had = d.files.remove(p).is_some(); return res(if std::mem::take(&mut d.drops) { 502 } else if had { 204 } else { 404 }, "") }
            d.files.insert(p.into(), (n, q.body.clone()));
            if std::mem::take(&mut d.drops) { return res(502, "") }
            if d.silent { res(201, "") } else { res(201, "").head("ETag", format!("\"{n}\"")) }
        }
        _ => res(404, ""),
    }
}
fn dav_server(d: Dav) -> (Web, Arc<Mutex<Dav>>) { let d = Arc::new(Mutex::new(d)); let e = d.clone(); (Web::start(move |q| dav(&e, q)), d) }
fn stamp(ms: i64) -> String { calendar::repeats::write_time(ms / 1000) }
fn event(uid: &str, title: &str, start: i64, more: &str) -> String { format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//other//app//EN\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20260101T000000Z\r\nDTSTART:{}Z\r\nDTEND:{}Z\r\nSUMMARY:{title}\r\nX-OTHER-APP:keep me\r\n{more}END:VEVENT\r\nEND:VCALENDAR\r\n", stamp(start), stamp(start + H)) }
fn plain() -> Ugot { ugot(Services { system: System(None), ..Services::default() }) }
fn connect(u: &Ugot, w: &Web) -> Source { connect_beside(u, w, &[]) }
/// `others` is what computers that are connected already sign in with. They look at their calendars by themselves, at any time.
fn connect_beside(u: &Ugot, w: &Web, others: &[&str]) -> Source {
    let found = block_on(u.engine.calendar_server(w.url(""))).unwrap();
    assert_eq!(found.url, w.url("/dav/"));
    assert_eq!(w.count(|r| !r.head("authorization").is_empty() && !others.contains(&r.head("authorization"))), 0, "no password before the user saw the server");
    block_on(u.engine.add_caldav(found, None, "me".into(), Some("pw".into()))).unwrap()
}

#[test]
fn caldav_from_the_address_to_every_change() {
    let t = mon() + 9 * H;
    let (w, d) = dav_server(Dav::default());
    d.lock().unwrap().put("a.ics", &event("a@x", "Dentist", t, ""));
    d.lock().unwrap().put("b.ics", &event("b@x", "Walk", t - 14 * D, "RRULE:FREQ=DAILY\r\n"));
    let u = plain();
    let e = block_on(u.engine.add_caldav(CalendarServer { url: w.url("/dav/"), host: String::new(), name: String::new(), help: String::new() }, None, "me".into(), Some("wrong".into()))).unwrap_err();
    assert!(matches!(e, Error::SignIn(_)) && u.store.calendar_sources().unwrap().is_empty());
    w.forget();
    let s = connect(&u, &w);
    let names: Vec<_> = u.store.calendars().unwrap().into_iter().skip(1).map(|c| (c.name, c.writable)).collect();
    assert_eq!(names, [("Work & more".to_string(), true), ("Shared".to_string(), false)]);
    assert_eq!(u.store.calendars().unwrap()[1].color, 0xFF8000);
    assert_eq!(u.week().len(), 8);
    // The password is in the keychain and in no other place.
    assert!(!format!("{:?}", u.store.calendar_sources().unwrap()).contains("\"pw\"") && u.secrets.get(&s.secret).unwrap().as_deref() == Some("pw"));

    d.lock().unwrap().put("a.ics", &event("a@x", "Doctor", t + H, ""));
    d.lock().unwrap().put("c.ics", &event("c@x", "Call", t + 2 * H, ""));
    { let mut d = d.lock().unwrap(); d.n += 1; let n = d.n; d.files.remove("/cal/me/work/b.ics"); d.gone.push(("/cal/me/work/b.ics".into(), n)); }
    w.forget();
    u.refresh(&s);
    assert_eq!(u.week(), at(&[("Doctor", 10 * H), ("Call", 11 * H)]));
    assert!(w.seen.lock().unwrap().iter().filter(|r| r.body.contains("multiget")).all(|r| r.body.matches("<d:href>").count() == 2), "only what is new");
    // The server lost its memory: all of it again, and nothing twice.
    d.lock().unwrap().forgets = true;
    u.refresh(&s);
    assert_eq!(u.week().len(), 2);

    // What the user does.
    let k = u.calendar("Work & more");
    u.store.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=3".into(), zone: "Europe/Berlin".into(), notes: "a, b; c\nd".into(), alerts: vec![15], ..draft(k, "Run", t) }).unwrap();
    let o = u.find("Doctor");
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { place: "Main St".into(), ..o.event }).unwrap();
    let o = u.find("Call");
    u.store.remove_event(o.event_id, o.original_start, Scope::All).unwrap();
    u.until("the upload", |u| u.store.source_uploads(s.id).unwrap() == 0);
    let doctor = d.lock().unwrap().text("Doctor");
    assert!(doctor.contains("X-OTHER-APP:keep me") && doctor.contains("LOCATION:Main St") && doctor.contains("PRODID:-//other"), "{doctor}");
    let run = d.lock().unwrap().text("SUMMARY:Run");
    assert!(run.contains("BEGIN:VTIMEZONE") && run.contains("RRULE:FREQ=DAILY;COUNT=3") && run.contains("TRIGGER:-PT15M"), "{run}");
    assert_eq!(d.lock().unwrap().files.len(), 2);
    let runs: Vec<_> = { let m = mon(); u.store.occurrences(m, m + 7 * D).unwrap().into_iter().filter(|o| o.event.title == "Run").collect() };
    u.store.change_event(runs[1].event_id, runs[1].original_start, Scope::This, &EventDraft { title: "Swim".into(), ..runs[1].event.clone() }).unwrap();
    u.store.remove_event(runs[2].event_id, runs[2].original_start, Scope::This).unwrap();
    u.refresh(&s);
    let run = d.lock().unwrap().text("SUMMARY:Run");
    assert!(run.contains("RECURRENCE-ID") && run.contains("SUMMARY:Swim") && run.contains("EXDATE"), "{run}");
    // Another computer sees the same.
    let v = plain();
    connect_again(&v, &w);
    assert_eq!((v.week(), v.find("Doctor").event.place), (u.week(), "Main St".to_string()));
    let secret = s.secret.clone();
    block_on(u.engine.remove_calendars(s.id)).unwrap();
    assert!(u.week().is_empty() && u.secrets.get(&secret).unwrap().is_none() && d.lock().unwrap().files.len() == 2);
}
fn connect_again(u: &Ugot, w: &Web) -> Source { w.forget(); connect_beside(u, w, &["Basic bWU6cHc="]) }

#[test]
fn caldav_when_two_change_the_same() {
    let t = mon() + 9 * H;
    let (w, d) = dav_server(Dav::default());
    d.lock().unwrap().put("a.ics", &event("a@x", "Dentist", t, ""));
    let u = plain();
    let s = connect(&u, &w);
    let mut e = u.store.subscribe();
    let edit = |title: &str, to: &str| { let o = u.find(title); u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { title: to.into(), ..o.event }).unwrap(); };
    // Another version that says the same is no conflict.
    d.lock().unwrap().put("a.ics", &event("a@x", "Dentist", t, "SEQUENCE:4\r\n"));
    edit("Dentist", "Mine");
    u.refresh(&s);
    assert!(u.week() == at(&[("Mine", 9 * H)]) && d.lock().unwrap().text("Mine").contains("X-OTHER-APP") && alerts(&mut e).is_empty());
    // One that says something else is.
    d.lock().unwrap().put("a.ics", &event("a@x", "Theirs", t, ""));
    edit("Mine", "Mine 2");
    u.refresh(&s);
    assert!(u.week() == at(&[("Theirs", 9 * H)]) && alerts(&mut e)[0].contains("Mine 2") && d.lock().unwrap().text("Theirs").contains("X-OTHER-APP"));
    d.lock().unwrap().files.clear();
    edit("Theirs", "Mine 3");
    u.refresh(&s);
    assert!(u.week().is_empty() && alerts(&mut e)[0].contains("deleted elsewhere"));
    // Refused for good: kept here.
    d.lock().unwrap().refuses = 403;
    u.store.add_event(&draft(u.calendar("Work & more"), "New", t)).unwrap();
    u.refresh(&s);
    assert!(u.find("New").event.calendar_id == u.store.calendars().unwrap()[0].id && alerts(&mut e).len() == 1);
}

#[test]
fn caldav_an_answer_that_never_came_makes_nothing_twice() {
    let t = mon() + 9 * H;
    for silent in [false, true] {
        let (w, d) = dav_server(Dav { drops: true, silent, old: silent, ..Dav::default() });
        let u = plain();
        let s = connect(&u, &w);
        u.store.add_event(&draft(u.calendar("Work & more"), "Once", t)).unwrap();
        u.until("the broken upload", |_| d.lock().unwrap().files.len() == 1);
        let _ = block_on(u.engine.refresh_calendars(s.id));
        let o = u.find("Once");
        u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { title: "Once more".into(), ..o.event }).unwrap();
        u.refresh(&s);
        assert_eq!((u.week(), d.lock().unwrap().files.len(), u.store.source_uploads(s.id).unwrap()), (at(&[("Once more", 9 * H)]), 1, 0));
        assert!(d.lock().unwrap().text("Once more").contains("Once more"));
    }
}

#[test]
fn caldav_nobody_is_mailed_by_the_server_unless_the_user_said_so() {
    let t = mon() + 9 * H;
    let (w, d) = dav_server(Dav { serves: true, ..Dav::default() });
    let guests = "ORGANIZER:mailto:me@test.dev\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:me@test.dev\r\nATTENDEE:mailto:ann@test.dev\r\n";
    d.lock().unwrap().put("a.ics", &event("a@x", "Meeting", t, guests));
    let u = plain();
    let s = connect(&u, &w);
    // Its guests are the server's, and it would mail them whatever is changed.
    let o = u.find("Meeting");
    assert_eq!(u.store.guest_mail(o.event.calendar_id, Some(o.event_id)).unwrap(), GuestMail::Always);
    assert!(u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { title: "Other".into(), ..o.event.clone() }).is_err() && u.store.remove_event(o.event_id, o.original_start, Scope::All).is_err());
    // An event of Ugot's own with guests: the server is told to leave them alone, from beginning to end.
    let k = o.event.calendar_id;
    let id = u.store.add_event(&EventDraft { guests: vec![Guest { email: "bo@test.dev".into(), name: "Bo".into(), answer: Answer::Waiting, organizer: false }, Guest { email: "me@test.dev".into(), name: String::new(), answer: Answer::Yes, organizer: true }], ..draft(k, "Lunch", t + H) }).unwrap();
    u.refresh(&s);
    assert_eq!(u.store.guest_mail(k, Some(id)).unwrap(), GuestMail::Ugot);
    let l = u.find("Lunch");
    u.store.change_event(id, l.original_start, Scope::All, &EventDraft { title: "Dinner".into(), ..l.event }).unwrap();
    u.refresh(&s);
    assert!(d.lock().unwrap().text("Dinner").contains("bo@test.dev"));
    u.store.remove_event(id, l.original_start, Scope::All).unwrap();
    u.refresh(&s);
    { let d = d.lock().unwrap(); assert_eq!((d.mailed.len(), d.files.len()), (0, 1)); }
    // Only after the button that says it.
    u.store.change_event_and_tell(o.event_id, o.original_start, Scope::All, &EventDraft { title: "Other".into(), ..o.event }).unwrap();
    u.refresh(&s);
    assert_eq!(d.lock().unwrap().mailed.len(), 1);
}

#[test]
fn caldav_the_password_goes_nowhere_else() {
    let other = Web::start(|_| res(207, format!("{DAV}</D:multistatus>")));
    let answer = |href: &str| format!("{DAV}<D:response><D:href>/</D:href><D:propstat><D:prop>{href}</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response></D:multistatus>");
    let at = |url: String| CalendarServer { url, host: "x".into(), name: String::new(), help: String::new() };
    // Another place to sign in, to find the calendars, or by a redirect: none of them sees the password.
    let away = [other.url("/who/"), other.url("/home/"), other.url("/moved/")];
    let pages = [(away[0].clone(), String::new()), ("/me/".to_string(), away[1].clone())];
    for (principal, home) in pages {
        let w = { let (principal, home) = (principal.clone(), home.clone()); Web::start(move |q| res(207, if q.body.contains("home-set") { answer(&format!("<C:calendar-home-set><D:href>{home}</D:href></C:calendar-home-set>")) } else { answer(&format!("<D:current-user-principal><D:href>{principal}</D:href></D:current-user-principal>")) })) };
        let e = block_on(plain().engine.add_caldav(at(w.url("/dav/")), None, "me".into(), Some("pw".into()))).unwrap_err();
        assert!(e.to_string().contains("another one"), "{e}");
    }
    let to = away[2].clone();
    let w = Web::start(move |_| res(302, "").head("Location", to.clone()));
    let e = block_on(plain().engine.add_caldav(at(w.url("/dav/")), None, "me".into(), Some("pw".into()))).unwrap_err();
    assert!(e.to_string().contains("another one"), "{e}");
    assert_eq!(other.count(|_| true), 0);
}

#[test]
fn the_password_of_a_mail_account_is_only_for_its_own_provider() {
    let u = plain();
    let account = |host: &str, auth| u.store.save_account(NewAccount { email: format!("me@{host}"), name: String::new(), provider: Provider::Imap, auth, settings: ServerSettings::imap(Endpoint { host: host.into(), port: 993, security: Security::Tls, trusted: None }, Endpoint { host: host.into(), port: 465, security: Security::Tls, trusted: None }, "me") }).unwrap();
    let (real, fake, token) = (account("imap.fastmail.com", AuthKind::Password), account("imap.fastmail.com.evil.dev", AuthKind::Password), account("imap.gmx.com", AuthKind::OAuth));
    let s = u.engine.calendar_server_of(real.id).unwrap().unwrap();
    assert_eq!(s.host, "caldav.fastmail.com");
    for a in [&fake, &token] { assert!(u.engine.calendar_server_of(a.id).unwrap().is_none()) }
    let evil = CalendarServer { url: "https://evil.dev/".into(), ..s.clone() };
    for (server, id) in [(evil, Some(real.id)), (s.clone(), Some(fake.id)), (s.clone(), Some(token.id)), (s, None)] { assert!(matches!(block_on(u.engine.add_caldav(server, id, "me".into(), None)), Err(Error::Invalid(_)))) }
    assert!(u.store.calendar_sources().unwrap().is_empty());
}

// ----------------------------------------------------------------- a calendar behind an address

#[test]
fn a_shared_link_is_read_and_stays_a_secret() {
    let t = mon() + 9 * H;
    let text = Arc::new(Mutex::new((1, event("a@x", "Match", t, "RRULE:FREQ=DAILY;COUNT=2\r\n"), 200)));
    let w = { let text = text.clone(); Web::start(move |q| { let x = text.lock().unwrap(); let tag = format!("\"{}\"", x.0); if q.path == "/old" { return res(302, "").head("Location", "/secret.ics") } if q.head("if-none-match") == tag { return res(304, "") } res(x.2, x.1.clone()).head("ETag", tag) }) };
    let u = ugot(Services { system: System(None), any_address: true, ..Services::default() });
    let s = block_on(u.engine.add_calendar_link(w.url("/old"), "Club".into())).unwrap();
    assert_eq!(u.week(), at(&[("Match", 9 * H), ("Match", D + 9 * H)]));
    assert!(!format!("{:?} {:?}", u.store.calendar_sources().unwrap(), u.store.calendars().unwrap()).contains("/old") && !u.store.calendars().unwrap()[1].writable);
    assert!(u.store.add_event(&draft(u.calendar("Club"), "x", t)).is_err());
    assert!(block_on(u.engine.add_calendar_link(w.url("/old"), String::new())).is_err(), "twice the same");
    u.refresh(&s);
    assert_eq!(u.week().len(), 2);
    *text.lock().unwrap() = (2, event("b@x", "Party", t, ""), 200);
    u.refresh(&s);
    assert_eq!(u.week(), at(&[("Party", 9 * H)]));
    // What is no calendar takes nothing away, and errors never tell the address.
    for (body, status) in [("<html>Sign in</html>", 200), ("", 404), ("", 500)] {
        *text.lock().unwrap() = (3, body.into(), status);
        let e = block_on(u.engine.refresh_calendars(s.id)).unwrap_err().to_string();
        assert!(!e.contains("/old") && !e.contains("secret") && u.week().len() == 1, "{e}");
    }
}

#[test]
fn a_link_never_leads_into_the_house() {
    let w = Web::start(|_| res(200, ""));
    let u = plain();
    for a in [w.url("/a.ics"), format!("https://127.0.0.1:{}/a.ics", w.port), "https://localhost/a.ics".into(), "http://example.com/a.ics".into(), "https://printer.local/a.ics".into(), "https://[::1]/a.ics".into(), "file:///etc/hosts".into(), "hello".into(), String::new()] { assert!(matches!(block_on(u.engine.add_calendar_link(a.clone(), String::new())), Err(Error::Invalid(_))), "{a}") }
    assert!(w.count(|_| true) == 0 && u.store.calendar_sources().unwrap().is_empty());
}

// ----------------------------------------------------------------- Google

#[derive(Default)]
struct Goo { n: u64, events: BTreeMap<String, Value>, /// Who was mailed, and requests that did not say whom to mail.
    mailed: Vec<String>, unsaid: usize, scope: String, owner: String, tokens: usize, refuses: Option<(u16, &'static str)>, drops: bool, forgets: bool, /// How it takes the wish for a meeting: at once, a moment later, or not at all.
    meets: Meets }
#[derive(Default, Clone, Copy, PartialEq)]
enum Meets { #[default] Now, Later, Never, Refuses }
const LIST: &str = "https://www.googleapis.com/auth/calendar.calendarlist.readonly";
const EVENTS: &str = "https://www.googleapis.com/auth/calendar.events";
fn goo() -> Goo { Goo { scope: format!("{LIST} {EVENTS}"), owner: "me@test.dev".into(), ..Goo::default() } }
impl Goo {
    fn put(&mut self, id: &str, mut v: Value) -> Value { self.n += 1; v["id"] = id.into(); v["etag"] = format!("\"{}\"", self.n).into(); v["_n"] = self.n.into(); if v["iCalUID"].is_null() { v["iCalUID"] = format!("{id}@google.com").into() } if v["status"].is_null() { v["status"] = "confirmed".into() } self.events.insert(id.into(), v.clone()); v }
    fn titled(&self, t: &str) -> Value { self.events.values().find(|e| e["summary"] == t).unwrap_or_else(|| panic!("no {t}: {:?}", self.events)).clone() }
}
fn iso(ms: i64) -> String { let s = stamp(ms); format!("{}-{}-{}T{}:{}:{}Z", &s[..4], &s[4..6], &s[6..8], &s[9..11], &s[11..13], &s[13..]) }
fn gev(title: &str, start: i64) -> Value { json!({ "summary": title, "start": { "dateTime": iso(start), "timeZone": "UTC" }, "end": { "dateTime": iso(start + H), "timeZone": "UTC" }, "reminders": { "useDefault": true }, "organizer": { "email": "me@test.dev", "self": true }, "extendedProperties": { "private": { "other": "app" } } }) }
fn merge(a: &mut Value, b: &Value) { if let (Some(m), Some(n)) = (a.as_object_mut(), b.as_object()) { for (k, v) in n { if v.is_null() { m.remove(k); } else if v.is_object() && m.get(k).is_some_and(Value::is_object) { merge(m.get_mut(k).unwrap(), v) } else { let mut v = v.clone(); if let Some(o) = v.as_object_mut() { o.retain(|_, x| !x.is_null()) } m.insert(k.clone(), v); } } } }
/// What Google makes of the meeting in a request. Without the version it does not look at it.
fn conference(g: &Goo, q: &Req) -> Result<Value, Res> {
    let mut b = q.json();
    if q.param("conferenceDataVersion").as_deref() != Some("1") { b.as_object_mut().unwrap().remove("conferenceData"); return Ok(b) }
    let c = b["conferenceData"].take();
    let link = format!("https://meet.google.com/abc-{}", g.n);
    b["conferenceData"] = c.clone();
    if c.is_null() { b["hangoutLink"] = Value::Null; return Ok(b) }
    if g.meets == Meets::Refuses { return Err(js(400, json!({ "error": { "message": "said: invalidConference", "errors": [{ "reason": "invalid" }] } }))) }
    if !c["createRequest"].is_object() { b["hangoutLink"] = c["entryPoints"][0]["uri"].clone(); return Ok(b) }
    assert!(c["createRequest"]["conferenceSolutionKey"]["type"] == "hangoutsMeet" && c["createRequest"]["requestId"].as_str().unwrap().len() > 10);
    let state = |s: &str| json!({ "createRequest": { "requestId": "r", "status": { "statusCode": s } } });
    match g.meets {
        Meets::Now => { b["conferenceData"] = state("success"); b["conferenceData"]["conferenceId"] = "abc".into(); b["conferenceData"]["entryPoints"] = json!([{ "entryPointType": "video", "uri": link }]); b["hangoutLink"] = link.into() }
        Meets::Later => b["conferenceData"] = state("pending"),
        _ => b["conferenceData"] = state("failure"),
    }
    Ok(b)
}
fn google(g: &Mutex<Goo>, q: &Req) -> Res {
    let mut g = g.lock().unwrap();
    let err = |s: u16, why: &str| js(s, json!({ "error": { "code": s, "message": format!("said: {why}"), "errors": [{ "reason": why }] } }));
    if q.path == "/token" { g.tokens += 1; return js(200, json!({ "access_token": format!("access-{}", g.tokens), "expires_in": 3600, "refresh_token": "refresh-1", "scope": g.scope })) }
    if q.head("authorization") != format!("Bearer access-{}", g.tokens) { return err(401, "authError") }
    let path = q.plain();
    if path == "/cal/users/me/calendarList" { return js(200, json!({ "items": [{ "id": g.owner, "summary": g.owner, "summaryOverride": "Me", "primary": true, "accessRole": "owner", "backgroundColor": "#112233" }, { "id": "team", "summary": "Team", "accessRole": "reader" }, { "id": "busy", "summary": "Busy", "accessRole": "freeBusyReader" }] })) }
    let p: Vec<&str> = path.trim_start_matches("/cal/calendars/").split('/').collect();
    if p[0] != g.owner { return js(200, json!({ "items": [], "nextSyncToken": "s0" })) }
    if q.method != "GET" {
        match q.param("sendUpdates").as_deref() { Some("all") => { let who: Vec<String> = q.json()["attendees"].as_array().cloned().or_else(|| p.get(2).and_then(|i| g.events.get(*i)?["attendees"].as_array().cloned())).unwrap_or_default().iter().map(|a| a["email"].as_str().unwrap().into()).collect(); g.mailed.extend(who) } Some("none") => {} _ => g.unsaid += 1 }
        if let Some((s, why)) = g.refuses { return err(s, why) }
    }
    match (q.method.as_str(), &p[2..]) {
        ("GET", []) => {
            let since: u64 = match q.param("syncToken") { Some(_) if std::mem::take(&mut g.forgets) => return err(410, "fullSyncRequired"), Some(s) => s[1..].parse().unwrap(), None => 0 };
            // In pages of two.
            let from: u64 = q.param("pageToken").map_or(since, |p| p.parse().unwrap());
            let mut all: Vec<&Value> = g.events.values().filter(|e| e["_n"].as_u64().unwrap() > from).collect();
            all.sort_by_key(|e| e["_n"].as_u64());
            let mut v = json!({ "items": all.iter().take(2).collect::<Vec<_>>(), "defaultReminders": [{ "method": "popup", "minutes": 10 }, { "method": "email", "minutes": 60 }] });
            if all.len() > 2 { v["nextPageToken"] = all[1]["_n"].to_string().into() } else { v["nextSyncToken"] = format!("s{}", g.n).into() }
            js(200, v)
        }
        ("POST", []) => {
            let id = q.json()["id"].as_str().unwrap().to_string();
            assert!(id.len() >= 5 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'v').contains(&b)), "{id}");
            if g.events.contains_key(&id) { return err(409, "duplicate") }
            let mut v = json!({ "organizer": { "email": g.owner, "self": true } });
            merge(&mut v, &match conference(&g, q) { Ok(b) => b, Err(no) => return no });
            let v = g.put(&id, v);
            if std::mem::take(&mut g.drops) { return res(503, "") }
            js(200, v)
        }
        ("GET", [id, "instances"]) => {
            let at = q.param("originalStart").unwrap();
            // A series of whole days.
            if !at.contains('T') { let name = format!("{id}_{}", at.replace('-', "")); return js(200, json!({ "items": [g.events.get(&name).cloned().unwrap_or_else(|| { let mut v = g.events[*id].clone(); let m = v.as_object_mut().unwrap(); m.remove("recurrence"); let end = &iso(zones::rfc3339(&format!("{at}T00:00:00Z")).unwrap() + D)[..10]; for (k, x) in [("id", json!(name)), ("recurringEventId", json!(id)), ("originalStartTime", json!({ "date": at })), ("start", json!({ "date": at })), ("end", json!({ "date": end }))] { m.insert(k.into(), x); } v })] })) }
            let name = format!("{id}_{}", at.replace(['-', ':'], ""));
            js(200, json!({ "items": [g.events.get(&name).cloned().unwrap_or_else(|| { let mut v = g.events[*id].clone(); let m = v.as_object_mut().unwrap(); m.remove("recurrence"); let ms: i64 = zones::rfc3339(&at).unwrap(); m.insert("id".into(), name.clone().into()); m.insert("recurringEventId".into(), (*id).into()); m.insert("originalStartTime".into(), json!({ "dateTime": at })); let was = g.events[*id].clone(); let long = |k: &str| was[k]["dateTime"].as_str().and_then(zones::rfc3339).unwrap(); let long = long("end") - long("start"); m.insert("start".into(), json!({ "dateTime": at, "timeZone": was["start"]["timeZone"] })); m.insert("end".into(), json!({ "dateTime": iso(ms + long), "timeZone": was["end"]["timeZone"] })); v })] }))
        }
        ("GET", [id]) if g.meets == Meets::Later && g.events.get(*id).is_some_and(|e| e["conferenceData"]["createRequest"]["status"]["statusCode"] == "pending") => {
            let mut v = g.events[*id].clone();
            merge(&mut v, &json!({ "hangoutLink": "https://meet.google.com/late", "conferenceData": { "createRequest": { "status": { "statusCode": "success" } } } }));
            js(200, g.put(id, v))
        }
        ("GET", [id]) => match g.events.get(*id) { Some(e) => js(200, e.clone()), None => err(404, "notFound") },
        (m @ ("PATCH" | "DELETE"), [id]) => {
            let old = g.events.get(*id).cloned();
            if old.as_ref().is_some_and(|o| o["status"] == "cancelled") && m == "DELETE" { return err(410, "deleted") }
            if let (Some(o), false) = (&old, q.head("if-match").is_empty()) { if o["etag"] != q.head("if-match") { return err(412, "conditionNotMet") } }
            // A time of a series that never differed has no entry yet.
            let mut v = match (old, id.split_once('_')) { (Some(o), _) => o, (None, Some((of, at))) if !at.contains('T') => { let mut v = g.events[of].clone(); let at = format!("{}-{}-{}", &at[..4], &at[4..6], &at[6..8]); let end = &iso(zones::rfc3339(&format!("{at}T00:00:00Z")).unwrap() + D)[..10]; let m = v.as_object_mut().unwrap(); m.remove("recurrence"); for (k, x) in [("recurringEventId", json!(of)), ("originalStartTime", json!({ "date": at })), ("start", json!({ "date": at })), ("end", json!({ "date": end }))] { m.insert(k.into(), x); } v } (None, Some((of, at))) => { let mut v = g.events[of].clone(); let at = format!("{}-{}-{}T{}:{}:{}Z", &at[..4], &at[4..6], &at[6..8], &at[9..11], &at[11..13], &at[13..15]); v.as_object_mut().unwrap().remove("recurrence"); v["recurringEventId"] = of.into(); let ms: i64 = zones::rfc3339(&at).unwrap(); let long = |k: &str| v[k]["dateTime"].as_str().and_then(zones::rfc3339); if let (Some(a), Some(b)) = (long("start"), long("end")) { v["start"]["dateTime"] = iso(ms).into(); v["end"]["dateTime"] = iso(ms + b - a).into() } v["originalStartTime"] = json!({ "dateTime": at }); v } _ => return err(404, "notFound") };
            if m == "DELETE" {
                // All its times go with it.
                for e in g.events.iter_mut().filter(|e| e.1["recurringEventId"] == *id) { e.1["status"] = "cancelled".into() }
                v["status"] = "cancelled".into(); g.put(id, v); return if std::mem::take(&mut g.drops) { res(503, "") } else { res(204, "") } }
            merge(&mut v, &match conference(&g, q) { Ok(b) => b, Err(no) => return no });
            js(200, g.put(id, v))
        }
        x => panic!("{x:?}"),
    }
}
fn google_server(g: Goo) -> (Web, Arc<Mutex<Goo>>) { let g = Arc::new(Mutex::new(g)); let h = g.clone(); (Web::start(move |q| google(&h, q)), g) }
fn with_google(w: &Web) -> (Ugot, i64) {
    let mut s = Services { system: System(None), google_calendar: w.url("/cal/"), ..Services::default() };
    (s.google.auth_url, s.google.token_url) = (w.url("/auth"), w.url("/token"));
    let u = ugot(s);
    let e = |port| Endpoint::new("127.0.0.1", port, Security::Tls);
    let a = u.store.save_account(NewAccount { email: "me@test.dev".into(), name: String::new(), provider: Provider::Google, auth: AuthKind::OAuth, settings: ServerSettings::imap(e(1), e(1), "me@test.dev") }).unwrap();
    (u, a.id)
}
/// What the user does in the browser.
fn sign_in(u: &Ugot, account: i64) -> Result<Source, Error> {
    let f = u.engine.begin_calendar_oauth(account).unwrap();
    browser(&f.url);
    block_on(f.finish())
}
fn browser(url: &str) {
    let q: BTreeMap<String, String> = url::Url::parse(url).unwrap().query_pairs().into_owned().collect();
    let mut c = TcpStream::connect(("127.0.0.1", url::Url::parse(&q["redirect_uri"]).unwrap().port().unwrap())).unwrap();
    write!(c, "GET /?state={}&code=abc HTTP/1.1\r\nHost: x\r\n\r\n", q["state"]).unwrap();
    let mut s = String::new();
    c.read_to_string(&mut s).unwrap();
}

#[test]
fn google_asks_for_two_permissions_and_says_which_one_is_missing() {
    let (w, g) = google_server(goo());
    let (u, a) = with_google(&w);
    let f = u.engine.begin_calendar_oauth(a).unwrap();
    let url = url::Url::parse(&f.url).unwrap();
    assert_eq!(url.query_pairs().find(|q| q.0 == "scope").unwrap().1, format!("{LIST} {EVENTS}"));
    drop(f);
    for (scope, missing, there) in [(LIST, "view and edit your events", "list of your calendars"), (EVENTS, "list of your calendars", "view and edit"), ("openid", "view and edit your events", "\0")] {
        g.lock().unwrap().scope = scope.into();
        let e = sign_in(&u, a).unwrap_err().to_string();
        assert!(e.contains(missing) && !e.contains(there), "{e}");
    }
    g.lock().unwrap().scope = format!("{LIST} {EVENTS}");
    g.lock().unwrap().owner = "someone@else.dev".into();
    assert!(sign_in(&u, a).unwrap_err().to_string().contains("someone@else.dev"));
    assert!(u.store.calendar_sources().unwrap().is_empty());
    // A build without the switch does not even open the browser.
    let off = Ugot { engine: Engine::start_with(u.store.clone(), u.secrets.clone(), Config { google: Some(OAuthClient { id: "client-1".into(), secret: None }), google_calendar: false, ..Config::default() }, Services { system: System(None), ..Services::default() }).unwrap(), store: u.store.clone(), secrets: u.secrets.clone() };
    assert!(!off.engine.can_connect_calendar(Provider::Google) && u.engine.can_connect_calendar(Provider::Google) && off.engine.begin_calendar_oauth(a).is_err());
}

#[test]
fn google_in_both_directions() {
    let t = mon() + 9 * H;
    let (w, g) = google_server(goo());
    { let mut g = g.lock().unwrap();
      g.put("dent", gev("Dentist", t));
      let mut v = gev("Walk", t - 14 * D); v["recurrence"] = json!(["RRULE:FREQ=DAILY", format!("EXDATE:{}Z", stamp(t + 6 * D))]); g.put("walk", v);
      let mut v = gev("Run", t + D + H); v["recurringEventId"] = "walk".into(); v["originalStartTime"] = json!({ "dateTime": iso(t + D) }); g.put("walk_x", v);
      g.put("walk_y", json!({ "status": "cancelled", "recurringEventId": "walk", "originalStartTime": { "dateTime": iso(t + 2 * D) } }));
      let mut v = gev("Trip", 0); v["start"] = json!({ "date": iso(t + 3 * D)[..10] }); v["end"] = json!({ "date": iso(t + 5 * D)[..10] }); g.put("trip", v);
      let mut v = gev("Home", t); v["eventType"] = "workingLocation".into(); g.put("where", v); }
    let (u, a) = with_google(&w);
    let s = sign_in(&u, a).unwrap();
    let start = at(&[("Dentist", 9 * H), ("Walk", 9 * H), ("Run", D + 10 * H), ("Trip", 3 * D), ("Walk", 3 * D + 9 * H), ("Walk", 4 * D + 9 * H), ("Walk", 5 * D + 9 * H)]);
    assert_eq!(u.week(), start);
    assert_eq!(u.find("Dentist").event.alerts, [10]);
    let names: Vec<_> = u.store.calendars().unwrap().into_iter().skip(1).map(|c| (c.name, c.writable)).collect();
    assert_eq!(names, [("Me".to_string(), true), ("Team".to_string(), false)]);
    // Forgotten there, and an access that ran out.
    { let mut g = g.lock().unwrap(); g.forgets = true; g.tokens += 1; g.put("call", gev("Call", t + 2 * H)); }
    u.refresh(&s);
    assert_eq!(u.week().len(), start.len() + 1);
    { let mut g = g.lock().unwrap(); g.put("call", json!({ "status": "cancelled" })); }
    u.refresh(&s);
    assert_eq!(u.week(), start);

    w.forget();
    let k = u.calendar("Me");
    let guest = |m: &str| Guest { email: m.into(), name: String::new(), answer: Answer::Waiting, organizer: false };
    let id = u.store.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=4".into(), zone: "Europe/Berlin".into(), alerts: vec![5], guests: vec![guest("ann@test.dev")], ..draft(k, "Class", t + 4 * H) }).unwrap();
    let o = u.find("Dentist");
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { title: "Doctor".into(), ..o.event }).unwrap();
    u.refresh(&s);
    let v = g.lock().unwrap().titled("Doctor");
    assert!(v["extendedProperties"]["private"]["other"] == "app" && v["reminders"]["useDefault"] == true);
    // Only what was changed goes up.
    assert_eq!(w.seen.lock().unwrap().iter().filter(|r| r.method == "PATCH").map(|r| r.json()).collect::<Vec<_>>(), [json!({ "summary": "Doctor" })]);
    let v = g.lock().unwrap().titled("Class");
    assert_eq!((&v["recurrence"], &v["start"]["timeZone"], &v["attendees"], &v["reminders"]["overrides"]), (&json!(["RRULE:FREQ=DAILY;COUNT=4"]), &json!("Europe/Berlin"), &Value::Null, &json!([{ "method": "popup", "minutes": 5 }])));
    assert_eq!(u.find("Class").event.guests.iter().filter(|g| g.email == "ann@test.dev").count(), 1);
    let on = |title: &str, day: i64| { let m = mon(); u.store.occurrences(m + day * D, m + (day + 1) * D).unwrap().into_iter().find(|o| o.event.title == title).unwrap() };
    let o = on("Class", 1);
    u.store.change_event(id, o.original_start, Scope::This, &EventDraft { title: "Exam".into(), ..o.event }).unwrap();
    let o = on("Class", 2);
    u.store.remove_event(id, o.original_start, Scope::This).unwrap();
    let o = on("Trip", 3);
    u.store.remove_event(o.event_id, o.original_start, Scope::All).unwrap();
    u.refresh(&s);
    let now = u.week();
    assert!(now.contains(&("Exam".into(), D + 13 * H)) && !now.iter().any(|e| e.0 == "Trip") && now.iter().filter(|e| e.0 == "Class").count() == 2, "{now:?}");
    { let g = g.lock().unwrap(); assert!(g.titled("Exam")["recurringEventId"] == v["id"] && g.titled("Trip")["status"] == "cancelled"); assert_eq!((g.unsaid, g.mailed.len()), (0, 0)); }
    // The same from nothing on another computer, but for the guests that Google was never told.
    let (v, a) = with_google(&w);
    sign_in(&v, a).unwrap();
    let sorted = |mut v: Vec<(String, i64)>| { v.sort_by_key(|e| (e.1, e.0.clone())); v };
    assert_eq!(sorted(v.week()), sorted(now));
}

#[test]
fn google_mails_guests_only_after_the_button() {
    let t = mon() + 9 * H;
    let (w, g) = google_server(goo());
    let mut v = gev("Meeting", t);
    v["attendees"] = json!([{ "email": "me@test.dev", "self": true, "organizer": true, "responseStatus": "accepted" }, { "email": "bo@test.dev", "responseStatus": "accepted", "comment": "late" }]);
    g.lock().unwrap().put("meet", v);
    let (u, a) = with_google(&w);
    let s = sign_in(&u, a).unwrap();
    let k = u.calendar("Me");
    let guests = vec![Guest { email: "ann@test.dev".into(), name: "Ann".into(), answer: Answer::Waiting, organizer: false }];
    assert_eq!(u.store.guest_mail(k, None).unwrap(), GuestMail::Service);
    // An answer that got lost: the second try still says it.
    g.lock().unwrap().drops = true;
    u.store.add_event_and_tell(&EventDraft { guests, ..draft(k, "Party", t + H) }).unwrap();
    let _ = block_on(u.engine.refresh_calendars(s.id));
    u.until("the upload", |u| { let _ = block_on(u.engine.refresh_calendars(s.id)); u.store.source_uploads(s.id).unwrap() == 0 });
    { let g = g.lock().unwrap(); assert!(g.mailed.iter().any(|m| m == "ann@test.dev") && g.titled("Party")["attendees"][0]["email"].is_string() && g.unsaid == 0); }
    assert_eq!(g.lock().unwrap().events.len(), 2);
    g.lock().unwrap().mailed.clear();
    let o = u.find("Meeting");
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { place: "Main St".into(), ..o.event }).unwrap();
    u.refresh(&s);
    { let g = g.lock().unwrap(); let v = g.titled("Meeting"); assert!(g.mailed.is_empty() && v["location"] == "Main St" && v["attendees"][1]["comment"] == "late"); }
    let o = u.find("Meeting");
    u.store.remove_event_and_tell(o.event_id, o.original_start, Scope::All).unwrap();
    u.refresh(&s);
    let g = g.lock().unwrap();
    assert!(g.mailed.contains(&"bo@test.dev".to_string()) && g.unsaid == 0);
}

#[test]
fn google_wins_and_refusals_are_told() {
    let t = mon() + 9 * H;
    let (w, g) = google_server(goo());
    g.lock().unwrap().put("dent", gev("Dentist", t));
    let (u, a) = with_google(&w);
    let s = sign_in(&u, a).unwrap();
    let mut e = u.store.subscribe();
    let edit = |title: &str, to: &str| { let o = u.find(title); u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { title: to.into(), ..o.event }).unwrap(); };
    let mut v = gev("Dentist", t); v["guestsCanModify"] = "yes".into();
    g.lock().unwrap().put("dent", v);
    edit("Dentist", "Mine");
    u.refresh(&s);
    { let v = g.lock().unwrap().titled("Mine"); assert!(v["guestsCanModify"] == "yes" && alerts(&mut e).is_empty()); }
    g.lock().unwrap().put("dent", gev("Theirs", t));
    edit("Mine", "Mine 2");
    u.refresh(&s);
    assert!(u.week() == at(&[("Theirs", 9 * H)]) && alerts(&mut e)[0].contains("Mine 2"));
    // Too much at once is no refusal.
    g.lock().unwrap().refuses = Some((403, "rateLimitExceeded"));
    edit("Theirs", "Mine 3");
    assert!(matches!(block_on(u.engine.refresh_calendars(s.id)), Err(Error::Busy(_))));
    assert!(u.week() == at(&[("Mine 3", 9 * H)]) && u.store.source_uploads(s.id).unwrap() == 1 && alerts(&mut e).is_empty());
    g.lock().unwrap().refuses = Some((403, "forbiddenForNonOrganizer"));
    u.until("the refusal", |u| block_on(u.engine.refresh_calendars(s.id)).is_ok());
    assert!(u.week() == at(&[("Theirs", 9 * H)]) && alerts(&mut e)[0].contains("forbiddenForNonOrganizer"));
}

// ----------------------------------------------------------------- Microsoft

/// Mails guests with every change by the organizer, as Graph does.
#[derive(Default)]
struct Ms { n: u64, events: BTreeMap<String, Value>, mails: Vec<String>, scope: String, user: String, drops: bool, refuses: Option<u16>, /// A personal account, or one that says no to Teams.
    personal: bool, no_teams: bool, /// Single times survive when their series gets another rule or other hours.
    keeps: bool }
const CALS: &str = "https://graph.microsoft.com/Calendars.ReadWrite";
fn mev(title: &str, start: i64) -> Value { json!({ "subject": title, "start": { "dateTime": &iso(start)[..19], "timeZone": "UTC" }, "end": { "dateTime": &iso(start + H)[..19], "timeZone": "UTC" }, "isAllDay": false, "originalStartTimeZone": "UTC", "isOrganizer": true, "organizer": { "emailAddress": { "address": "me@test.dev", "name": "Me" } }, "attendees": [], "body": { "contentType": "text", "content": "" }, "location": { "displayName": "" }, "showAs": "busy", "isReminderOn": false, "reminderMinutesBeforeStart": 15, "type": "singleInstance" }) }
fn person(m: &str, a: &str) -> Value { json!({ "type": "required", "status": { "response": a }, "emailAddress": { "address": m, "name": m } }) }
fn ms(v: &Value) -> i64 { let z = zones::zone(v["timeZone"].as_str().unwrap()).unwrap(); zones::moment(zones::rfc3339(&format!("{}Z", &v["dateTime"].as_str().unwrap()[..19])).unwrap() / 1000, &z).unwrap() }
/// It says all times in UTC, and beside them the clocks that they were given by.
fn clocks(v: &mut Value) {
    for w in ["start", "end"] { let t = ms(&v[w]); if w == "start" { if let Some(z) = v[w]["timeZone"].as_str().filter(|z| *z != "UTC").map(String::from) { v["originalStartTimeZone"] = z.into() } } else if v[w]["timeZone"] != "UTC" || v["originalEndTimeZone"].is_null() { v["originalEndTimeZone"] = v[w]["timeZone"].clone() } v[w] = json!({ "dateTime": format!("{}.0000000", &iso(t)[..19]), "timeZone": "UTC" }) }
}
impl Ms {
    fn put(&mut self, id: &str, mut v: Value) -> Value { self.n += 1; v["id"] = id.into(); v["changeKey"] = format!("k{}", self.n).into(); if v["iCalUId"].is_null() { v["iCalUId"] = format!("ical-{id}").into() }
        clocks(&mut v);
        if v["type"].is_null() || v["type"] == "singleInstance" || v["type"] == "seriesMaster" { v["type"] = if v["recurrence"].is_object() { "seriesMaster" } else { "singleInstance" }.into() }
        self.events.insert(id.into(), v.clone()); v }
    fn titled(&self, t: &str) -> Value { self.events.values().chain(self.events.values().flat_map(|e| e["exceptionOccurrences"].as_array().into_iter().flatten())).find(|e| e["subject"] == t).unwrap_or_else(|| panic!("no {t}")).clone() }
    fn mail(&mut self, v: &Value) { let n = v["attendees"].as_array().map_or(0, Vec::len); if v["isOrganizer"] == true && n > 0 { self.mails.push(format!("{}: {n}", v["subject"].as_str().unwrap())) } }
}
/// One time of a series: `master~2026-01-01`.
fn occurrence(g: &Ms, id: &str) -> Option<Value> {
    let (of, day) = id.split_once('~')?;
    let m = g.events.get(of)?;
    if let Some(x) = m["exceptionOccurrences"].as_array().into_iter().flatten().find(|x| x["id"] == id) { return Some(x.clone()) }
    let oid = format!("OID.{of}.{day}");
    if m["cancelledOccurrences"].as_array().into_iter().flatten().any(|c| c == oid.as_str()) { return None }
    let z = zones::zone(m["originalStartTimeZone"].as_str().unwrap()).unwrap();
    let first = zones::local(ms(&m["start"]), &z);
    let at = zones::rfc3339(&format!("{day}T00:00:00Z")).unwrap() / 1000 + first.rem_euclid(86_400);
    if at < first { return None }
    let start = zones::moment(at, &z).unwrap();
    let mut v = m.clone();
    for k in ["recurrence", "exceptionOccurrences", "cancelledOccurrences"] { v.as_object_mut().unwrap().remove(k); }
    let long = ms(&m["end"]) - ms(&m["start"]);
    merge(&mut v, &json!({ "id": id, "type": "occurrence", "occurrenceId": oid, "originalStart": iso(start), "seriesMasterId": of, "start": { "dateTime": format!("{}.0000000", &iso(start)[..19]) }, "end": { "dateTime": format!("{}.0000000", &iso(start + long)[..19]) } }));
    Some(v)
}
/// Microsoft makes the meeting, writes into the notes how to join, and does not take it off again.
fn teams(g: &Ms, v: &mut Value, was: &Value) {
    if was["isOnlineMeeting"] == true { v["isOnlineMeeting"] = true.into(); v["body"] = was["body"].clone(); return }
    if v["isOnlineMeeting"] != true { return }
    assert_eq!(v["onlineMeetingProvider"], "teamsForBusiness");
    if g.personal { v["isOnlineMeeting"] = false.into(); return }
    let link = format!("https://teams.microsoft.com/l/meetup-join/{}", g.n);
    v["body"] = json!({ "contentType": "text", "content": format!("{}\r\n____\r\nJoin: {link}", v["body"]["content"].as_str().unwrap_or_default()) });
    v["onlineMeeting"] = json!({ "joinUrl": link });
}
fn graph(g: &Mutex<Ms>, q: &Req) -> Res {
    let mut g = g.lock().unwrap();
    let err = |s: u16| js(s, json!({ "error": { "code": "ErrorX", "message": format!("said {s}") } }));
    if q.path == "/token" {
        use base64::{prelude::BASE64_URL_SAFE_NO_PAD, Engine as _};
        let b = |v: Value| BASE64_URL_SAFE_NO_PAD.encode(v.to_string());
        let id = format!("{}.{}.x", b(json!({ "alg": "RS256" })), b(json!({ "aud": "client-1", "iss": "https://login.microsoftonline.com/x/v2.0", "exp": now_ms() / 1000 + 3600, "email": g.user, "preferred_username": g.user, "sub": "1", "oid": "1", "tid": "x" })));
        return js(200, json!({ "access_token": "access", "expires_in": 3600, "refresh_token": "refresh-1", "scope": g.scope, "id_token": id }))
    }
    assert!(q.head("authorization") == "Bearer access" && q.head("prefer").contains("ImmutableId"));
    let path = q.plain();
    let p: Vec<&str> = path.trim_start_matches("/me/").split('/').collect();
    if q.method != "GET" { if let Some(s) = g.refuses { return err(s) } if g.no_teams && q.body.contains("isOnlineMeeting") { return err(400) } }
    match (q.method.as_str(), &p[..]) {
        ("GET", ["calendars"]) => js(200, json!({ "value": [{ "id": "cal", "name": "Calendar MS", "hexColor": "", "canEdit": true }, { "id": "hol", "name": "Holidays", "hexColor": "#AABBCC", "canEdit": false }] })),
        ("GET", ["calendars", "cal", "events"]) => {
            // In pages of two, and never with the times of a series.
            let from: usize = q.param("skip").map_or(0, |s| s.parse().unwrap());
            let all: Vec<Value> = g.events.values().cloned().map(|mut v| { for k in ["exceptionOccurrences", "cancelledOccurrences"] { v.as_object_mut().unwrap().remove(k); } v }).collect();
            let mut v = json!({ "value": all.iter().skip(from).take(2).collect::<Vec<_>>() });
            if all.len() > from + 2 { v["@odata.nextLink"] = format!("http://{}{}?skip={}", q.head("host"), path, from + 2).into() }
            js(200, v)
        }
        ("GET", ["calendars", _, "events"]) => js(200, json!({ "value": [] })),
        ("POST", ["calendars", "cal", "events"]) => {
            let b = q.json();
            if let Some(v) = g.events.values().find(|e| !e["transactionId"].is_null() && e["transactionId"] == b["transactionId"]) { return js(201, v.clone()) }
            let mut v = mev("", 0);
            merge(&mut v, &b);
            teams(&g, &mut v, &Value::Null);
            let id = format!("new{}", g.n);
            let v = g.put(&id, v);
            g.mail(&v);
            if std::mem::take(&mut g.drops) { return err(503) }
            js(201, v)
        }
        ("GET", ["events", id]) => match g.events.get(*id).cloned().or_else(|| occurrence(&g, id)) {
            Some(mut v) => { if q.param("$expand").is_none() { for k in ["exceptionOccurrences", "cancelledOccurrences"] { v.as_object_mut().unwrap().remove(k); } } js(200, v) }
            None => err(404),
        },
        ("GET", ["events", id, "instances"]) => {
            let at = |k: &str| zones::rfc3339(&format!("{}Z", q.param(k).unwrap())).unwrap();
            let (from, to) = (at("startDateTime"), at("endDateTime"));
            let days = (from.div_euclid(D) - 1..=to.div_euclid(D) + 1).filter_map(|d| occurrence(&g, &format!("{id}~{}", &iso(d * D)[..10]))).filter(|v| ms(&v["start"]) < to && ms(&v["end"]) > from);
            js(200, json!({ "value": days.collect::<Vec<_>>() }))
        }
        (m @ ("PATCH" | "DELETE"), ["events", id]) => {
            let Some(mut v) = g.events.get(*id).cloned().or_else(|| occurrence(&g, id)) else { return err(404) };
            if m == "PATCH" {
                let was = v.clone();
                merge(&mut v, &q.json());
                teams(&g, &mut v, &was);
                // [MS-ASCAL] 2.2.2.22: another rule or other hours of a series delete all its exceptions. Graph says nothing about it.
                if !g.keeps && !id.contains('~') && ["start", "end", "recurrence"].iter().any(|k| v[*k] != was[*k]) { for k in ["exceptionOccurrences", "cancelledOccurrences"] { v.as_object_mut().unwrap().remove(k); } }
            }
            g.mail(&v);
            if let Some((of, day)) = id.split_once('~') {
                let mut s = g.events[of].clone();
                let mut all = s["exceptionOccurrences"].as_array().cloned().unwrap_or_default();
                all.retain(|x| x["id"] != *id);
                if m == "PATCH" { v["type"] = "exception".into(); clocks(&mut v); all.push(v.clone()) } else { let mut c = s["cancelledOccurrences"].as_array().cloned().unwrap_or_default(); c.push(format!("OID.{of}.{day}").into()); s["cancelledOccurrences"] = c.into() }
                s["exceptionOccurrences"] = all.into();
                g.put(of, s);
            } else if m == "PATCH" { v = g.put(id, v) } else { g.events.remove(*id); }
            if m == "PATCH" { js(200, v) } else if std::mem::take(&mut g.drops) { err(503) } else { res(204, "") }
        }
        ("POST", ["events", id, verb]) => { let mut v = g.events[*id].clone(); v["responseStatus"] = json!({ "response": match *verb { "accept" => "accepted", "decline" => "declined", _ => "tentativelyAccepted" } }); if q.json()["sendResponse"] == true { g.mails.push(format!("{verb} to the organizer")) } if *verb == "decline" { g.events.remove(*id); } else { g.put(id, v); } res(202, "") }
        x => panic!("{x:?}"),
    }
}
fn with_ms(g: Ms) -> (Web, Arc<Mutex<Ms>>, Ugot, i64) {
    let g = Arc::new(Mutex::new(Ms { scope: format!("openid email profile {CALS}"), user: "me@test.dev".into(), ..g }));
    let w = { let g = g.clone(); Web::start(move |q| graph(&g, q)) };
    let (u, a) = on_ms(&w);
    (w, g, u, a)
}
fn on_ms(w: &Web) -> (Ugot, i64) {
    let mut s = Services { system: System(None), graph_calendar: w.url("/me/"), ..Services::default() };
    (s.microsoft.auth_url, s.microsoft.token_url) = (w.url("/auth"), w.url("/token"));
    let u = ugot(s);
    let e = |port| Endpoint::new("127.0.0.1", port, Security::Tls);
    let a = u.store.save_account(NewAccount { email: "me@test.dev".into(), name: String::new(), provider: Provider::Microsoft, auth: AuthKind::OAuth, settings: ServerSettings::imap(e(1), e(1), "me@test.dev") }).unwrap();
    (u, a.id)
}

#[test]
fn microsoft_signs_in_for_calendars_alone() {
    let (_w, g, u, a) = with_ms(Ms::default());
    let f = u.engine.begin_calendar_oauth(a).unwrap();
    assert_eq!(url::Url::parse(&f.url).unwrap().query_pairs().find(|q| q.0 == "scope").unwrap().1, format!("openid email profile offline_access {CALS}"));
    drop(f);
    g.lock().unwrap().scope = "openid email".into();
    assert!(sign_in(&u, a).unwrap_err().to_string().contains("access to your calendars"));
    { let mut g = g.lock().unwrap(); g.scope = "openid Calendars.ReadWrite".into(); g.user = "other@test.dev".into(); }
    assert!(sign_in(&u, a).unwrap_err().to_string().contains("other@test.dev"));
    g.lock().unwrap().user = "me@test.dev".into();
    sign_in(&u, a).unwrap();
    assert_eq!(u.store.calendars().unwrap().into_iter().skip(1).map(|c| (c.name, c.writable)).collect::<Vec<_>>(), [("Calendar MS".to_string(), true), ("Holidays".to_string(), false)]);
}

#[test]
fn microsoft_in_both_directions() {
    let t = mon() + 9 * H;
    let (w, g, u, a) = with_ms(Ms::default());
    { let mut g = g.lock().unwrap();
      g.put("dent", mev("Dentist", t));
      let mut v = mev("Walk", t - 14 * D); v["recurrence"] = json!({ "pattern": { "type": "daily", "interval": 1 }, "range": { "type": "endDate", "startDate": "2026-01-01", "endDate": &iso(t + 4 * D)[..10] } });
      v["cancelledOccurrences"] = json!([format!("OID.walk.{}", &iso(t + D)[..10])]);
      let mut x = mev("Run", t + 2 * D + H); x["id"] = format!("walk~{}", &iso(t + 2 * D)[..10]).into(); x["type"] = "exception".into(); x["occurrenceId"] = format!("OID.walk.{}", &iso(t + 2 * D)[..10]).into(); x["originalStart"] = iso(t + 2 * D).into();
      v["exceptionOccurrences"] = json!([x]); g.put("walk", v);
      let mut v = mev("Trip", t - 9 * H + 3 * D); v["isAllDay"] = true.into(); v["end"] = json!({ "dateTime": &iso(t - 9 * H + 5 * D)[..19], "timeZone": "UTC" }); g.put("trip", v); }
    let s = sign_in(&u, a).unwrap();
    assert_eq!(u.week(), at(&[("Dentist", 9 * H), ("Walk", 9 * H), ("Run", 2 * D + 10 * H), ("Trip", 3 * D), ("Walk", 3 * D + 9 * H), ("Walk", 4 * D + 9 * H)]));
    w.forget();
    u.refresh(&s);
    assert_eq!(w.count(|r| r.path.contains("/events/")), 0, "nothing new, nothing read");
    { let mut g = g.lock().unwrap(); g.events.remove("trip"); let mut v = g.events["dent"].clone(); v["subject"] = "Doctor".into(); g.put("dent", v); }
    u.refresh(&s);
    assert!(!u.week().iter().any(|e| e.0 == "Trip" || e.0 == "Dentist"));
    let k = u.calendar("Calendar MS");
    let id = u.store.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=4".into(), zone: "Europe/Berlin".into(), alerts: vec![5, 30], notes: "a\nb".into(), guests: vec![Guest { email: "ann@test.dev".into(), name: String::new(), answer: Answer::Waiting, organizer: false }], ..draft(k, "Class", t + 4 * H) }).unwrap();
    let o = u.find("Doctor");
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { place: "Main St".into(), ..o.event }).unwrap();
    w.forget();
    u.refresh(&s);
    assert_eq!(w.seen.lock().unwrap().iter().filter(|r| r.method == "PATCH").map(|r| r.json()).collect::<Vec<_>>(), [json!({ "location": { "displayName": "Main St" } })]);
    { let g = g.lock().unwrap(); let v = g.titled("Class"); assert!(v["originalStartTimeZone"] == "W. Europe Standard Time" && v["recurrence"]["range"]["numberOfOccurrences"] == 4 && v["reminderMinutesBeforeStart"] == 30 && v["attendees"] == json!([]) && v["body"]["content"] == "a\nb", "{v}"); }
    let on = |title: &str, day: i64| { let m = mon(); u.store.occurrences(m + day * D, m + (day + 1) * D).unwrap().into_iter().find(|o| o.event.title == title).unwrap() };
    let o = on("Class", 1);
    u.store.change_event(id, o.original_start, Scope::This, &EventDraft { title: "Exam".into(), ..o.event }).unwrap();
    let o = on("Class", 2);
    u.store.remove_event(id, o.original_start, Scope::This).unwrap();
    u.refresh(&s);
    let now = u.week();
    assert!(now.contains(&("Exam".into(), D + 13 * H)) && now.iter().filter(|e| e.0 == "Class").count() == 2, "{now:?}");
    { let g = g.lock().unwrap(); let v = g.titled("Class"); assert_eq!((v["cancelledOccurrences"].as_array().unwrap().len(), g.titled("Exam")["type"].as_str(), g.mails.len()), (1, Some("exception"), 0)); }
    // What Microsoft has no words for is refused, and nothing gets lost.
    let mut e = u.store.subscribe();
    u.store.add_event(&EventDraft { repeats: "FREQ=MONTHLY;BYMONTHDAY=1,15".into(), ..draft(k, "Rent", t) }).unwrap();
    u.refresh(&s);
    assert!(u.find("Rent").event.calendar_id != k && alerts(&mut e).len() == 1);
    let v = with_ms(Ms { events: g.lock().unwrap().events.clone(), n: 100, ..Ms::default() });
    sign_in(&v.2, v.3).unwrap();
    let sorted = |mut v: Vec<(String, i64)>| { v.retain(|e| e.0 != "Rent"); v.sort_by_key(|e| (e.1, e.0.clone())); v };
    assert_eq!(sorted(v.2.week()), sorted(u.week()));
}

#[test]
fn microsoft_mails_nobody_without_the_button() {
    let t = mon() + 9 * H;
    let (w, g, u, a) = with_ms(Ms::default());
    { let mut g = g.lock().unwrap();
      let mut v = mev("Meeting", t); v["attendees"] = json!([person("bo@test.dev", "accepted")]); g.put("meet", v);
      let mut v = mev("Theirs", t + H); v["isOrganizer"] = false.into(); v["organizer"] = json!({ "emailAddress": { "address": "ann@test.dev", "name": "Ann" } }); v["attendees"] = json!([person("me@test.dev", "none")]); v["responseStatus"] = json!({ "response": "notResponded" }); g.put("theirs", v);
      let mut v = mev("Teams", t + 2 * H); v["isOnlineMeeting"] = true.into(); v["onlineMeeting"] = json!({ "joinUrl": "https://teams.microsoft.com/l/meetup-join/x" }); g.put("teams", v); }
    let s = sign_in(&u, a).unwrap();
    let k = u.calendar("Calendar MS");
    let o = u.find("Meeting");
    let to = EventDraft { title: "Moved".into(), ..o.event.clone() };
    assert_eq!(u.store.guest_mail(k, Some(o.event_id)).unwrap(), GuestMail::Always);
    assert!(u.store.change_event(o.event_id, o.original_start, Scope::All, &to).is_err() && u.store.remove_event(o.event_id, o.original_start, Scope::All).is_err());
    // It became a meeting there while the user changed it here: theirs stays, and nobody is mailed.
    let id = u.store.add_event(&draft(k, "Quiet", t + 3 * H)).unwrap();
    u.refresh(&s);
    { let mut g = g.lock().unwrap(); let mut v = g.titled("Quiet"); v["attendees"] = json!([person("bo@test.dev", "none")]); let id = v["id"].as_str().unwrap().to_string(); g.put(&id, v); }
    let q = u.find("Quiet");
    u.store.change_event(id, q.original_start, Scope::All, &EventDraft { title: "Loud".into(), ..q.event }).unwrap();
    u.refresh(&s);
    assert!(g.lock().unwrap().mails.is_empty() && u.week().iter().any(|e| e.0 == "Quiet"));
    // A meeting of the user's own, whose first answer got lost: made once, told once.
    g.lock().unwrap().drops = true;
    u.store.add_event_and_tell(&EventDraft { repeats: "FREQ=WEEKLY".into(), alerts: vec![5, 10], guests: vec![Guest { email: "ann@test.dev".into(), name: "Ann".into(), answer: Answer::Waiting, organizer: false }], ..draft(k, "Party", t + 4 * H) }).unwrap();
    u.until("the upload", |u| { let _ = block_on(u.engine.refresh_calendars(s.id)); u.store.source_uploads(s.id).unwrap() == 0 });
    assert_eq!(std::mem::take(&mut g.lock().unwrap().mails), ["Party: 1"]);
    u.store.change_event_and_tell(o.event_id, o.original_start, Scope::All, &to).unwrap();
    u.refresh(&s);
    assert_eq!(std::mem::take(&mut g.lock().unwrap().mails), ["Moved: 1"]);
    // An answer goes into the calendar, and to the organizer only from Ugot's own mail.
    let o = u.find("Theirs");
    let mut to = o.event.clone();
    to.guests.iter_mut().find(|g| g.email == "me@test.dev").unwrap().answer = Answer::Maybe;
    u.store.change_event(o.event_id, o.original_start, Scope::All, &to).unwrap();
    u.refresh(&s);
    { let g = g.lock().unwrap(); assert!(g.titled("Theirs")["responseStatus"]["response"] == "tentativelyAccepted" && g.mails.is_empty()); }
    // The way into an online meeting is in its notes.
    let mut e = u.store.subscribe();
    let o = u.find("Teams");
    assert_eq!(o.event.notes, "");
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { notes: "mine".into(), ..o.event }).unwrap();
    u.refresh(&s);
    assert!(alerts(&mut e)[0].contains("Outlook") && u.find("Teams").event.notes.is_empty() && w.count(|r| r.body.contains("mine")) == 0);
}

#[test]
fn microsoft_wins() {
    let t = mon() + 9 * H;
    let (_w, g, u, a) = with_ms(Ms::default());
    g.lock().unwrap().put("dent", mev("Dentist", t));
    let s = sign_in(&u, a).unwrap();
    let mut e = u.store.subscribe();
    let edit = |title: &str, to: &str| { let o = u.find(title); u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { title: to.into(), ..o.event }).unwrap(); };
    let v = g.lock().unwrap().titled("Dentist");
    g.lock().unwrap().put("dent", v);
    edit("Dentist", "Mine");
    u.refresh(&s);
    assert!(u.week() == at(&[("Mine", 9 * H)]) && alerts(&mut e).is_empty());
    g.lock().unwrap().put("dent", mev("Theirs", t));
    edit("Mine", "Mine 2");
    u.refresh(&s);
    assert!(u.week() == at(&[("Theirs", 9 * H)]) && alerts(&mut e)[0].contains("Mine 2"));
    g.lock().unwrap().refuses = Some(403);
    edit("Theirs", "Mine 3");
    u.refresh(&s);
    assert!(u.week() == at(&[("Theirs", 9 * H)]) && alerts(&mut e)[0].contains("said 403"));
}

// ----------------------------------------------------------------- answers that are taken back

const ASKED: &str = "ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@test.dev\r\nORGANIZER:mailto:ann@test.dev\r\n";
fn invited(u: &Ugot, account: i64, t: i64) -> i64 {
    u.store.add_folder(account, "INBOX", Role::Inbox).unwrap();
    let f = u.store.folders(account).unwrap()[0].id;
    let ics = event("lunch@x", "Lunch", t, ASKED).replace("VERSION:2.0", "VERSION:2.0\r\nMETHOD:REQUEST");
    u.store.ingest(&IncomingMessage { account_id: account, folder_id: f, uid: 1, role: Role::Inbox, seen: true, flagged: false, message_id: "<1@x>".into(), references: vec![], subject: "Lunch".into(), from: Address::new("Ann", "ann@test.dev"), reply_to: vec![], to: vec![Address::new("", "me@test.dev")], cc: vec![], bcc: vec![],
        date: t, text: String::new(), html: String::new(), attachments: vec![], category: None, unsubscribe: None, list_id: false, bulk: false, extra: Extra { invitation: Some(ics), ..Extra::default() } }).unwrap().unwrap()
}
/// Answers in Ugot, then the service's own copy comes and gets the answer. `placed`: it was in the calendar before the answer.
fn answered(u: &Ugot, s: &Source, m: i64, a: Answer, placed: bool, comes: impl Fn()) -> calendar::EventUndo {
    if placed { u.store.take_invitation(m, None).unwrap(); }
    let (_, undo) = u.store.answer_invitation(m, a, None).unwrap();
    comes();
    u.refresh(s);
    u.until("the answer there", |u| { let _ = block_on(u.engine.refresh_calendars(s.id)); u.store.source_uploads(s.id).unwrap() == 0 });
    undo
}
/// A no to what is not in the calendar stays with the mail, so there is nothing on the service to take back.
const ANSWERS: [(Answer, bool); 6] = [(Answer::Yes, false), (Answer::Maybe, false), (Answer::No, false), (Answer::Yes, true), (Answer::Maybe, true), (Answer::No, true)];
fn mine(u: &Ugot, m: i64) -> (usize, Option<Answer>, Option<Answer>) { let t = mon(); let v = u.store.occurrences(t, t + 7 * D).unwrap(); (v.len(), v.first().and_then(|o| o.answer), u.store.invitation(m).unwrap().unwrap().answer) }

#[test]
fn google_an_answer_is_taken_back_on_its_own_copy() {
    let t = mon() + 9 * H;
    for (a, placed) in ANSWERS {
        let (w, g) = google_server(goo());
        let (u, account) = with_google(&w);
        let s = sign_in(&u, account).unwrap();
        let m = invited(&u, account, t);
        let undo = answered(&u, &s, m, a, placed, || { let mut v = gev("Lunch", t); v["iCalUID"] = "lunch@x".into(); v["organizer"] = json!({ "email": "ann@test.dev" }); v["attendees"] = json!([{ "email": "ann@test.dev", "organizer": true, "responseStatus": "accepted" }, { "email": "me@test.dev", "self": true, "responseStatus": "needsAction" }]); g.lock().unwrap().put("lunch", v); });
        let there = || g.lock().unwrap().titled("Lunch")["attendees"][1]["responseStatus"].as_str().unwrap().to_string();
        if (a, placed) != (Answer::No, false) { assert_eq!((there().as_str(), mine(&u, m)), (match a { Answer::Yes => "accepted", Answer::Maybe => "tentative", _ => "declined" }, (1, Some(a), Some(a)))) }
        u.store.undo_event(undo).unwrap();
        u.until("the way back", |u| { u.refresh(&s); u.store.source_uploads(s.id).unwrap() == 0 });
        assert_eq!((there().as_str(), mine(&u, m)), ("needsAction", (1, Some(Answer::Waiting), Some(Answer::Waiting))), "{a:?} {placed}");
        assert!(g.lock().unwrap().mailed.is_empty());
    }
}

#[test]
fn microsoft_cannot_take_an_answer_back_and_the_user_hears_that() {
    let t = mon() + 9 * H;
    for (a, placed) in ANSWERS {
        let (_w, g, u, account) = with_ms(Ms::default());
        let s = sign_in(&u, account).unwrap();
        let m = invited(&u, account, t);
        let undo = answered(&u, &s, m, a, placed, || { let mut v = mev("Lunch", t); v["iCalUId"] = "lunch@x".into(); v["isOrganizer"] = false.into(); v["organizer"] = json!({ "emailAddress": { "address": "ann@test.dev", "name": "Ann" } }); v["attendees"] = json!([person("me@test.dev", "none")]); v["responseStatus"] = json!({ "response": "notResponded" }); g.lock().unwrap().put("lunch", v); });
        let was = mine(&u, m);
        let r = u.store.undo_event(undo);
        u.refresh(&s);
        if (a, placed) == (Answer::No, false) { r.unwrap(); assert_eq!(mine(&u, m), (1, Some(Answer::Waiting), Some(Answer::Waiting))); continue }
        assert!(r.is_err(), "{a:?} {placed}");
        assert_eq!((mine(&u, m), was.2), (was, Some(a)), "{a:?} {placed}");
        // A declined one is put away there.
        assert_eq!((was.0, g.lock().unwrap().events.len()), if a == Answer::No { (0, 0) } else { (1, 1) });
    }
}
/// Yes becomes maybe there, but not nothing. Asked for in any way, the user hears why it stays.
#[test]
fn microsoft_says_that_an_answer_stays() {
    let t = mon() + 9 * H;
    let (_w, g, u, account) = with_ms(Ms::default());
    { let mut v = mev("Lunch", t); v["iCalUId"] = "lunch@x".into(); v["isOrganizer"] = false.into(); v["organizer"] = json!({ "emailAddress": { "address": "ann@test.dev", "name": "Ann" } }); v["attendees"] = json!([person("me@test.dev", "none")]); v["responseStatus"] = json!({ "response": "notResponded" }); g.lock().unwrap().put("lunch", v); }
    let s = sign_in(&u, account).unwrap();
    let m = invited(&u, account, t);
    let up = |u: &Ugot| u.until("the upload", |u| { u.refresh(&s); u.store.source_uploads(s.id).unwrap() == 0 });
    let (_, yes) = u.store.answer_invitation(m, Answer::Yes, None).unwrap();
    up(&u);
    let (_, maybe) = u.store.answer_invitation(m, Answer::Maybe, None).unwrap();
    up(&u);
    u.store.undo_event(maybe).unwrap();
    up(&u);
    assert_eq!((mine(&u, m), g.lock().unwrap().titled("Lunch")["responseStatus"]["response"].as_str()), ((1, Some(Answer::Yes), Some(Answer::Yes)), Some("accepted")));
    assert!(u.store.undo_event(yes).is_err() && mine(&u, m).1 == Some(Answer::Yes));
    let (o, mut e) = (u.find("Lunch"), u.store.subscribe());
    let mut to = o.event.clone();
    to.guests.iter_mut().find(|g| g.email == "me@test.dev").unwrap().answer = Answer::Waiting;
    u.store.change_event(o.event_id, o.original_start, Scope::All, &to).unwrap();
    up(&u);
    assert!(mine(&u, m).1 == Some(Answer::Yes) && alerts(&mut e).iter().any(|a| a.contains("Lunch")));
}

#[test]
fn caldav_an_answer_is_taken_back_and_the_copy_of_the_server_stays() {
    let t = mon() + 9 * H;
    // `own`: the server is that of the mail account, so that the answered one goes there itself and meets the copy.
    for own in [false, true] { for (a, placed) in ANSWERS {
        let (w, d) = dav_server(Dav::default());
        let u = plain();
        let e = |port| Endpoint::new("127.0.0.1", port, Security::Tls);
        let account = u.store.save_account(NewAccount { email: "me@test.dev".into(), name: String::new(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(e(1), e(1), "me") }).unwrap().id;
        let found = block_on(u.engine.calendar_server(w.url(""))).unwrap();
        let s = block_on(u.engine.add_caldav(found, own.then_some(account), "me".into(), Some("pw".into()))).unwrap();
        let m = invited(&u, account, t);
        let copy = || d.lock().unwrap().put("server.ics", &event("lunch@x", "Lunch", t, ASKED));
        // The server is quicker than Ugot, or the upload would be the copy.
        if own { copy() }
        let undo = answered(&u, &s, m, a, placed, || if !own { copy() });
        let there = || { let d = d.lock().unwrap(); assert_eq!(d.files.len(), 1, "{:?}", d.files); d.text("Lunch").replace("\r\n ", "").lines().find(|l| l.starts_with("ATTENDEE")).unwrap().to_string() };
        if (a, placed) != (Answer::No, false) { assert!(there().contains(match a { Answer::Yes => "ACCEPTED", Answer::Maybe => "TENTATIVE", _ => "DECLINED" }) && mine(&u, m) == (1, Some(a), Some(a)), "{own} {a:?} {placed} {} {:?}", there(), mine(&u, m)) }
        u.store.undo_event(undo).unwrap();
        u.until("the way back", |u| { u.refresh(&s); u.store.source_uploads(s.id).unwrap() == 0 });
        assert!(there().contains("NEEDS-ACTION") && mine(&u, m) == (1, Some(Answer::Waiting), Some(Answer::Waiting)), "{own} {a:?} {placed} {} {:?}", there(), mine(&u, m));
    } }
}

// ----------------------------------------------------------------- what a review of 0.1.6 found

/// RFC 6638: a host may be named by any calendar user address, also one that is no mail address. The server knows it as the user's.
#[test]
fn a_host_under_the_servers_own_address() {
    let t = mon() + 9 * H;
    let (w, d) = dav_server(Dav { serves: true, ..Dav::default() });
    d.lock().unwrap().put("a.ics", &event("a@x", "Meeting", t, "ORGANIZER;CN=Me:/who/me/\r\nATTENDEE;PARTSTAT=ACCEPTED;CN=Me:/who/me/\r\nATTENDEE:mailto:ann@test.dev\r\n"));
    let u = plain();
    let s = connect(&u, &w);
    let o = u.find("Meeting");
    let r = u.store.remove_event(o.event_id, o.original_start, Scope::All);
    if r.is_ok() { u.refresh(&s); }
    assert!(d.lock().unwrap().mailed.is_empty(), "mailed without being asked: {:?}", d.lock().unwrap().mailed);
}

/// However a server writes the host, also beside a mail address it knows nothing of, no guest gets mail that nobody chose.
#[test]
fn every_way_to_write_the_host_mails_nobody() {
    for o in ["ORGANIZER:mailto:me@test.dev", "ORGANIZER:MAILTO:ME@TEST.DEV", "ORGANIZER:/who/me", "ORGANIZER;EMAIL=me@test.dev:/who/me/", "ORGANIZER;EMAIL=me@icloud.test:/who/me/", "ORGANIZER;EMAIL=:/who/me/", "ORGANIZER:urn:uuid:1234", "ORGANIZER:/who/%6De/", "ORGANIZER:HOST/who/me/", "ORGANIZER;CN=\"\":/who/me/"] {
        let (w, d) = dav_server(Dav { serves: true, ..Dav::default() });
        let o = o.replace("HOST", &w.url(""));
        d.lock().unwrap().put("a.ics", &event("a@x", "Meeting", mon() + 9 * H, &format!("{o}\r\nATTENDEE:mailto:ann@test.dev\r\n")));
        let u = plain();
        let s = connect(&u, &w);
        let e = u.find("Meeting");
        if u.store.remove_event(e.event_id, e.original_start, Scope::All).is_ok() { u.refresh(&s); }
        assert!(d.lock().unwrap().mailed.is_empty(), "{o}: mailed without being asked");
    }
}

/// What a guest says in a file: their answers, how many times they left out, and whether the server is to keep out of it.
fn guest_part(t: &str) -> (Vec<String>, usize, bool) {
    let t = t.replace("\r\n ", "");
    let mut mine: Vec<String> = t.lines().filter(|l| l.starts_with("ATTENDEE") && l.to_lowercase().contains("me@test.dev")).map(|l| l.split(';').find(|x| x.starts_with("PARTSTAT")).unwrap_or("PARTSTAT=NEEDS-ACTION").split(':').next().unwrap().to_string()).collect();
    mine.sort(); mine.dedup();
    (mine, t.lines().filter(|l| l.starts_with("EXDATE")).map(|l| l.split(',').count()).sum(), t.lines().any(|l| l.starts_with("ORGANIZER") && l.contains("SCHEDULE-AGENT=CLIENT")))
}
/// A server that answers the host for a guest, by RFC 6638, 3.2.2.3 and 8.1.
fn answering(d: &Arc<Mutex<Dav>>, told: &Arc<Mutex<Vec<String>>>) -> Web {
    let (d, told) = (d.clone(), told.clone());
    Web::start(move |q| {
        let had = d.lock().unwrap().files.get(&q.plain()).map(|f| f.1.clone());
        let r = dav(&d, q);
        if let Some(had) = had.filter(|_| r.status < 300) {
            let old = guest_part(&had);
            if q.method == "DELETE" && !old.2 && q.head("schedule-reply") != "F" { told.lock().unwrap().push("declined all".to_string()) }
            if q.method == "PUT" { let new = guest_part(&q.body); if !new.2 && (new.0 != old.0 || new.1 > old.1) { told.lock().unwrap().push(format!("{old:?} -> {new:?}")) } }
        }
        r
    })
}
/// A server that answers the host for a guest, by RFC 6638, 3.2.2.3 and 8.1: when the guest's own answer changes, when a time is taken out of
/// the series, and when all is deleted without the word that it should not. Nothing of that happens unless the user answers.
#[test]
fn a_guest_answers_nobody_by_an_alert_or_a_deletion() {
    for answer in ["", ";PARTSTAT=ACCEPTED"] { for alone in [false, true] { for host in ["ORGANIZER:mailto:bo@test.dev", "ORGANIZER:urn:uuid:1234"] { for what in ["alert", "alert of one", "free", "remove one", "remove the rest", "remove all"] {
        let case = format!("{what}, {host}, answered {answer:?}, invited alone {alone}");
        let mut d = Dav { serves: true, ..Dav::default() };
        d.put("a.ics", &event("a@x", "Theirs", mon() + 9 * H, &format!("RRULE:FREQ=DAILY;COUNT=5\r\n{host}\r\nATTENDEE{answer}:mailto:me@test.dev\r\n{}", if alone { "" } else { "ATTENDEE;PARTSTAT=ACCEPTED:mailto:cy@test.dev\r\n" })));
        let (d, told) = (Arc::new(Mutex::new(d)), Arc::new(Mutex::new(vec![])));
        let w = answering(&d, &told);
        let u = plain(); let s = connect(&u, &w);
        let one = |n: usize| u.store.occurrences(mon(), mon() + 7 * D).unwrap().remove(n);
        let o = one(1);
        let done = match what {
            "alert" => u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { alerts: vec![45], ..o.event.clone() }).map(|_| ()),
            "alert of one" => u.store.change_event(o.event_id, o.original_start, Scope::This, &EventDraft { alerts: vec![45], ..o.event.clone() }).map(|_| ()),
            "free" => u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { free: true, ..o.event.clone() }).map(|_| ()),
            "remove one" => u.store.remove_event(o.event_id, o.original_start, Scope::This).map(|_| ()),
            "remove the rest" => u.store.remove_event(o.event_id, o.original_start, Scope::Following).map(|_| ()),
            _ => u.store.remove_event(o.event_id, o.original_start, Scope::All).map(|_| ()),
        };
        for _ in 0..3 { u.refresh(&s) }
        assert!(told.lock().unwrap().is_empty(), "{case}: the host is told {:?}", told.lock().unwrap());
        // Who might be the user's own guest is refused, as every change then mails. Elsewhere an alert has to work.
        if host.contains("bo@") { assert!(done.is_ok(), "{case}: {done:?}") }
        // An alert leaves the way to the host open, for an answer later and for what the host changes.
        if what.starts_with("alert") && done.is_ok() { let f = d.lock().unwrap().text("a@x"); assert!(!guest_part(&f).2 && f.contains("VALARM"), "{case}: {f}") }
    } } } }
}

/// Leaving a part of somebody else's series: the host hears of it, or their changes may stay away. The user is asked, whatever comes of it.
#[test]
fn a_guest_is_asked_before_leaving_a_part_of_a_series() {
    use ugot_core::calendar::changes::{self, Change, Told, Undone};
    let z = ugot_core::zones::Zone::here();
    for host in ["ORGANIZER;CN=Bo Berg:mailto:bo@test.dev", "ORGANIZER:urn:uuid:1234"] { for what in ["tell", "quiet", "rest", "change the rest", "rest refused", "tell refused", "no such server"] {
        let case = format!("{what}, {host}");
        let mut d = Dav { serves: what != "no such server", ..Dav::default() };
        d.put("a.ics", &event("a@x", "Theirs", mon() + 9 * H, &format!("RRULE:FREQ=DAILY;COUNT=5\r\n{host}\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:me@test.dev\r\n")));
        let (d, told) = (Arc::new(Mutex::new(d)), Arc::new(Mutex::new(vec![])));
        let w = answering(&d, &told);
        let u = plain(); let s = connect(&u, &w);
        u.refresh(&s);
        let all = || u.store.occurrences(mon(), mon() + 7 * D).unwrap();
        let (texts, heard) = (|| d.lock().unwrap().text("a@x"), || told.lock().unwrap().len());
        let hidden = host.contains("urn:");
        let who = if hidden { "the host" } else { "Bo Berg" };
        let o = Box::new(all().remove(2));
        let rest = what.contains("rest");
        let c = if what == "change the rest" { Change::Set(o.clone(), Scope::Following, EventDraft { alerts: vec![5], ..o.event.clone() }) } else { Change::Remove(o.clone(), if rest { Scope::Following } else { Scope::This }) };
        let (guests, q) = changes::question(&u.store, &c).unwrap();
        if what == "no such server" { assert!(q.is_none(), "{case}"); continue }
        let q = q.unwrap_or_else(|| panic!("{case}: not asked"));
        assert!(q.text.contains(who), "{case}: {}", q.text);
        let ways: Vec<Told> = q.ways.iter().map(|w| w.1).collect();
        assert_eq!(ways, if rest { vec![Told::Nobody] } else { vec![Told::Service, Told::Nobody] }, "{case}");
        if what.contains("refused") { d.lock().unwrap().refuses = 403 }
        let mut e = u.store.subscribe();
        let k = changes::keep(&u.store, &c, if what.starts_with("tell") { Told::Service } else { Told::Nobody }, &guests, &z).unwrap();
        assert_eq!(k.text.ends_with(&format!("{who} will be told")), what.starts_with("tell"), "{case}: {}", k.text);
        assert!(k.letters.is_empty() && u.store.outbox().unwrap().is_empty(), "{case}");
        for _ in 0..3 { u.refresh(&s) }
        if what.contains("refused") {
            // All of it stands here again, and the user knows.
            assert_eq!((all().len(), heard()), (5, 0), "{case}");
            assert!(alerts(&mut e).iter().any(|t| t.contains("Theirs")), "{case}: not a word");
            continue
        }
        let left = if rest { 2 } else { 4 };
        assert_eq!(all().iter().filter(|o| o.event.title == "Theirs").count(), if what == "change the rest" { 5 } else { left }, "{case}");
        if what == "change the rest" { assert_eq!(heard(), 0, "{case}"); assert!(guest_part(&texts()).2, "{case}"); continue }
        assert_eq!((heard(), guest_part(&texts()).2), if what == "tell" { (1, false) } else { (0, true) }, "{case}: {}", texts());
        if what == "tell" {
            // Undo does not pretend that nobody heard.
            let Undone::Ask(q) = changes::undo(&u.store, &k.text, &k.back).unwrap() else { panic!("{case}: undone as if nobody had heard") };
            assert!(q.text.to_lowercase().contains(&who.to_lowercase()) && q.text.contains("already heard"), "{case}: {}", q.text);
            assert_eq!(all().len(), 4, "{case}");
            changes::undo_and_tell(&u.store, &k.text, &k.back).unwrap();
        } else {
            // Nothing is asked twice: the way is closed already.
            if !rest { assert!(changes::question(&u.store, &Change::Remove(Box::new(all().remove(0)), Scope::This)).unwrap().1.is_none(), "{case}") }
            let Undone::Done(t) = changes::undo(&u.store, &k.text, &k.back).unwrap() else { panic!("{case}") };
            assert!(t.contains("may still not arrive"), "{case}: {t}");
        }
        for _ in 0..3 { u.refresh(&s) }
        assert_eq!((all().len(), heard()), (5, usize::from(what == "tell")), "{case}: {}", texts());
    } }
}

/// The user is still the host under that name, and somebody whom Ugot cannot read is not the user.
#[test]
fn names_of_people_stay_as_the_server_has_them() {
    let t = mon() + 9 * H;
    let (w, d) = dav_server(Dav::default());
    d.lock().unwrap().put("a.ics", &event("a@x", "Mine", t, "ORGANIZER;CN=Me:/who/me/\r\nATTENDEE;PARTSTAT=ACCEPTED;CN=Me:/who/me/\r\nATTENDEE:mailto:ann@test.dev\r\n"));
    d.lock().unwrap().put("b.ics", &event("b@x", "Theirs", t + D, "ORGANIZER;CN=Bo:/who/bo/\r\nATTENDEE;CN=Bo:/who/bo/\r\nATTENDEE:mailto:me@test.dev\r\n"));
    let u = plain();
    let s = connect(&u, &w);
    let lines = |title: &str| d.lock().unwrap().text(title).replace("\r\n ", "").lines().filter(|l| l.starts_with("ORG") || l.starts_with("ATT")).map(|l| l.replace(";SCHEDULE-AGENT=CLIENT", "").replace(";EMAIL=me@test.dev", "")).collect::<Vec<_>>();
    let bo = Guest { email: "bo@test.dev".into(), name: String::new(), answer: Answer::Waiting, organizer: false };
    let o = u.find("Mine");
    assert_eq!((o.answer, u.store.guests_ready(o.event_id).unwrap().len()), (None, 1));
    let mut to = EventDraft { title: "Mine 2".into(), ..o.event };
    to.guests.push(bo.clone());
    u.store.change_event(o.event_id, o.original_start, Scope::All, &to).unwrap();
    let o = u.find("Theirs");
    assert_eq!((o.answer, u.store.guests_ready(o.event_id).unwrap().len()), (Some(Answer::Waiting), 0));
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { title: "Theirs 2".into(), ..o.event.clone() }).unwrap();
    let mut to = u.find("Theirs 2").event;
    to.guests.push(bo);
    assert!(u.store.change_event(o.event_id, o.original_start, Scope::All, &to).unwrap_err().to_string().contains("host"));
    u.refresh(&s);
    let mut mine = lines("Mine 2");
    mine.retain(|l| !l.contains("bo@test.dev"));
    assert_eq!((mine, lines("Mine 2").len()), (["ORGANIZER;CN=Me:/who/me/", "ATTENDEE;PARTSTAT=ACCEPTED;CN=Me:/who/me/", "ATTENDEE:mailto:ann@test.dev"].map(String::from).to_vec(), 4));
    assert_eq!(lines("Theirs 2"), ["ORGANIZER;CN=Bo:/who/bo/", "ATTENDEE;CN=Bo:/who/bo/", "ATTENDEE:mailto:me@test.dev"]);
    // Where the server mails guests by itself, the user is asked before.
    let (w, d) = dav_server(Dav { serves: true, ..Dav::default() });
    d.lock().unwrap().put("b.ics", &event("b@x", "Theirs", t, "ORGANIZER;CN=Bo:/who/bo/\r\nATTENDEE:mailto:me@test.dev\r\nATTENDEE:mailto:ann@test.dev\r\n"));
    let u = plain();
    connect(&u, &w);
    let o = u.find("Theirs");
    assert_eq!(u.store.guest_mail(o.event.calendar_id, Some(o.event_id)).unwrap(), GuestMail::Always);
}

fn meeting(m: &Mac, t: i64) {
    let g = |e: &str, organizer| Guest { email: e.into(), name: String::new(), answer: Answer::Yes, organizer };
    m.events.lock().unwrap().push(("home".into(), "meet".into(), Entry { me: Some("me@test.dev".into()), served: true, ..Entry::new(EventDraft { guests: vec![g("me@test.dev", true), g("ann@test.dev", false)], ..draft(0, "Meeting", t) }) }, vec![]));
}
/// EventKit has no way to invite anybody, so the user hears that at once, and nothing looks as if it had worked.
#[test]
fn guests_of_the_mac_are_changed_on_the_mac() {
    let (m, t) = (Mac::new(Access::Allowed, Access::Allowed), mon() + 9 * H);
    meeting(&m, t);
    let u = with_mac(&m);
    let s = block_on(u.engine.add_system_calendars()).unwrap();
    let o = u.find("Meeting");
    assert_eq!(u.store.guest_mail(o.event.calendar_id, Some(o.event_id)).unwrap(), GuestMail::Always);
    let mut to = o.event.clone();
    to.guests.push(Guest { email: "bo@test.dev".into(), name: String::new(), answer: Answer::Waiting, organizer: false });
    for (scope, to) in [(Scope::All, to), (Scope::All, EventDraft { guests: vec![], ..o.event.clone() })] {
        assert!(u.store.change_event_and_tell(o.event_id, o.original_start, scope, &to).unwrap_err().to_string().contains("Calendar app"));
    }
    assert_eq!((u.find("Meeting").event, u.store.source_uploads(s.id).unwrap()), (o.event.clone(), 0));
    // Everything else can be changed.
    u.store.change_event_and_tell(o.event_id, o.original_start, Scope::All, &EventDraft { place: "Main St".into(), ..o.event.clone() }).unwrap();
    u.refresh(&s);
    assert_eq!(m.events.lock().unwrap()[0].2.draft.place, "Main St");
    // One that only Ugot knows the guests of is not the Mac's business.
    let id = u.store.add_event(&EventDraft { guests: o.event.guests.clone(), ..draft(o.event.calendar_id, "Lunch", t + D) }).unwrap();
    let l = u.find("Lunch");
    u.store.change_event(id, l.original_start, Scope::All, &EventDraft { guests: vec![], ..l.event }).unwrap();
}
/// From one time on it would be an event of its own there, to which nobody is invited.
#[test]
fn a_series_with_guests_is_not_split_on_the_mac() {
    let (m, t) = (Mac::new(Access::Allowed, Access::Allowed), mon() + 9 * H);
    meeting(&m, t);
    m.events.lock().unwrap()[0].2.draft.repeats = "FREQ=DAILY;COUNT=4".into();
    let u = with_mac(&m);
    block_on(u.engine.add_system_calendars()).unwrap();
    let o = u.find("Meeting");
    let to = |n: i64| EventDraft { title: "Other".into(), start: o.event.start + n * D, end: o.event.end + n * D, ..o.event.clone() };
    assert!(u.store.change_event_and_tell(o.event_id, t + D, Scope::Following, &to(1)).is_err());
    assert!(!u.store.gone_for_good(o.event_id, t + D, Scope::Following).unwrap() && !u.store.gone_for_good(o.event_id, t, Scope::This).unwrap() && u.store.gone_for_good(o.event_id, t, Scope::Following).unwrap());
    u.store.change_event_and_tell(o.event_id, t + D, Scope::This, &to(1)).unwrap();
}
/// Once macOS has cancelled it nobody can invite them again. The view says so before, and undo does not pretend.
#[test]
fn undo_of_a_meeting_on_the_mac() {
    let (m, t) = (Mac::new(Access::Allowed, Access::Allowed), mon() + 9 * H);
    m.has("a", draft(0, "First", t - H));
    meeting(&m, t);
    let u = with_mac(&m);
    let s = block_on(u.engine.add_system_calendars()).unwrap();
    let o = u.find("Meeting");
    assert!(u.store.gone_for_good(o.event_id, o.original_start, Scope::All).unwrap());
    // Before its turn it can still be kept, with everybody. macOS is busy with another one until then, or the meeting could be gone already.
    let first = u.find("First");
    m.slow.store(true, SeqCst);
    u.store.remove_event(first.event_id, first.original_start, Scope::All).unwrap();
    u.until("the first", |_| !m.taken.lock().unwrap().is_empty());
    let undo = u.store.remove_event_and_tell(o.event_id, o.original_start, Scope::All).unwrap();
    u.store.undo_event(undo).unwrap();
    m.slow.store(false, SeqCst);
    for _ in 0..3 { u.refresh(&s) }
    assert_eq!((m.titles().len(), u.find("Meeting").event.guests.len()), (1, 2));
    let o = u.find("Meeting");
    let undo = u.store.remove_event_and_tell(o.event_id, o.original_start, Scope::All).unwrap();
    u.refresh(&s);
    assert!(m.titles().is_empty() && u.store.undo_tells(&undo).unwrap());
    assert!(u.store.undo_event_and_tell(undo).unwrap_err().to_string().contains("Calendar app"));
    u.refresh(&s);
    assert!(m.titles().is_empty() && u.week().is_empty());
    m.has("plain", draft(0, "Dentist", t));
    u.refresh(&s);
    let o = u.find("Dentist");
    assert!(!u.store.gone_for_good(o.event_id, o.original_start, Scope::All).unwrap());
}

/// Deleted, gone from the server, then ⌘Z.
#[test]
fn undo_brings_back_all_of_the_event() {
    let t = mon() + 9 * H;
    let (w, d) = dav_server(Dav::default());
    d.lock().unwrap().put("a.ics", &event("a@x", "Dentist", t, "URL:https://example.org/room\r\nATTACH:https://example.org/file.pdf\r\n"));
    let u = plain();
    let s = connect(&u, &w);
    let o = u.find("Dentist");
    let undo = u.store.remove_event(o.event_id, o.original_start, Scope::All).unwrap();
    u.refresh(&s);
    assert!(d.lock().unwrap().files.is_empty());
    u.store.undo_event(undo).unwrap();
    u.refresh(&s);
    let now = d.lock().unwrap().text("Dentist");
    assert!(now.contains("ATTACH:") && now.contains("URL:") && now.contains("X-OTHER-APP:keep me"));
}
/// An invited user only changes the alert. What the server is told about the host.
#[test]
fn an_alert_does_not_cut_off_the_host() {
    let t = mon() + 9 * H;
    let (w, d) = dav_server(Dav { serves: true, ..Dav::default() });
    d.lock().unwrap().put("a.ics", &event("a@x", "Meeting", t, "ORGANIZER:mailto:ann@test.dev\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:me@test.dev\r\n"));
    let u = plain();
    let s = connect(&u, &w);
    let o = u.find("Meeting");
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { alerts: vec![5], ..o.event }).unwrap();
    u.refresh(&s);
    let now = d.lock().unwrap().text("Meeting");
    assert!(!now.contains("SCHEDULE-AGENT=CLIENT"), "{now}");
}
/// Ugot is quit while a new event is on its way: macOS has it, and Ugot has not written down yet that it does.
#[test]
fn quitting_makes_nothing_twice_on_the_mac() {
    let (m, t) = (Mac::new(Access::Allowed, Access::Allowed), mon() + 9 * H);
    let u = with_mac(&m);
    block_on(u.engine.add_system_calendars()).unwrap();
    m.stuck.store(true, SeqCst);
    u.store.add_event(&draft(u.calendar("home"), "Lunch", t)).unwrap();
    until("the event on the Mac", || m.titles().len() == 1);
    u.engine.shutdown();
    m.stuck.store(false, SeqCst);
    std::thread::sleep(Duration::from_millis(500));
    // Started again with the same store.
    let engine = Engine::start_with(u.store.clone(), u.secrets.clone(), Config::default(), Services { system: System(Some(m.clone())), ..Services::default() }).unwrap();
    until("the upload", || u.store.calendar_sources().unwrap().iter().all(|s| u.store.source_uploads(s.id).unwrap() == 0));
    let s = u.store.calendar_sources().unwrap().remove(0);
    block_on(engine.refresh_calendars(s.id)).unwrap();
    engine.shutdown();
    assert_eq!((m.titles(), u.week().len()), (vec!["Lunch".to_string()], 1));
}
/// A change is waiting, and the server names one calendar less for a moment.
#[test]
fn a_calendar_that_is_missing_once_takes_no_change_along_silently() {
    let (m, t) = (Mac::new(Access::Allowed, Access::Allowed), mon() + 9 * H);
    m.has("a", draft(0, "Dentist", t));
    let u = with_mac(&m);
    let s = block_on(u.engine.add_system_calendars()).unwrap();
    let mut e = u.store.subscribe();
    *m.access.lock().unwrap() = Access::Refused;
    let o = u.find("Dentist");
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { place: "Main St".into(), ..o.event }).unwrap();
    u.store.found_calendars(s.id, &[]).unwrap();
    assert!(!alerts(&mut e).is_empty(), "the change is lost without a word");
}

// ----------------------------------------------------------------- who else may see it

fn id_token(email: &str) -> String {
    use base64::{prelude::BASE64_URL_SAFE_NO_PAD, Engine as _};
    let b = |v: Value| BASE64_URL_SAFE_NO_PAD.encode(v.to_string());
    format!("{}.{}.x", b(json!({ "alg": "RS256" })), b(json!({ "aud": "client-1", "email": email })))
}
const ACLS: &str = "https://www.googleapis.com/auth/calendar.acls";
/// The rules of the first calendar, whom Google would have mailed, and what goes wrong next.
struct Rules { rules: Vec<Value>, mailed: Vec<String>, unsaid: usize, asking: bool, scope: String, who: String, writes: usize, drops: bool, revoked: bool, n: u64, ignores: bool }
fn rules(r: &Mutex<Rules>, q: &Req) -> Option<Res> {
    let mut r = r.lock().unwrap();
    let path = q.plain();
    if path == "/token" {
        if q.body.contains("refresh-share") { return Some(if r.revoked { js(400, json!({ "error": "invalid_grant", "error_description": "gone" })) } else { js(200, json!({ "access_token": "share", "expires_in": 3600 })) }) }
        if std::mem::take(&mut r.asking) { return Some(js(200, json!({ "access_token": "share", "expires_in": 3600, "refresh_token": "refresh-share", "scope": r.scope, "id_token": id_token(&r.who) }))) }
        return None
    }
    if let Some(id) = path.strip_prefix("/cal/users/me/calendarList/") { return Some(js(200, json!({ "id": id, "accessRole": if id == "team" { "reader" } else { "owner" } }))) }
    let rest = path.strip_prefix("/cal/calendars/me@test.dev/acl")?;
    assert_eq!(q.head("authorization"), "Bearer share", "only the token that may");
    if q.method == "GET" { return Some(js(200, json!({ "items": r.rules }))) }
    r.writes += 1;
    match q.param("sendNotifications").as_deref() { Some("true") => { let w = q.json()["scope"]["value"].as_str().unwrap_or("?").to_string(); r.mailed.push(w) } Some("false") => {} _ if q.method != "DELETE" => r.unsaid += 1, _ => {} }
    r.n += 1;
    let n = r.n;
    let at = r.rules.iter().position(|x| x["id"] == rest.trim_start_matches('/'));
    if let Some(i) = at { if !q.head("if-match").is_empty() && r.rules[i]["etag"] != q.head("if-match") { return Some(res(412, "")) } }
    if !r.ignores { match (q.method.as_str(), at) {
        ("POST", _) => { let mut v = q.json(); let id = v["scope"]["value"].as_str().map_or("default".into(), |e| format!("user:{e}")); v["id"] = id.clone().into(); v["etag"] = format!("\"{n}\"").into(); r.rules.retain(|x| x["id"] != id.as_str()); r.rules.push(v) }
        ("PATCH", Some(i)) => { r.rules[i]["role"] = q.json()["role"].clone(); r.rules[i]["etag"] = format!("\"{n}\"").into() }
        ("DELETE", Some(i)) => { r.rules.remove(i); }
        _ => return Some(res(404, "")),
    } }
    Some(if std::mem::take(&mut r.drops) { res(502, "") } else { js(200, json!({})) })
}
fn rule(who: &str, role: &str) -> Value { json!({ "id": format!("user:{who}"), "etag": "\"0\"", "scope": { "type": "user", "value": who }, "role": role }) }
fn sharing_google() -> (Web, Arc<Mutex<Rules>>, Ugot, Source, i64) {
    let r = Arc::new(Mutex::new(Rules { rules: vec![rule("me@test.dev", "owner"), rule("bo@test.dev", "reader")], mailed: vec![], unsaid: 0, asking: false, scope: format!("openid email {ACLS}"), who: "me@test.dev".into(), writes: 0, drops: false, revoked: false, n: 0, ignores: false }));
    let g = Mutex::new(goo());
    let w = { let r = r.clone(); Web::start(move |q| rules(&r, q).unwrap_or_else(|| google(&g, q))) };
    let (u, a) = with_google(&w);
    let s = sign_in(&u, a).unwrap();
    let k = u.calendar("Me");
    (w, r, u, s, k)
}
fn allow(u: &Ugot, r: &Mutex<Rules>, k: i64) -> Result<Shareable, Error> { let f = u.engine.begin_sharing_oauth(k).unwrap(); r.lock().unwrap().asking = true; browser(&f.url); block_on(f.finish()) }
fn here(s: Shareable) -> Sharing { match s { Shareable::Here(s) => s, x => panic!("{x:?}") } }
fn who(s: &Sharing) -> Vec<(String, Right)> { s.people.iter().map(|p| (p.label().to_string(), p.role)).collect() }
fn one_of(s: &Sharing, l: &str) -> Reader { s.people.iter().find(|p| p.label() == l).unwrap_or_else(|| panic!("no {l} in {s:?}")).clone() }
fn list(v: &[(&str, Right)]) -> Vec<(String, Right)> { v.iter().map(|(a, r)| (a.to_string(), *r)).collect() }

#[test]
fn google_asks_for_the_permission_to_share_only_when_the_user_shares() {
    let (w, r, u, s, k) = sharing_google();
    assert_eq!(w.count(|q| q.path.contains("acl")), 0);
    let Shareable::Ask { why } = block_on(u.engine.sharing(k)).unwrap() else { panic!() };
    assert!(why.contains("one more permission"));
    // A calendar of somebody else never leads to that question.
    assert!(matches!(block_on(u.engine.sharing(u.calendar("Team"))).unwrap(), Shareable::No { .. }));
    assert!(block_on(u.engine.share_calendar(k, "ann@test.dev".into(), Right::See, false)).is_err() && r.lock().unwrap().writes == 0);
    let f = u.engine.begin_sharing_oauth(k).unwrap();
    assert_eq!(url::Url::parse(&f.url).unwrap().query_pairs().find(|q| q.0 == "scope").unwrap().1, format!("openid email {ACLS}"));
    drop(f);
    r.lock().unwrap().scope = "openid email".into();
    assert!(allow(&u, &r, k).unwrap_err().to_string().contains("box ticked"));
    { let mut r = r.lock().unwrap(); r.scope = format!("openid email {ACLS}"); r.who = "other@test.dev".into(); }
    assert!(allow(&u, &r, k).unwrap_err().to_string().contains("other@test.dev") && matches!(block_on(u.engine.sharing(k)).unwrap(), Shareable::Ask { .. }));
    r.lock().unwrap().who = "me@test.dev".into();
    let now = here(allow(&u, &r, k).unwrap());
    assert_eq!((who(&now), now.mails, now.mails_off), (list(&[("me@test.dev", Right::Manage), ("bo@test.dev", Right::See)]), Mails::Choice, Mails::Never));
    assert!(!now.people[0].removable && now.people[0].roles.is_empty());
    // The calendars go on with their own token, and both secrets go with the source.
    u.refresh(&s);
    let key = s.sharing_key();
    assert!(u.secrets.get(&key).unwrap().unwrap().contains("refresh-share") && !u.secrets.get(&s.secret).unwrap().unwrap().contains("refresh-share"));
    // Taken back at Google: it is asked for anew, and the calendars do not mind.
    r.lock().unwrap().revoked = true;
    let v = Ugot { engine: Engine::start_with(u.store.clone(), u.secrets.clone(), Config { google: Some(OAuthClient { id: "client-1".into(), secret: None }), google_calendar: true, google_sharing: true, ..Config::default() }, { let mut s = Services { system: System(None), google_calendar: w.url("/cal/"), ..Services::default() }; (s.google.auth_url, s.google.token_url) = (w.url("/auth"), w.url("/token")); s }).unwrap(), store: u.store.clone(), secrets: u.secrets.clone() };
    assert!(matches!(block_on(v.engine.sharing(k)).unwrap(), Shareable::Ask { .. }));
    block_on(u.engine.remove_calendars(s.id)).unwrap();
    assert!(u.secrets.get(&key).unwrap().is_none() && u.secrets.get(&s.secret).unwrap().is_none());
    // A build without the switch points to Google.
    let off = Ugot { engine: Engine::start_with(u.store.clone(), u.secrets.clone(), Config { google_sharing: false, ..Config::default() }, Services { system: System(None), ..Services::default() }).unwrap(), store: u.store.clone(), secrets: u.secrets.clone() };
    let id = u.store.save_calendar_source(&Source { id: 0, secret: "x".into(), ..s }).unwrap().id;
    let c = u.store.found_calendars(id, &[Remote { remote_id: "a".into(), name: "a".into(), color: None, writable: true }]).unwrap()[0].id;
    assert!(matches!(block_on(off.engine.sharing(c)).unwrap(), Shareable::Elsewhere { page, .. } if page.starts_with("https://calendar.google.com/")) && off.engine.begin_sharing_oauth(c).is_err());
}

#[test]
fn google_shares_what_was_asked_and_nothing_else() {
    let (_w, r, u, s, k) = sharing_google();
    allow(&u, &r, k).unwrap();
    let writes = || r.lock().unwrap().writes;
    let now = block_on(u.engine.share_calendar(k, " Ann@test.dev".into(), Right::Busy, false)).unwrap();
    assert_eq!(who(&now), list(&[("me@test.dev", Right::Manage), ("bo@test.dev", Right::See), ("ann@test.dev", Right::Busy)]));
    assert!(r.lock().unwrap().mailed.is_empty());
    block_on(u.engine.share_calendar(k, "cy@test.dev".into(), Right::Change, true)).unwrap();
    { let r = r.lock().unwrap(); assert_eq!((&r.mailed[..], r.unsaid), (&["cy@test.dev".to_string()][..], 0)); assert_eq!(r.rules[3]["role"], "writerWithoutPrivateAccess"); }
    // Again: nothing is sent, nothing widened.
    let n = writes();
    block_on(u.engine.share_calendar(k, "ann@test.dev".into(), Right::Busy, true)).unwrap();
    let e = block_on(u.engine.share_calendar(k, "ann@test.dev".into(), Right::Change, true)).unwrap_err().to_string();
    assert!(e.contains("has access already") && writes() == n, "{e}");
    for bad in ["", "ann", "a b@c.de"] { assert!(block_on(u.engine.share_calendar(k, bad.into(), Right::See, false)).is_err()) }
    assert!(block_on(u.engine.share_calendar(k, "di@test.dev".into(), Right::Manage, false)).is_err() && writes() == n);
    // What the user saw is not true any more.
    let ann = one_of(&now, "ann@test.dev");
    r.lock().unwrap().rules[2]["role"] = "none".into();
    assert!(block_on(u.engine.change_share(k, ann.clone(), Right::See, false)).unwrap_err().to_string().contains("in the meantime"));
    r.lock().unwrap().rules[2]["role"] = "writer".into();
    assert!(block_on(u.engine.change_share(k, ann.clone(), Right::See, false)).unwrap_err().to_string().contains("in the meantime") && writes() == n);
    let ann = one_of(&here(block_on(u.engine.sharing(k)).unwrap()), "ann@test.dev");
    // The answer gets lost: it was done, and it is not done twice.
    r.lock().unwrap().drops = true;
    let now = block_on(u.engine.change_share(k, ann, Right::See, false)).unwrap();
    assert_eq!((one_of(&now, "ann@test.dev").role, writes()), (Right::See, n + 1));
    r.lock().unwrap().ignores = true;
    assert!(block_on(u.engine.share_calendar(k, "eve@test.dev".into(), Right::See, false)).unwrap_err().to_string().contains("nothing has changed"));
    r.lock().unwrap().ignores = false;
    let bo = one_of(&now, "bo@test.dev");
    block_on(u.engine.end_share(k, bo.clone(), false)).unwrap();
    let n = writes();
    // Gone is gone: nothing to do for a second click, and no way back by changing.
    block_on(u.engine.end_share(k, bo.clone(), false)).unwrap();
    assert!(block_on(u.engine.change_share(k, bo, Right::Change, false)).is_err() && writes() == n);
    assert!(block_on(u.engine.end_share(k, now.people[0].clone(), false)).is_err());
    // For everybody.
    assert_eq!(now.link.as_ref().unwrap().role, None);
    let l = block_on(u.engine.set_calendar_link(k, Some(Right::Busy))).unwrap().link.unwrap();
    assert!(l.public && l.role == Some(Right::Busy) && l.address == "https://calendar.google.com/calendar/ical/me@test.dev/public/basic.ics", "{l:?}");
    assert!(block_on(u.engine.set_calendar_link(k, Some(Right::Change))).is_err());
    assert_eq!(block_on(u.engine.set_calendar_link(k, Some(Right::See))).unwrap().link.unwrap().role, Some(Right::See));
    assert_eq!(block_on(u.engine.set_calendar_link(k, None)).unwrap().link.unwrap().role, None);
    // Whatever is changed in the calendar and synced, nobody's access moves.
    let n = writes();
    let o = u.store.add_event(&draft(k, "Lunch", mon())).unwrap();
    let e = u.find("Lunch");
    let undo = u.store.remove_event(o, e.original_start, Scope::All).unwrap();
    u.store.undo_event(undo).unwrap();
    u.refresh(&s);
    assert_eq!(writes(), n);
}

/// Permissions of the calendar "cal".
fn perm(id: &str, mail: &str, role: &str, allowed: &[&str], removable: bool) -> Value { json!({ "id": id, "isRemovable": removable, "isInsideOrganization": true, "role": role, "allowedRoles": allowed, "emailAddress": if mail.is_empty() { json!({ "name": "My Organization" }) } else { json!({ "name": mail, "address": mail }) } }) }
#[test]
fn microsoft_shares_after_the_user_agreed_that_it_may_mail() {
    const ALL: [&str; 4] = ["freeBusyRead", "limitedRead", "read", "write"];
    let (p, g) = (Arc::new(Mutex::new(vec![perm("org", "", "freeBusyRead", &["none", "freeBusyRead", "limitedRead", "read", "write"], false), perm("deb", "deb@test.dev", "delegateWithPrivateEventAccess", &ALL, true)])), Arc::new(Mutex::new(Ms { scope: format!("openid {CALS}"), user: "me@test.dev".into(), ..Ms::default() })));
    let w = { let p = p.clone(); Web::start(move |q| {
        let (path, mut p) = (q.plain(), p.lock().unwrap());
        if path == "/me/calendars/cal" { return js(200, json!({ "canShare": true })) }
        if path == "/me/calendars/hol" { return js(200, json!({ "canShare": false })) }
        let Some(id) = path.strip_prefix("/me/calendars/cal/calendarPermissions") else { return graph(&g, q) };
        let i = p.iter().position(|x| x["id"] == id.trim_start_matches('/'));
        match (q.method.as_str(), i) {
            ("GET", _) => return js(200, json!({ "value": *p })),
            // Under its first address, which is not the one that was typed.
            ("POST", _) => { let b = q.json(); assert_eq!(b["isInsideOrganization"], false); let m = b["emailAddress"]["address"].as_str().unwrap().replace("alias", "main"); p.push(perm(&m, &m, b["role"].as_str().unwrap(), &ALL[..3], true)) }
            ("PATCH", Some(i)) => p[i]["role"] = q.json()["role"].clone(),
            ("DELETE", Some(i)) => { p.remove(i); }
            _ => return js(404, json!({})),
        }
        js(200, json!({}))
    }) };
    let mut s = Services { system: System(None), graph_calendar: w.url("/me/"), ..Services::default() };
    (s.microsoft.auth_url, s.microsoft.token_url) = (w.url("/auth"), w.url("/token"));
    let u = ugot(s);
    let e = |port| Endpoint::new("127.0.0.1", port, Security::Tls);
    let a = u.store.save_account(NewAccount { email: "me@test.dev".into(), name: String::new(), provider: Provider::Microsoft, auth: AuthKind::OAuth, settings: ServerSettings::imap(e(1), e(1), "me@test.dev") }).unwrap().id;
    sign_in(&u, a).unwrap();
    let k = u.calendar("Calendar MS");
    assert!(matches!(block_on(u.engine.sharing(u.calendar("Holidays"))).unwrap(), Shareable::No { .. }));
    let now = here(block_on(u.engine.sharing(k)).unwrap());
    assert_eq!((who(&now), now.mails), (list(&[("My Organization", Right::Busy), ("deb@test.dev", Right::Other)]), Mails::Maybe));
    assert!(now.people[0].who == Who::Organization && now.people[0].roles.len() == 4 && now.people[1].roles.is_empty() && now.link.is_none() && now.page.starts_with("https://outlook."));
    let writes = || w.count(|q| q.method != "GET" && q.path.contains("Permissions"));
    assert!(block_on(u.engine.share_calendar(k, "ann@else.dev".into(), Right::See, false)).unwrap_err().to_string().contains("not agreed"));
    assert!(block_on(u.engine.end_share(k, now.people[1].clone(), false)).is_err() && writes() == 0);
    let now = block_on(u.engine.share_calendar(k, "alias@else.dev".into(), Right::See, true)).unwrap();
    let p1 = one_of(&now, "main@else.dev");
    assert!(p1.role == Right::See && !p1.roles.contains(&Right::Change));
    let now = block_on(u.engine.change_share(k, p1, Right::Titles, true)).unwrap();
    let now = block_on(u.engine.end_share(k, one_of(&now, "main@else.dev"), true)).unwrap();
    let now = block_on(u.engine.end_share(k, now.people[0].clone(), true)).unwrap();
    assert_eq!(who(&now), list(&[("My Organization", Right::None), ("deb@test.dev", Right::Other)]));
    assert!(!now.people[0].removable && writes() == 4);
}

/// `kind`: what stands in the DAV header. `people`: the name of each at the server, and whether they may write.
#[derive(Default)]
struct Club { /// How the server begins its secret address, and what it says instead of one.
    names: Option<&'static str>, withholds: Option<&'static str>, /// Says yes and does nothing.
    stays: bool, kind: &'static str, people: BTreeMap<String, bool>, token: Option<u32>, made: u32, posts: Vec<String>, rights: &'static str, offer: Option<&'static str>, bodies: Vec<String> }
fn club(c: &Mutex<Club>, d: &Mutex<Dav>, q: &Req) -> Res {
    let mut c = c.lock().unwrap();
    let path = q.plain();
    let props = |href: &str, p: &str| format!("<D:response><D:href>{href}</D:href><D:propstat><D:prop>{p}</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>");
    let all = |s: String| res(207, format!("{}{s}</D:multistatus>", DAV.replace("xmlns:S", "xmlns:O=\"http://owncloud.org/ns\" xmlns:B=\"http://sabredav.org/ns\" xmlns:S")));
    let next = c.kind.contains("oc-");
    let offered = |state: &str| format!("<?xml version=\"1.0\"?><S:notification xmlns:S=\"http://calendarserver.org/ns/\" xmlns:D=\"DAV:\"><S:dtstamp>x</S:dtstamp><S:invite-notification><S:uid>u1</S:uid><D:href>mailto:me@test.dev</D:href><S:{state}/><S:access><S:read-write/></S:access><S:hosturl><D:href>/cal/ann/team/</D:href></S:hosturl><S:organizer><D:href>mailto:ann@test.dev</D:href><S:common-name>Ann</S:common-name></S:organizer><S:summary>Team</S:summary></S:invite-notification></S:notification>");
    match (q.method.as_str(), path.as_str()) {
        ("OPTIONS", _) => return res(200, "").head("DAV", format!("1, calendar-access, {}", c.kind)),
        ("PROPFIND", "/cal/me/work/") if q.body.contains("invite") => {
            let n = if next { "O" } else { "S" };
            assert_eq!(q.body.contains("<o:invite/>"), next);
            let users: String = c.people.iter().map(|(h, w)| format!("<{n}:user><D:href>{h}</D:href><{n}:common-name>{}</{n}:common-name><{n}:invite-{}/><{n}:access><{n}:{}/></{n}:access></{n}:user>", h.rsplit('/').next().unwrap(), if next { "accepted" } else { "noresponse" }, if *w { "read-write" } else { "read" })).collect();
            let url = c.token.filter(|_| c.withholds.is_none()).map(|t| format!("<S:publish-url><D:href>{}/public-calendars/t{t}</D:href></S:publish-url>", c.names.unwrap_or("http://127.0.0.1"))).unwrap_or_default();
            let more = c.withholds.map(|w| format!("<D:propstat><D:prop><S:{w}/></D:prop><D:status>HTTP/1.1 403 Forbidden</D:status></D:propstat></D:response>"));
            let props = |href: &str, p: &str| { let a = props(href, p); match &more { Some(m) => a.replace("</D:response>", m), None => a } };
            return all(props("/cal/me/work/", &format!("<D:resourcetype><D:collection/><C:calendar/></D:resourcetype><D:current-user-privilege-set><D:privilege><D:{}/></D:privilege></D:current-user-privilege-set><{n}:invite>{users}</{n}:invite>{url}", c.rights)))
        }
        ("REPORT", "/who/me/") => { assert!(q.body.contains("principal-property-search") && q.head("depth") == "0");
            return all(["ann", "bo"].iter().filter(|n| q.body.contains(&format!("{n}@test.dev"))).map(|n| props(&format!("/remote.php/dav/principals/users/{n}/"), &format!("<D:displayname>{n}</D:displayname><B:email-address>{n}@test.dev</B:email-address>"))).collect()) }
        ("POST", "/cal/me/work/") => {
            assert_eq!(q.head("content-type"), "application/xml; charset=utf-8");
            c.posts.push(q.body.clone());
            let href = q.body.split("<d:href>").nth(1).map(|s| s.split('<').next().unwrap().to_string());
            if q.body.contains("unpublish-calendar") { if !c.stays { c.token = None } } else if q.body.contains("publish-calendar") { c.made += 1; c.token = Some(c.made); return res(202, "") }
            // Whom it does not know it drops in silence.
            else if let Some(h) = href.filter(|h| !h.contains("nobody")) { if q.body.contains(":remove>") { c.people.remove(&h); } else { c.people.insert(h, q.body.contains("read-write")); } }
            return res(200, "")
        }
        ("PROPFIND", "/who/me/") if q.body.contains("notification-URL") => return all(props("/who/me/", if next { "" } else { "<S:notification-URL><D:href>/notes/</D:href></S:notification-URL>" })),
        ("PROPFIND", "/notes/") => return all(props("/notes/", "<D:resourcetype><D:collection/><S:notification/></D:resourcetype>") + &if c.offer.is_some() { props("/notes/1.xml", "<S:notificationtype><S:invite-notification/></S:notificationtype>") } else { String::new() }),
        ("GET", "/notes/1.xml") => return c.offer.map_or_else(|| res(404, ""), |o| res(200, offered(o))),
        ("POST", "/cal/me/") => { c.bodies.push(q.body.clone()); c.offer = Some("invite-accepted"); return res(200, "") }
        _ => {}
    }
    drop(c);
    dav(d, q)
}
fn club_server(c: Club) -> (Web, Arc<Mutex<Club>>, Ugot, Source, i64) {
    let c = Arc::new(Mutex::new(c));
    let (d, e) = (Mutex::new(Dav::default()), c.clone());
    let w = Web::start(move |q| club(&e, &d, q));
    let u = plain();
    let s = connect(&u, &w);
    let k = u.calendar("Work & more");
    (w, c, u, s, k)
}

#[test]
fn nextcloud_shares_with_people_it_knows_and_makes_a_secret_address() {
    let (_w, c, u, s, k) = club_server(Club { kind: "oc-resource-sharing, oc-calendar-publishing", rights: "write-acl", people: [("principal:principals/users/bo".to_string(), false)].into(), ..Club::default() });
    let now = here(block_on(u.engine.sharing(k)).unwrap());
    assert_eq!((who(&now), &now.roles[..], now.mails), (list(&[("bo", Right::See)]), &[Right::See, Right::Change][..], Mails::Maybe));
    let posts = || c.lock().unwrap().posts.len();
    let add = |m: &str, r| block_on(u.engine.share_calendar(k, m.into(), r, true));
    // It has only a name for them, and still nobody gets more by being added again.
    assert!(add("bo@test.dev", Right::Change).unwrap_err().to_string().contains("has access already"));
    assert!(add("nobody@test.dev", Right::See).unwrap_err().to_string().contains("knows nobody") && add("me@test.dev", Right::See).is_err() && add("ann@test.dev", Right::Busy).is_err() && posts() == 0);
    let now = add("ann@test.dev", Right::Change).unwrap();
    assert!(c.lock().unwrap().posts[0].contains("<o:set><d:href>principal:principals/users/ann</d:href><o:read-write/></o:set>"));
    let now = block_on(u.engine.change_share(k, one_of(&now, "ann"), Right::See, true)).unwrap();
    let now = block_on(u.engine.end_share(k, one_of(&now, "ann"), true)).unwrap();
    assert_eq!(who(&now), list(&[("bo", Right::See)]));
    let l = block_on(u.engine.set_calendar_link(k, Some(Right::See))).unwrap().link.unwrap();
    assert!(!l.public && l.address == "http://127.0.0.1/public-calendars/t1/?export", "{l:?}");
    // Not a second time: that would be another address.
    let n = posts();
    assert_eq!(block_on(u.engine.set_calendar_link(k, Some(Right::See))).unwrap().link.unwrap().address, l.address);
    assert_eq!(posts(), n);
    let l = block_on(u.engine.set_calendar_link(k, None)).unwrap().link.unwrap();
    assert!(l.role.is_none() && l.address.is_empty());
    c.lock().unwrap().rights = "read";
    assert!(matches!(block_on(u.engine.sharing(k)).unwrap(), Shareable::No { .. }));
    let o = block_on(u.engine.shared_with_me(s.id)).unwrap();
    assert!(o.list.is_empty() && !o.how.is_empty());
}

#[test]
fn a_server_with_invitations_to_share_in_both_directions() {
    let (_w, c, u, s, k) = club_server(Club { kind: "calendarserver-sharing", rights: "all", offer: Some("invite-noresponse"), ..Club::default() });
    let now = block_on(u.engine.share_calendar(k, "ann@test.dev".into(), Right::See, true)).unwrap();
    let p = one_of(&now, "ann@test.dev");
    assert!(p.joined == Joined::Waiting && now.link.is_none() && c.lock().unwrap().posts[0].contains("<s:set><d:href>mailto:ann@test.dev</d:href><s:read/></s:set>"));
    // Somebody whose address it does not say could be anybody.
    c.lock().unwrap().people.insert("urn:uuid:1".into(), true);
    assert!(block_on(u.engine.share_calendar(k, "bo@test.dev".into(), Right::See, true)).is_err() && c.lock().unwrap().posts.len() == 1);
    let o = block_on(u.engine.shared_with_me(s.id)).unwrap().list;
    assert_eq!((o.len(), o[0].from.as_str(), o[0].title.as_str(), o[0].role), (1, "Ann", "Team", Right::Change));
    block_on(u.engine.answer_share(s.id, o[0].clone(), true)).unwrap();
    let body = c.lock().unwrap().bodies[0].clone();
    assert!(["<s:invite-accepted/>", "<s:hosturl><d:href>/cal/ann/team/</d:href></s:hosturl>", "<s:in-reply-to>u1<"].iter().all(|x| body.contains(x)), "{body}");
    // Answered once.
    assert!(block_on(u.engine.answer_share(s.id, o[0].clone(), false)).is_err() && c.lock().unwrap().bodies.len() == 1 && block_on(u.engine.shared_with_me(s.id)).unwrap().list.is_empty());
}

#[test]
fn every_other_calendar_says_why_it_cannot_be_shared() {
    let (w, _) = dav_server(Dav::default());
    let u = plain();
    connect(&u, &w);
    let no = |k: i64| match block_on(u.engine.sharing(k)).unwrap() { Shareable::No { why } => why, x => panic!("{x:?}") };
    assert!(no(u.calendar("Work & more")).contains("lets no app share"));
    let own = u.store.calendars().unwrap()[0].id;
    assert!(no(own).contains("Send it as a file") && block_on(u.engine.share_calendar(own, "ann@test.dev".into(), Right::See, true)).is_err());
    assert!(block_on(u.engine.sharing(999)).is_err());
    let m = Mac::new(Access::Allowed, Access::Allowed);
    let v = with_mac(&m);
    let s = block_on(v.engine.add_system_calendars()).unwrap();
    assert!(matches!(block_on(v.engine.sharing(v.calendar("home"))).unwrap(), Shareable::Elsewhere { page, .. } if page.starts_with("https://")));
    assert!(!block_on(v.engine.shared_with_me(s.id)).unwrap().how.is_empty());
    // Known without asking them: no request, no password.
    for (host, name) in [("https://p42-caldav.icloud.com/1/", "iCloud"), ("https://caldav.fastmail.com/", "Fastmail")] {
        let s = u.store.save_calendar_source(&Source { id: 0, origin: Origin::CalDav, account_id: None, title: name.into(), address: host.into(), username: "me".into(), secret: "none".into(), mails: false, checked_at: None, error: None }).unwrap();
        let k = u.store.found_calendars(s.id, &[Remote { remote_id: format!("{host}x/"), name: name.into(), color: None, writable: true }]).unwrap()[0].id;
        assert!(matches!(block_on(u.engine.sharing(k)).unwrap(), Shareable::Elsewhere { page, why } if page.starts_with("https://") && why.contains(name)));
    }
}

#[test]
fn what_a_service_marks_as_private_stays_out_of_a_file() {
    let t = mon() + 9 * H;
    let (w, g) = google_server(goo());
    let mut v = gev("Clinic", t); v["visibility"] = "private".into(); g.lock().unwrap().put("priv", v);
    let (u, a) = with_google(&w);
    sign_in(&u, a).unwrap();
    let (_w, m, v, b) = with_ms(Ms::default());
    let mut e = mev("Clinic", t); e["sensitivity"] = "personal".into(); m.lock().unwrap().put("priv", e);
    sign_in(&v, b).unwrap();
    for (u, k) in [(&u, "Me"), (&v, "Calendar MS")] {
        let x = u.store.export_calendar(u.calendar(k), &Export::default()).unwrap();
        assert!(x.hidden == 1 && !x.ics.contains("Clinic") && x.ics.contains("SUMMARY:Busy"), "{k}");
        assert!(u.store.export_calendar(u.calendar(k), &Export { private: true, ..Export::default() }).unwrap().ics.contains("Clinic"));
    }
}

// ----------------------------------------------------------------- undo while a deletion is on its way

/// The service has deleted it, the answer got lost, and then the user takes it back.
fn undone_too_late(u: &Ugot, source: i64, title: &str, arrived: impl Fn() -> bool) {
    let o = u.find(title);
    let undo = u.store.remove_event(o.event_id, o.original_start, Scope::All).unwrap();
    u.until("the deletion", |_| arrived());
    u.until("the lost answer", |u| u.store.calendar_source(source).unwrap().unwrap().error.is_some());
    u.store.undo_event(undo).unwrap();
    for _ in 0..3 { let _ = block_on(u.engine.refresh_calendars(source)); }
    assert_eq!(u.week().iter().filter(|e| e.0 == title).count(), 1, "the event is lost: {:?}", u.week());
    assert!(u.store.source_uploads(source).unwrap() == 0 && !arrived(), "it is not back at the service");
}
#[test]
fn undo_after_a_lost_answer_keeps_the_event_caldav() {
    let (w, d) = dav_server(Dav::default());
    d.lock().unwrap().put("a.ics", &event("a@x", "Dentist", mon() + 9 * H, ""));
    let u = plain();
    let s = connect(&u, &w);
    d.lock().unwrap().drops = true;
    undone_too_late(&u, s.id, "Dentist", || d.lock().unwrap().files.is_empty());
}
#[test]
fn undo_after_a_lost_answer_keeps_the_event_google() {
    let (w, g) = google_server(goo());
    g.lock().unwrap().put("dent", gev("Dentist", mon() + 9 * H));
    let (u, a) = with_google(&w);
    let s = sign_in(&u, a).unwrap();
    g.lock().unwrap().drops = true;
    undone_too_late(&u, s.id, "Dentist", || g.lock().unwrap().events.values().all(|e| e["status"] == "cancelled"));
}
#[test]
fn undo_after_a_lost_answer_keeps_the_event_microsoft() {
    let (_w, g, u, a) = with_ms(Ms::default());
    g.lock().unwrap().put("dent", mev("Dentist", mon() + 9 * H));
    let s = sign_in(&u, a).unwrap();
    g.lock().unwrap().drops = true;
    undone_too_late(&u, s.id, "Dentist", || g.lock().unwrap().events.is_empty());
}
/// macOS is at it. A meeting cannot get its guests back, so undo must not look as if it had worked; anything else comes back.
#[test]
fn undo_while_the_mac_is_deleting() {
    let (m, t) = (Mac::new(Access::Allowed, Access::Allowed), mon() + 9 * H);
    meeting(&m, t);
    m.has("plain", draft(0, "Dentist", t + H));
    let u = with_mac(&m);
    let s = block_on(u.engine.add_system_calendars()).unwrap();
    for (title, back) in [("Meeting", false), ("Dentist", true)] {
        let o = u.find(title);
        m.slow.store(true, SeqCst);
        let undo = if back { u.store.remove_event(o.event_id, o.original_start, Scope::All) } else { u.store.remove_event_and_tell(o.event_id, o.original_start, Scope::All) }.unwrap();
        u.until("macOS to take it", |_| m.taken.lock().unwrap().iter().any(|x| x == title));
        assert!(back || u.store.undo_tells(&undo).unwrap(), "the guests hear about it now");
        let r = if back { u.store.undo_event(undo) } else { u.store.undo_event_and_tell(undo) };
        m.slow.store(false, SeqCst);
        assert_eq!(r.is_ok(), back, "{title}: {r:?}");
        if let Err(e) = r { assert!(e.to_string().contains("Calendar app"), "{e}") }
        for _ in 0..3 { u.refresh(&s) }
        assert_eq!((u.week().iter().filter(|e| e.0 == title).count(), m.titles().iter().filter(|x| *x == title).count()), if back { (1, 1) } else { (0, 0) }, "{title}");
    }
}
/// The guests have a cancellation. Undo asks first, and then they are invited again, also when nobody knew yet whether the deletion had arrived.
/// Whoever says no has it deleted everywhere, as the guests heard.
#[test]
fn undo_of_a_meeting_that_was_cancelled_invites_the_guests_again() {
    use ugot_core::calendar::changes::{keep, question, undo, undo_and_tell, Change, Told, Undone};
    for service in ["google", "microsoft", "caldav"] { for (lost, again) in [(false, true), (true, true), (false, false)] {
        let what = format!("{service}, answer lost {lost}, undone {again}");
        let (g, m, d) = (Arc::new(Mutex::new(goo())), Arc::new(Mutex::new(Ms { scope: format!("openid email profile {CALS}"), user: "me@test.dev".into(), ..Ms::default() })), Arc::new(Mutex::new(Dav { serves: true, ..Dav::default() })));
        let w = { let (g, m, d) = (g.clone(), m.clone(), d.clone()); Web::start(move |q| match service { "google" => google(&g, q), "microsoft" => graph(&m, q), _ => dav(&d, q) }) };
        let (u, s) = match service { "google" => { let (u, a) = with_google(&w); let s = sign_in(&u, a).unwrap(); (u, s) } "microsoft" => { let (u, a) = on_ms(&w); let s = sign_in(&u, a).unwrap(); (u, s) } _ => {
            d.lock().unwrap().put("a.ics", &event("a@x", "Lunch", mon() + 9 * H, "ORGANIZER:mailto:me@test.dev\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:me@test.dev\r\nATTENDEE:mailto:bo@test.dev\r\n"));
            let u = plain(); let s = connect(&u, &w); (u, s)
        } };
        let mails = || match service { "google" => g.lock().unwrap().mailed.clone(), "microsoft" => m.lock().unwrap().mails.clone(), _ => d.lock().unwrap().mailed.clone() }.iter().filter(|x| x.contains("bo@test.dev") || x.starts_with("Lunch")).count();
        let there = || match service { "google" => g.lock().unwrap().events.values().filter(|e| e["status"] != "cancelled").count(), "microsoft" => m.lock().unwrap().events.len(), _ => d.lock().unwrap().files.len() };
        // Such a CalDAV server has it already. The others mail the invitation.
        if service != "caldav" { u.store.add_event_and_tell(&EventDraft { guests: vec![bo()], ..draft(u.calendar(if service == "google" { "Me" } else { "Calendar MS" }), "Lunch", mon() + 9 * H) }).unwrap(); }
        for _ in 0..2 { u.refresh(&s) }
        let invited = mails();
        assert!((invited > 0) == (service != "caldav") && there() == 1, "{what}: {invited}");
        if lost { match service { "google" => g.lock().unwrap().drops = true, "microsoft" => m.lock().unwrap().drops = true, _ => d.lock().unwrap().drops = true } }
        let c = Change::Remove(Box::new(u.find("Lunch")), Scope::All);
        let (guests, _) = question(&u.store, &c).unwrap();
        let kept = keep(&u.store, &c, Told::Service, &guests, &ugot_core::zones::Zone::fixed(0).unwrap()).unwrap();
        u.until("the cancellation", |_| there() == 0);
        if lost { u.until("the lost answer", |u| u.store.calendar_source(s.id).unwrap().unwrap().error.is_some()) } else { u.refresh(&s) }
        let cancelled = mails();
        assert!(cancelled > invited, "{what}");
        let Undone::Ask(q) = undo(&u.store, &kept.text, &kept.back).unwrap() else { panic!("{what}: undone without a question") };
        assert!(q.title.contains("mail the guests again"), "{what}: {q:?}");
        if again { undo_and_tell(&u.store, &kept.text, &kept.back).unwrap(); }
        for _ in 0..3 { let _ = block_on(u.engine.refresh_calendars(s.id)); }
        assert_eq!((there(), u.week().len(), u.store.source_uploads(s.id).unwrap()), if again { (1, 1, 0) } else { (0, 0, 0) }, "{what}");
        assert_eq!(mails() > cancelled, again, "{what}: {} after {cancelled}", mails());
        if again { assert!(u.find("Lunch").event.guests.iter().any(|g| g.email == "bo@test.dev"), "{what}") }
    } }
}
/// Several deletions wait, and one that was taken back before its turn never leaves.
#[test]
fn a_deletion_that_was_taken_back_in_time_never_leaves() {
    let (m, t) = (Mac::new(Access::Allowed, Access::Allowed), mon() + 9 * H);
    m.has("a", draft(0, "First", t));
    meeting(&m, t + H);
    let u = with_mac(&m);
    let s = block_on(u.engine.add_system_calendars()).unwrap();
    let (a, b) = (u.find("First"), u.find("Meeting"));
    m.slow.store(true, SeqCst);
    u.store.remove_event(a.event_id, a.original_start, Scope::All).unwrap();
    let undo = u.store.remove_event_and_tell(b.event_id, b.original_start, Scope::All).unwrap();
    u.until("the first", |_| !m.taken.lock().unwrap().is_empty());
    u.store.undo_event(undo).unwrap();
    m.slow.store(false, SeqCst);
    for _ in 0..3 { u.refresh(&s) }
    assert_eq!((&m.taken.lock().unwrap()[..], u.find("Meeting").event.guests.len()), (&["First".to_string()][..], 2));
}
/// Nothing was sent while the service cannot be reached, so taking a deletion back is nobody else's business.
#[test]
fn undo_of_a_deletion_that_never_left() {
    let (g, off) = (Arc::new(Mutex::new(goo())), Arc::new(std::sync::atomic::AtomicBool::new(false)));
    let w = { let (g, off) = (g.clone(), off.clone()); Web::start(move |q| if off.load(SeqCst) { res(503, "") } else { google(&g, q) }) };
    let mut e = gev("Lunch", mon() + 9 * H);
    e["organizer"] = json!({ "email": "me@test.dev", "self": true });
    e["attendees"] = json!([{ "email": "me@test.dev", "self": true, "organizer": true, "responseStatus": "accepted" }, { "email": "ann@test.dev", "responseStatus": "accepted" }]);
    g.lock().unwrap().put("lunch", e);
    let (u, a) = with_google(&w);
    let s = sign_in(&u, a).unwrap();
    let o = u.find("Lunch");
    off.store(true, SeqCst);
    let undo = u.store.remove_event_and_tell(o.event_id, o.original_start, Scope::All).unwrap();
    assert!(block_on(u.engine.refresh_calendars(s.id)).is_err() && !u.store.undo_tells(&undo).unwrap());
    u.store.undo_event(undo).unwrap();
    off.store(false, SeqCst);
    u.refresh(&s);
    assert_eq!((u.find("Lunch").event.guests.len(), g.lock().unwrap().mailed.len()), (2, 0));
}

// ----------------------------------------------------------------- online meetings

fn bo() -> Guest { Guest { email: "bo@test.dev".into(), name: "Bo".into(), answer: Answer::Waiting, organizer: false } }
fn way(u: &Ugot, title: &str) -> Option<String> { u.find(title).join }

#[test]
fn google_makes_the_meeting_with_the_event() {
    let t = mon() + 9 * H;
    let (w, g) = google_server(goo());
    let (u, a) = with_google(&w);
    let s = sign_in(&u, a).unwrap();
    let k = u.calendar("Me");
    let mut e = u.store.subscribe();
    // Nothing is asked for unless the user wanted one.
    let plain = u.store.add_event(&draft(k, "Plain", t)).unwrap();
    // One request makes both, so the guests' mail has the link in it.
    w.forget();
    let id = u.store.add_event_online(&EventDraft { guests: vec![bo()], ..draft(k, "Call", t + H) }, true, Some(true)).unwrap();
    assert_eq!(w.count(|_| true), 0);
    u.refresh(&s);
    assert_eq!((w.count(|r| r.method == "POST"), w.count(|r| r.path.contains("conferenceDataVersion"))), (2, 1));
    assert!(way(&u, "Call").unwrap().starts_with("https://meet.google.com/abc-") && way(&u, "Plain").is_none());
    assert!(g.lock().unwrap().mailed.contains(&"bo@test.dev".to_string()));
    // Moving it says nothing about the meeting, which stays.
    let (o, link) = (u.find("Call"), way(&u, "Call"));
    u.store.change_event_and_tell(id, o.original_start, Scope::All, &EventDraft { start: t + 2 * H, end: t + 3 * H, notes: "Agenda".into(), ..o.event }).unwrap();
    u.refresh(&s);
    assert_eq!((way(&u, "Call"), w.count(|r| r.path.contains("conferenceDataVersion"))), (link.clone(), 1));
    // Off, and back as the same one.
    let o = u.find("Call");
    let undo = u.store.change_event_online(id, o.original_start, Scope::All, &o.event, true, Some(false)).unwrap();
    u.refresh(&s);
    assert!(way(&u, "Call").is_none() && g.lock().unwrap().titled("Call")["conferenceData"].is_null());
    u.store.undo_event_and_tell(undo).unwrap();
    u.refresh(&s);
    assert_eq!((way(&u, "Call"), g.lock().unwrap().titled("Call")["hangoutLink"].as_str().map(String::from)), (link.clone(), link));
    // Onto an event that is there already, and undone.
    let o = u.find("Plain");
    let undo = u.store.change_event_online(plain, o.original_start, Scope::All, &o.event, false, Some(true)).unwrap();
    u.refresh(&s);
    assert!(way(&u, "Plain").is_some());
    u.store.undo_event(undo).unwrap();
    u.refresh(&s);
    assert!(way(&u, "Plain").is_none() && g.lock().unwrap().titled("Plain")["conferenceData"].is_null());
    // One day of a series.
    let id = u.store.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=3".into(), ..draft(k, "Daily", t + 5 * H) }).unwrap();
    u.refresh(&s);
    u.store.change_event_online(id, t + D + 5 * H, Scope::This, &draft(k, "Daily", t + D + 5 * H), false, Some(true)).unwrap();
    u.refresh(&s);
    assert_eq!(u.store.occurrences(t, t + 3 * D).unwrap().iter().filter(|o| o.event.title == "Daily").map(|o| o.join.is_some()).collect::<Vec<_>>(), [false, true, false]);
    assert!(alerts(&mut e).is_empty());
}

#[test]
fn google_without_a_meeting_the_event_stays() {
    let t = mon() + 9 * H;
    let (w, g) = google_server(goo());
    let (u, a) = with_google(&w);
    let s = sign_in(&u, a).unwrap();
    let k = u.calendar("Me");
    let mut e = u.store.subscribe();
    let set = |m| g.lock().unwrap().meets = m;
    set(Meets::Later);
    u.store.add_event_online(&draft(k, "Later", t), false, Some(true)).unwrap();
    u.refresh(&s);
    assert_eq!((way(&u, "Later").as_deref(), alerts(&mut e).len()), (Some("https://meet.google.com/late"), 0));
    for (m, title, why) in [(Meets::Never, "Never", "Google did not make one"), (Meets::Refuses, "Refused", "invalidConference")] {
        set(m);
        u.store.add_event_online(&draft(k, title, t + H), false, Some(true)).unwrap();
        u.refresh(&s);
        let said = alerts(&mut e);
        assert!(said.len() == 1 && said[0].contains(title) && said[0].contains(why), "{said:?}");
        assert!(way(&u, title).is_none() && u.find(title).event.calendar_id == k && u.store.source_uploads(s.id).unwrap() == 0);
        assert_eq!(u.store.meeting(&u.find(title)).unwrap(), calendar::meetings::Meeting::None);
        g.lock().unwrap().titled(title);
        // The same onto one that is there.
        let o = u.find("Later");
        if m == Meets::Never { u.store.change_event_online(o.event_id, o.original_start, Scope::All, &o.event, false, Some(false)).unwrap(); } else { u.store.change_event_online(o.event_id, o.original_start, Scope::All, &EventDraft { notes: "kept".into(), ..o.event }, false, Some(true)).unwrap(); }
        u.refresh(&s);
        assert_eq!(alerts(&mut e).len(), usize::from(m == Meets::Refuses));
    }
    assert!(u.find("Later").event.notes == "kept" && way(&u, "Later").is_none());
}

#[test]
fn microsoft_makes_the_meeting_with_the_event() {
    let t = mon() + 9 * H;
    let (w, g, u, a) = with_ms(Ms::default());
    let s = sign_in(&u, a).unwrap();
    let k = u.calendar("Calendar MS");
    let mut e = u.store.subscribe();
    let id = u.store.add_event_online(&EventDraft { guests: vec![bo()], notes: "Agenda".into(), ..draft(k, "Call", t) }, true, Some(true)).unwrap();
    u.refresh(&s);
    assert!(way(&u, "Call").unwrap().starts_with("https://teams.microsoft.com/l/meetup-join/"));
    assert_eq!(std::mem::take(&mut g.lock().unwrap().mails), ["Call: 1"]);
    // Its words are in the notes now, and later changes do not touch them.
    let o = u.find("Call");
    assert!(o.event.notes.starts_with("Agenda") && o.event.notes.contains("Join: https://teams"));
    u.store.change_event_and_tell(id, o.original_start, Scope::All, &EventDraft { start: t + H, end: t + 2 * H, ..o.event }).unwrap();
    u.refresh(&s);
    assert_eq!((u.find("Call").event.start, alerts(&mut e).len(), w.count(|r| r.body.contains("isOnlineMeeting"))), (t + H, 0, 1));
    // It stays, and undo says so before anything happens.
    let id = u.store.add_event(&draft(k, "Plain", t + 3 * H)).unwrap();
    u.refresh(&s);
    let o = u.find("Plain");
    let undo = u.store.change_event_online(id, o.original_start, Scope::All, &o.event, false, Some(true)).unwrap();
    u.refresh(&s);
    assert!(way(&u, "Plain").is_some() && u.store.undo_event(undo).unwrap_err().to_string().contains("Teams"));
    // One day of a series.
    let id = u.store.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=3".into(), ..draft(k, "Daily", t + 5 * H) }).unwrap();
    u.refresh(&s);
    u.store.change_event_online(id, t + D + 5 * H, Scope::This, &draft(k, "Daily", t + D + 5 * H), false, Some(true)).unwrap();
    u.refresh(&s);
    assert_eq!(u.store.occurrences(t, t + 3 * D).unwrap().iter().filter(|o| o.event.title == "Daily").map(|o| o.join.is_some()).collect::<Vec<_>>(), [false, true, false]);
    assert!(alerts(&mut e).is_empty());
    // An account without Teams, in both ways of saying so.
    for (personal, title, why) in [(true, "Private", "work or school"), (false, "Refused", "said 400")] {
        (g.lock().unwrap().personal, g.lock().unwrap().no_teams) = (personal, !personal);
        u.store.add_event_online(&draft(k, title, t + 6 * H), false, Some(true)).unwrap();
        u.refresh(&s);
        let said = alerts(&mut e);
        assert!(said.len() == 1 && said[0].contains(title) && said[0].contains(why), "{said:?}");
        assert!(way(&u, title).is_none() && u.find(title).event.calendar_id == k && u.store.source_uploads(s.id).unwrap() == 0);
    }
}

// ----------------------------------------------------------------- more about one event

/// The events of a trip obey the same rule as others: what somebody else wrote into them at the service, and the user left alone, is not sent.
#[test]
fn a_flight_that_is_late_sends_its_times_and_nothing_else() {
    use ugot_core::calendar::flights::*;
    let t = mon() + 9 * H;
    let (w, g) = google_server(goo());
    let (u, a) = with_google(&w);
    let s = sign_in(&u, a).unwrap();
    let f = Flight { number: "LH506".into(), from: Stop::new("FRA"), to: Stop::new("GRU"), departs: t, arrives: t + 12 * H, boards: None, code: String::new(), travellers: vec![], seat: String::new(), desk: String::new(), belt: String::new(), logo: Default::default() };
    let (id, _) = u.store.add_flight(u.calendar("Me"), &f, &Choices::default(), None).unwrap();
    u.refresh(&s);
    let parts = || u.store.trip(id).unwrap().unwrap().events.iter().map(|p| p.1).collect::<Vec<_>>();
    let all: Vec<(String, Value)> = g.lock().unwrap().events.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    assert!(all.len() > 1 && all.len() == parts().len(), "{} at Google, {} here", all.len(), parts().len());
    // Private and red, by another app.
    for (k, mut v) in all { (v["visibility"], v["colorId"]) = ("private".into(), "11".into()); g.lock().unwrap().put(&k, v); }
    u.refresh(&s);
    w.forget();
    let late = Seen { flight: f.clone(), status: Status::Delayed, departs: Some(t + H), arrives: Some(t + 13 * H) };
    u.store.seen_flight(id, "made up", &late, t - D).unwrap();
    u.refresh(&s);
    let sent = || w.seen.lock().unwrap().iter().filter(|r| !matches!(&*r.method, "GET") && r.path != "/token").map(|r| (r.method.clone(), r.json())).collect::<Vec<_>>();
    assert!(sent().is_empty(), "news alone changes nothing: {:?}", sent());
    let undo = u.store.take_news(id).unwrap();
    u.refresh(&s);
    let check = |n: usize| {
        let sent = sent();
        assert_eq!(sent.len(), n, "{sent:?}");
        for (m, v) in &sent {
            assert_eq!(m, "PATCH");
            for k in v.as_object().unwrap().keys() { assert!(["start", "end", "summary", "description"].contains(&k.as_str()), "{k} in {v}") }
        }
        for v in g.lock().unwrap().events.values() { assert!(v["visibility"] == "private" && v["colorId"] == "11", "{v}") }
    };
    check(parts().len());
    w.forget();
    u.store.undo_event(undo).unwrap();
    u.refresh(&s);
    check(parts().len());
    // With a guest the service mails, and only when the user said so, for the flight alone.
    use ugot_core::calendar::changes::{self, Change, Told, Undone};
    let fly = u.store.trip(id).unwrap().unwrap().events.iter().find(|e| e.0 == Part::Fly).unwrap().1;
    let o = { let t = mon(); u.store.occurrences(t, t + 7 * D).unwrap().into_iter().find(|o| o.event_id == fly).unwrap() };
    u.store.change_event(fly, o.original_start, Scope::All, &EventDraft { guests: vec![Guest { email: "bo@test.dev".into(), name: String::new(), answer: Answer::Waiting, organizer: false }], ..o.event }).unwrap();
    u.refresh(&s);
    for told in [Told::Nobody, Told::Service] {
        w.forget();
        let c = Change::Flight(id, Wish::News);
        let (guests, q) = changes::question(&u.store, &c).unwrap();
        assert_eq!((guests.len(), q.unwrap().ways.iter().map(|w| w.1).collect::<Vec<_>>()), (1, vec![Told::Service, Told::Nobody]));
        let k = changes::keep(&u.store, &c, told, &guests, &ugot_core::zones::Zone::here()).unwrap();
        u.refresh(&s);
        let mailing = w.seen.lock().unwrap().iter().filter(|r| r.method == "PATCH" && r.path.contains("sendUpdates=all")).count();
        assert_eq!((k.letters.len(), mailing), (0, usize::from(told == Told::Service)));
        // The guests would hear again, so that is asked.
        match changes::undo(&u.store, &k.text, &k.back).unwrap() {
            Undone::Done(_) => assert!(told == Told::Nobody),
            Undone::Ask(_) => { assert!(told == Told::Service); changes::undo_and_tell(&u.store, &k.text, &k.back).unwrap(); }
        }
        u.refresh(&s);
    }
}
/// A flight ends by another clock, and some of it is nobody else's business. What a service cannot keep is not promised.
#[test]
fn a_flight_a_color_and_a_secret_on_every_service() {
    use ugot_core::colors::{COLORS, GOOGLE};
    let t = mon() + 9 * H;
    let flight = |k: i64| EventDraft { zone: "America/Mexico_City".into(), end_zone: "Europe/Madrid".into(), private: true, color: Some(0xD00000), end: t + 11 * H, ..draft(k, "Flight", t) };
    let checks = |u: &Ugot, s: &Source, calendar: &str, color: Option<u32>, again: &dyn Fn() -> (Ugot, Source)| {
        u.store.add_event(&flight(u.calendar(calendar))).unwrap();
        u.refresh(s);
        let (v, s2) = again();
        for u in [u, &v] {
            let e = u.find("Flight").event;
            assert_eq!((e.zone.as_str(), e.end_zone.as_str(), e.private, e.color, e.end), ("America/Mexico_City", "Europe/Madrid", true, color, t + 11 * H), "{calendar}");
        }
        // Taken back, also on the other computer.
        let o = u.find("Flight");
        u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { end_zone: String::new(), private: false, color: None, ..o.event }).unwrap();
        u.refresh(s); v.refresh(&s2);
        let e = v.find("Flight").event;
        assert_eq!((e.zone.as_str(), e.end_zone.as_str(), e.private, e.color), ("America/Mexico_City", "", false, None), "{calendar}");
        assert_eq!(u.store.source_uploads(s.id).unwrap(), 0);
    };
    let (w, g) = google_server(goo());
    let google = || { let (u, a) = with_google(&w); let s = sign_in(&u, a).unwrap(); (u, s) };
    let (u, s) = google();
    checks(&u, &s, "Me", Some(GOOGLE[10].1), &google);
    assert!(g.lock().unwrap().titled("Flight")["visibility"] == "default");
    let (w, _g, ..) = with_ms(Ms::default());
    let microsoft = || { let (u, a) = on_ms(&w); let s = sign_in(&u, a).unwrap(); (u, s) };
    let (u, s) = microsoft();
    checks(&u, &s, "Calendar MS", None, &microsoft);
    let (w, d) = dav_server(Dav::default());
    let dav = || { let u = plain(); let s = connect_again(&u, &w); (u, s) };
    let (u, s) = dav();
    checks(&u, &s, "Work & more", Some(COLORS[2].1), &dav);
    let file = d.lock().unwrap().text("Flight");
    assert!(!file.contains("CLASS") && !file.contains("COLOR"), "{file}");
}

// ----------------------------------------------------------------- after the update

/// The database that the code of 0.1.6 wrote, with changes that still waited, and what its servers had then: private events, other colors,
/// another clock at the end, series with a private time. Made up from beginning to end.
struct Old { dir: std::path::PathBuf, had: Value, store: Option<Store>, g: Arc<Mutex<Goo>>, m: Arc<Mutex<Ms>>, d: Arc<Mutex<Dav>>, mac: Arc<Mac>, webs: [Web; 3] }
impl Drop for Old { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.dir); } }
const THEN: &str = "2027-03-01T09:00:00Z";
fn old(name: &str) -> Old { old_from("0.1.6", name) }
fn old_from(file: &str, name: &str) -> Old {
    let from = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/old");
    let had: Value = serde_json::from_str(&std::fs::read_to_string(from.join(format!("{file}.json"))).unwrap()).unwrap();
    let events = |k: &str| -> BTreeMap<String, Value> { serde_json::from_value(had[k]["events"].clone()).unwrap() };
    let (gw, g) = google_server(Goo { n: had["google"]["n"].as_u64().unwrap(), events: events("google"), ..goo() });
    let m = Arc::new(Mutex::new(Ms { n: had["microsoft"]["n"].as_u64().unwrap(), events: events("microsoft"), scope: format!("openid email profile {CALS}"), user: "ms@test.dev".into(), ..Ms::default() }));
    let mw = { let m = m.clone(); Web::start(move |q| graph(&m, q)) };
    let (dw, d) = dav_server(Dav { n: had["dav"]["n"].as_u64().unwrap(), files: serde_json::from_value(had["dav"]["files"].clone()).unwrap(), ..Dav::default() });
    let mac = Mac::new(Access::Allowed, Access::Allowed);
    for e in had["mac"].as_array().unwrap() { mac.events.lock().unwrap().push((e[0].as_str().unwrap().into(), e[1].as_str().unwrap().into(), serde_json::from_value(e[2].clone()).unwrap(), vec![])) }
    let dir = std::env::temp_dir().join(format!("ugot-old-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ugot.db");
    std::fs::copy(from.join(format!("{file}.db")), &path).unwrap();
    // The server is behind another door today. Nothing else is touched.
    { let c = rusqlite::Connection::open(&path).unwrap();
      c.execute_batch(&format!("PRAGMA key = \"x'{}'\";", "07".repeat(32))).unwrap();
      assert_eq!(c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), 14);
      let (was, now) = (format!(":{}/", had["dav_port"]), format!(":{}/", dw.port));
      for (t, f) in [("calendar_sources", "address"), ("calendars", "remote_id")] { c.execute(&format!("UPDATE {t} SET {f} = replace({f}, ?, ?)"), [&was, &now]).unwrap(); } }
    let store = Some(Store::open(&path, &[7; 32]).unwrap());
    Old { dir, had, store, g, m, d, mac, webs: [gw, mw, dw] }
}
impl Old {
    fn store(&self) -> &Store { self.store.as_ref().unwrap() }
    fn all(&self) -> Vec<Occurrence> { let t = zones::rfc3339(THEN).unwrap(); self.store().occurrences(t - D, t + 40 * D).unwrap() }
    fn find(&self, title: &str) -> Occurrence { self.all().into_iter().find(|o| o.event.title == title).unwrap_or_else(|| panic!("no {title}")) }
    fn change(&self, title: &str, scope: Scope, f: impl Fn(&mut EventDraft)) { let o = self.find(title); let mut d = o.event.clone(); f(&mut d); self.store().change_event(o.event_id, o.original_start, scope, &d).unwrap(); }
    /// Starts Ugot, and waits until nothing is left to send.
    fn start(&self) -> Ugot {
        let secrets = Arc::new(MemorySecrets::default());
        for (k, v) in self.had["secrets"].as_object().unwrap() { secrets.set(k, v.as_str().unwrap()).unwrap() }
        let mut s = Services { system: System(Some(self.mac.clone())), google_calendar: self.webs[0].url("/cal/"), graph_calendar: self.webs[1].url("/me/"), ..Services::default() };
        (s.google.auth_url, s.google.token_url, s.microsoft.auth_url, s.microsoft.token_url) = (self.webs[0].url("/auth"), self.webs[0].url("/token"), self.webs[1].url("/auth"), self.webs[1].url("/token"));
        let client = || Some(OAuthClient { id: "client-1".into(), secret: None });
        let u = Ugot { engine: Engine::start_with(self.store().clone(), secrets.clone(), Config { google: client(), microsoft: client(), google_calendar: true, google_sharing: true, ..Config::default() }, s).unwrap(), store: self.store().clone(), secrets };
        self.sync(&u);
        u
    }
    fn sync(&self, u: &Ugot) { for s in u.store.calendar_sources().unwrap() { u.refresh(&s); assert_eq!(u.store.source_uploads(s.id).unwrap(), 0, "{}", s.title) } }
    /// Who may see what, the colors and the clocks at every service, by the name of the event there.
    fn there(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for (id, e) in &self.g.lock().unwrap().events { out.insert(format!("google {id}"), format!("{} {} {} {}", e["visibility"], e["colorId"], e["start"]["timeZone"], e["end"]["timeZone"])); }
        for (id, e) in &self.m.lock().unwrap().events { for x in [e].into_iter().chain(e["exceptionOccurrences"].as_array().into_iter().flatten()) { out.insert(format!("microsoft {id} {}", x["originalStart"]), format!("{} {} {} {}", x["sensitivity"], x["showAs"], x["originalStartTimeZone"], x["originalEndTimeZone"])); } }
        for (id, (_, f)) in &self.d.lock().unwrap().files { out.insert(format!("caldav {id}"), f[f.find("BEGIN:VEVENT").unwrap()..].lines().filter(|l| ["CLASS", "COLOR", "DTSTART", "DTEND", "RECURRENCE-ID"].iter().any(|n| l.starts_with(n))).collect::<Vec<_>>().join(" ")); }
        out
    }
}

#[test]
fn an_update_from_0_1_6_opens_no_private_event() { opens_no_private_event(old("waits")) }
/// The iPhone build 202612280823, which wrote the versions of the system's events in a way of its own.
#[test]
fn an_update_on_the_iphone_loses_nothing_that_waited() { opens_no_private_event(old_from("iphone-0823", "phone")) }
fn opens_no_private_event(o: Old) {
    let was = o.there();
    let mut heard = o.store().subscribe();
    // Known before anything was asked, also of what waits.
    for t in ["G Clinic", "G Secret", "G Wait 2", "G Class", "G Class late", "G Choir late 2", "D Clinic", "D Secret", "D Wait 2", "D Class late", "D Choir late 2"] { assert!(o.find(t).event.private, "{t}") }
    for t in ["G Open", "G Lunch", "D Lunch"] { assert!(!o.find(t).event.private, "{t}") }
    assert_eq!((o.find("G Clinic").event.color, o.find("D Wait 2").event.color.is_some()), (Some(0xD50000), true));
    for t in ["G Flight", "D Flight"] { assert_eq!(o.find(t).event.end_zone, "Asia/Tokyo", "{t}") }
    // Nobody can know it of these yet, so they are nothing for others.
    let k = o.find("M Clinic").event.calendar_id;
    let x = o.store().export_calendar(k, &calendar::Export::default()).unwrap();
    assert!(!x.ics.contains("SUMMARY:M ") && x.hidden > 0, "{}", x.ics);
    // Changed after the update and before the first look.
    for t in ["G Secret", "G Flight", "G Open", "G Class late", "M Clinic", "M Secret", "M Flight", "M Class late", "D Secret", "D Flight", "D Class late"] { o.change(t, Scope::This, |d| d.place = "Room 2".into()) }
    o.change("G Clinic", Scope::All, |d| d.alerts = vec![5]);
    o.change("D Clinic", Scope::All, |d| d.alerts = vec![5]);
    let u = o.start();
    let apart: Vec<_> = o.there().into_iter().filter(|(k, v)| was[k] != *v).map(|(k, v)| (was[&k].clone(), k, v)).collect();
    assert!(apart.is_empty(), "{apart:#?}");
    // All of it arrived.
    { let (g, m, d) = (o.g.lock().unwrap(), o.m.lock().unwrap(), o.d.lock().unwrap());
      for t in ["G Wait 2", "G Choir late 2"] { g.titled(t); }
      for t in ["G Secret", "G Flight", "G Class late"] { assert_eq!(g.titled(t)["location"], "Room 2") }
      for t in ["M Wait 2", "M Choir late 2"] { m.titled(t); }
      for t in ["M Clinic", "M Secret", "M Flight", "M Class late"] { assert_eq!(m.titled(t)["location"]["displayName"], "Room 2") }
      for t in ["D Wait 2", "D Choir late 2"] { d.text(t); }
      assert!(d.files.values().filter(|f| f.1.contains("LOCATION:Room 2")).count() == 3); }
    let mut mac = o.mac.titles(); mac.sort();
    assert_eq!(mac, ["S Call 2", "S Lunch", "S Wait 2"]);
    assert_eq!(alerts(&mut heard), Vec::<String>::new());
    // And here the first look brought the rest.
    for t in ["M Clinic", "M Secret", "M Wait 2", "M Class late", "M Choir late 2", "G Class late"] { assert!(o.find(t).event.private, "{t}") }
    assert!(!o.find("M Lunch").event.private && o.find("M Flight").event.end_zone == "Asia/Tokyo");
    assert!(o.store().export_calendar(k, &calendar::Export::default()).unwrap().ics.contains("SUMMARY:M Lunch"));
    // What the user does change goes up.
    for t in ["G Clinic", "M Clinic", "D Clinic", "G Class late", "M Class late", "D Class late"] { o.change(t, Scope::This, |d| d.private = false) }
    o.change("G Lunch", Scope::All, |d| d.private = true);
    o.sync(&u);
    let now = o.there();
    let changed: Vec<&str> = now.iter().filter(|(k, v)| was[*k] != **v).map(|(k, _)| k.as_str()).collect();
    assert_eq!(changed.len(), 7, "{changed:?}");
    assert!(now["google lunch"].starts_with("\"private\"") && now["google clinic"].starts_with("\"default\"") && now["microsoft clinic null"].starts_with("\"normal\"") && !now["caldav /cal/me/work/clinic.ics"].contains("CLASS"), "{now:#?}");
}
#[test]
fn before_the_first_look_nothing_private_moves_into_the_open() {
    let o = old("moves");
    let own = o.store().calendars().unwrap()[0].id;
    for t in ["G Clinic", "M Clinic", "D Clinic"] { o.change(t, Scope::All, |d| d.calendar_id = own) }
    o.change("M Class late", Scope::This, |d| d.calendar_id = own);
    let x = o.store().export_calendar(own, &calendar::Export::default()).unwrap();
    assert!(x.hidden == 4 && !x.ics.contains("Cl"), "{}", x.ics);
    // Of a series the rest is another event.
    let class = zones::rfc3339(THEN).unwrap() + 14 * D;
    for t in ["G Class", "M Class", "D Class"] { let e = o.all().into_iter().find(|e| e.event.title == t && e.event.start > class).unwrap(); o.store().change_event(e.event_id, e.original_start, Scope::Following, &EventDraft { title: format!("{t} anew"), ..e.event.clone() }).unwrap(); }
    let _u = o.start();
    assert_eq!(o.g.lock().unwrap().titled("G Class anew")["visibility"], "private");
    assert_eq!(o.m.lock().unwrap().titled("M Class anew")["sensitivity"], "private");
    assert!(o.d.lock().unwrap().text("D Class anew").contains("CLASS:PRIVATE"));
}

/// What a service was asked to change, in an order that does not depend on chance, and without the time of writing.
fn sent(w: &Web) -> Vec<Value> {
    let mut v: Vec<Value> = w.seen.lock().unwrap().iter().filter(|r| ["POST", "PATCH", "PUT", "DELETE"].contains(&&*r.method) && r.path != "/token").map(|r| {
        let body = serde_json::from_str(&r.body).unwrap_or_else(|_| json!(r.body.replace("\r\n ", "").lines().filter(|l| !["DTSTAMP", "LAST-MODIFIED", "CREATED"].iter().any(|n| l.starts_with(n))).collect::<Vec<_>>()));
        json!([r.method, r.path, body])
    }).collect();
    v.sort_by_key(|v| v.to_string());
    v
}
/// The same changes, made and left waiting in 0.1.6, sent once by it and once by this version. A later version has to ask for the same, or
/// this test says where it does not.
#[test]
fn what_waited_in_0_1_6_goes_up_as_0_1_6_would_have_sent_it() {
    let o = old_from("0.1.6-waits", "same");
    let k = o.find("G Open").event.calendar_id;
    // The private time of a series that is not: not known yet, so nothing for others, and counted.
    let x = o.store().export_calendar(k, &calendar::Export::default()).unwrap();
    assert!(!x.ics.contains("Secret") && !x.ics.contains("Priv") && x.ics.contains("SUMMARY:G Open") && x.hidden >= 5, "{} {}", x.hidden, x.ics);
    let was = o.there();
    let mut heard = o.store().subscribe();
    let u = o.start();
    o.sync(&u);
    for (i, name) in ["google", "microsoft", "caldav"].iter().enumerate() {
        let mut then: Vec<Value> = o.had["sent"][*name].as_array().unwrap().clone();
        // 0.1.6 left one time too many here.
        for r in &mut then { if r[1] == "/me/events/cut" { r[2]["recurrence"]["range"]["endDate"] = "2027-03-02".into() } }
        let mut now = sent(&o.webs[i]);
        // And here it wrote the moved times of a private series without the word that they are private.
        let series = |r: &Value| r[1] == "/cal/me/work/series.ics";
        if *name == "caldav" { assert!(now.iter().filter(|r| series(r)).count() == 1 && now.iter().find(|r| series(r)).unwrap().to_string().matches("CLASS:PRIVATE").count() == 3); then.retain(|r| !series(r)); now.retain(|r| !series(r)) }
        let apart = |a: &[Value], b: &[Value]| a.iter().filter(|x| !b.contains(x)).map(|x| x.to_string()).collect::<Vec<_>>().join("\n");
        assert!(then == now, "{name}\nonly 0.1.6:\n{}\nonly now:\n{}", apart(&then, &now), apart(&now, &then));
    }
    assert_eq!(alerts(&mut heard), Vec::<String>::new());
    let apart: Vec<_> = o.there().into_iter().filter(|(k, v)| was.get(k).is_some_and(|w| w != v) && !k.contains("privlater") && !k.contains("series")).collect();
    assert!(apart.is_empty(), "{apart:#?}");
    // The look has brought what was not known, and it is stored.
    for p in ["G", "M", "D"] {
        assert!(o.find(&format!("{p} Secret time")).event.private && !o.find(&format!("{p} Open")).event.private, "{p}");
        assert_eq!(o.find(&format!("{p} Flight")).event.end_zone, "Asia/Tokyo");
        let x = o.store().export_calendar(o.find(&format!("{p} Open")).event.calendar_id, &calendar::Export::default()).unwrap();
        assert!(!x.ics.contains("Secret") && !x.ics.contains("Priv") && x.ics.contains("Open") && x.ics.contains("Meeting"), "{}", x.ics);
    }
}

/// The same rows as 0.1.6 has them, however they came here: what this version reads anew is not the user's wish.
fn as_016(u: &Ugot, title: &str, raw: String) {
    let uid = raw.lines().find_map(|l| l.strip_prefix("UID:")).unwrap_or("x@y").trim().to_string();
    use ugot_core::calendar::sync::{Item, What};
    let o = u.find(title);
    let k = o.event.calendar_id;
    let (remote_id, etag) = u.store.known_events(k).unwrap().into_iter().next().unwrap();
    let sync = u.store.calendar_sync(k).unwrap();
    let entry = Entry::new(EventDraft { private: false, color: None, end_zone: String::new(), ..o.event.clone() });
    u.store.came_down(k, &[Item { remote_id: remote_id.clone(), etag: String::new(), raw: None, what: What::Gone }], None, &sync).unwrap();
    u.store.came_down(k, &[Item { remote_id, etag, raw: Some(raw), what: What::Event { found: Found { uid, entry, times: vec![] }, whole: true } }], None, &sync).unwrap();
    assert!(!u.find(title).event.private);
}
fn g_private(u: &Ugot, g: &Mutex<Goo>) { let raw = g.lock().unwrap().events.values().find(|e| !e["id"].as_str().unwrap().contains('_')).unwrap().to_string(); let t = u.week()[0].0.clone(); as_016(u, &t, raw); }
fn rename(u: &Ugot, from: &str, to: &str) { let o = u.find(from); u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { title: to.into(), ..o.event.clone() }).unwrap(); }
#[test]
fn google_leaves_private_what_was_never_read() {
    let (w, g) = google_server(goo());
    let mut v = gev("Clinic", mon() + 9 * H); v["visibility"] = "private".into(); v["colorId"] = "11".into(); g.lock().unwrap().put("priv", v);
    let (u, a) = with_google(&w); let s = sign_in(&u, a).unwrap();
    let raw = g.lock().unwrap().titled("Clinic").to_string(); as_016(&u, "Clinic", raw);
    for _ in 0..3 { u.refresh(&s) }
    w.forget();
    rename(&u, "Clinic", "Clinic 2");
    u.refresh(&s);
    let v = g.lock().unwrap().titled("Clinic 2");
    assert_eq!((v["visibility"].as_str(), v["colorId"].as_str()), (Some("private"), Some("11")), "a private event was opened to others");
}
#[test]
fn caldav_leaves_private_what_was_never_read() {
    let (w, d) = dav_server(Dav::default());
    d.lock().unwrap().put("a.ics", &event("a@x", "Clinic", mon() + 9 * H, "CLASS:PRIVATE\r\nCOLOR:red\r\n"));
    let u = plain(); let s = connect(&u, &w);
    let raw = d.lock().unwrap().text("Clinic"); as_016(&u, "Clinic", raw);
    for _ in 0..3 { u.refresh(&s) }
    rename(&u, "Clinic", "Clinic 2");
    u.refresh(&s);
    let t = d.lock().unwrap().text("Clinic 2");
    assert!(t.contains("CLASS:PRIVATE") && t.contains("COLOR"), "a private event was opened to others:\n{t}");
}
#[test]
fn microsoft_leaves_private_what_was_never_read() {
    let (_w, g, u, a) = with_ms(Ms::default());
    let mut e = mev("Clinic", mon() + 9 * H); e["sensitivity"] = "private".into(); g.lock().unwrap().put("priv", e);
    let s = sign_in(&u, a).unwrap();
    let raw = g.lock().unwrap().titled("Clinic").to_string(); as_016(&u, "Clinic", raw);
    // Changed in 0.1.6 while offline, or here before the first look: it goes up before anything comes down.
    rename(&u, "Clinic", "Clinic 2");
    u.refresh(&s);
    let v = g.lock().unwrap().titled("Clinic 2");
    assert_eq!(v["sensitivity"], "private", "a private event was opened to others");
}
#[test]
fn caldav_an_alert_opens_nothing() {
    let (w, d) = dav_server(Dav::default());
    d.lock().unwrap().put("a.ics", &event("a@x", "Clinic", mon() + 9 * H, "CLASS:CONFIDENTIAL\r\n"));
    let u = plain(); let s = connect(&u, &w);
    rename(&u, "Clinic", "Clinic 2"); u.refresh(&s);
    let raw = d.lock().unwrap().text("Clinic"); as_016(&u, "Clinic 2", raw);
    let o = u.find("Clinic 2");
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { alerts: vec![5], ..o.event.clone() }).unwrap();
    u.refresh(&s);
    let t = d.lock().unwrap().text("Clinic");
    assert!(t.contains("CLASS:CONFIDENTIAL"), "{t}");
}
#[test]
fn google_leaves_a_private_time_of_an_open_series() {
    let (w, g) = google_server(goo());
    let mut v = gev("Class", mon() + 9 * H); v["recurrence"] = json!(["RRULE:FREQ=DAILY;COUNT=3"]); g.lock().unwrap().put("class", v.clone());
    let t = mon() + D + 9 * H;
    v.as_object_mut().unwrap().remove("recurrence");
    merge(&mut v, &json!({ "summary": "Clinic", "visibility": "private", "recurringEventId": "class", "originalStartTime": { "dateTime": iso(t) }, "start": { "dateTime": iso(t) }, "end": { "dateTime": iso(t + H) } }));
    let name = format!("class_{}", iso(t).replace(['-', ':'], ""));
    g.lock().unwrap().put(&name, v);
    let (u, a) = with_google(&w); let s = sign_in(&u, a).unwrap();
    let o = u.find("Clinic");
    assert!(o.event.private);
    // As 0.1.6 has that time.
    use ugot_core::calendar::sync::{Item, What};
    let k = o.event.calendar_id; let sync = u.store.calendar_sync(k).unwrap();
    let mut entry = Entry::new(EventDraft { private: false, ..o.event.clone() }); entry.draft.repeats.clear();
    let etag = g.lock().unwrap().events[&name]["etag"].as_str().unwrap().to_string();
    u.store.came_down(k, &[Item { remote_id: name.clone(), etag, raw: None, what: What::Time { of: "class".into(), original_start: t, entry } }], None, &sync).unwrap();
    let o = u.find("Clinic");
    assert!(!o.event.private);
    u.store.change_event(o.event_id, o.original_start, Scope::This, &EventDraft { place: "Room 2".into(), ..o.event.clone() }).unwrap();
    u.refresh(&s);
    let v = g.lock().unwrap().events[&name].clone();
    assert_eq!((v["location"].as_str(), v["visibility"].as_str()), (Some("Room 2"), Some("private")));
}
#[test]
fn google_an_alert_opens_no_invitation() {
    let (w, g) = google_server(goo());
    let mut v = gev("Clinic", mon() + 9 * H); v["visibility"] = "private".into();
    v["organizer"] = json!({ "email": "ann@test.dev" });
    v["attendees"] = json!([{ "email": "ann@test.dev", "organizer": true, "responseStatus": "accepted" }, { "email": "me@test.dev", "self": true, "responseStatus": "needsAction" }]);
    g.lock().unwrap().put("inv", v);
    let (u, a) = with_google(&w); let s = sign_in(&u, a).unwrap();
    let o = u.find("Clinic");
    use ugot_core::calendar::sync::{Item, What};
    let k = o.event.calendar_id; let sync = u.store.calendar_sync(k).unwrap();
    let raw = g.lock().unwrap().titled("Clinic"); let etag = raw["etag"].as_str().unwrap().to_string();
    let entry = Entry { me: Some("me@test.dev".into()), ..Entry::new(EventDraft { private: false, ..o.event.clone() }) };
    u.store.came_down(k, &[Item { remote_id: "inv".into(), etag: String::new(), raw: None, what: What::Gone }], None, &sync).unwrap();
    u.store.came_down(k, &[Item { remote_id: "inv".into(), etag, raw: Some(raw.to_string()), what: What::Event { found: Found { uid: "inv@google.com".into(), entry, times: vec![] }, whole: false } }], None, &sync).unwrap();
    let o = u.find("Clinic");
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { alerts: vec![30], ..o.event.clone() }).unwrap();
    u.refresh(&s);
    let v = g.lock().unwrap().titled("Clinic");
    assert_eq!((v["visibility"].as_str(), g.lock().unwrap().mailed.len()), (Some("private"), 0));
}
#[test]
fn a_private_event_moves_as_one() {
    let (w, g) = google_server(goo());
    let mut v = gev("Clinic", mon() + 9 * H); v["visibility"] = "private".into(); g.lock().unwrap().put("priv", v);
    let (u, a) = with_google(&w); sign_in(&u, a).unwrap();
    g_private(&u, &g);
    let o = u.find("Clinic");
    let own = u.store.calendars().unwrap()[0].id;
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { calendar_id: own, ..o.event.clone() }).unwrap();
    let x = u.store.export_calendar(own, &Export::default()).unwrap();
    assert!(!x.ics.contains("Clinic"), "a private event is in the copy for somebody else");
}
#[test]
fn microsoft_leaves_a_private_time_of_an_open_series() {
    let t = mon() + 9 * H;
    let (_w, g, u, a) = with_ms(Ms::default());
    let mut v = mev("Class", t); v["recurrence"] = json!({ "pattern": { "type": "daily", "interval": 1 }, "range": { "type": "numbered", "numberOfOccurrences": 3, "startDate": &iso(t)[..10] } });
    let mut x = mev("Clinic", t + D); let day = iso(t + D)[..10].to_string();
    merge(&mut x, &json!({ "id": format!("class~{day}"), "type": "exception", "occurrenceId": format!("OID.class.{day}"), "originalStart": iso(t + D), "sensitivity": "private" }));
    v["exceptionOccurrences"] = json!([x]); g.lock().unwrap().put("class", v);
    let s = sign_in(&u, a).unwrap();
    // As 0.1.6 has it.
    use ugot_core::calendar::sync::{Item, What};
    let o = u.find("Clinic"); let k = o.event.calendar_id;
    assert!(o.event.private);
    let raw = g.lock().unwrap().events["class"].clone();
    let one = |d: &EventDraft| { let mut e = Entry::new(EventDraft { private: false, ..d.clone() }); e.draft.repeats.clear(); e };
    let found = Found { uid: "ical-class".into(), entry: Entry::new(u.find("Class").event), times: vec![calendar::Moved { original_start: t + D, entry: one(&o.event) }] };
    let sync = u.store.calendar_sync(k).unwrap();
    u.store.came_down(k, &[Item { remote_id: "class".into(), etag: String::new(), raw: None, what: What::Gone }], None, &sync).unwrap();
    u.store.came_down(k, &[Item { remote_id: "class".into(), etag: raw["changeKey"].as_str().unwrap().into(), raw: Some(raw.to_string()), what: What::Event { found, whole: true } }], None, &sync).unwrap();
    let o = u.find("Clinic");
    assert!(!o.event.private);
    u.store.change_event(o.event_id, o.original_start, Scope::This, &EventDraft { place: "Room 2".into(), ..o.event.clone() }).unwrap();
    u.refresh(&s);
    let v = g.lock().unwrap().titled("Clinic");
    assert_eq!((v["location"]["displayName"].as_str(), v["sensitivity"].as_str()), (Some("Room 2"), Some("private")));
}
/// A single time of a series is as the others in what Ugot does not know, and moving the series loses nothing of a private one.
#[test]
fn a_single_time_keeps_what_the_series_says() {
    let (w, d) = dav_server(Dav::default());
    d.lock().unwrap().put("a.ics", &event("a@x", "Class", mon() + 9 * H, "RRULE:FREQ=DAILY;COUNT=3\r\nCLASS:CONFIDENTIAL\r\nCOLOR:papayawhip\r\n"));
    let u = plain(); let s = connect(&u, &w);
    let o = u.store.occurrences(mon(), mon() + 7 * D).unwrap()[1].clone();
    u.store.change_event(o.event_id, o.original_start, Scope::This, &EventDraft { title: "Late".into(), start: o.event.start + H, end: o.event.end + H, ..o.event.clone() }).unwrap();
    u.refresh(&s);
    let t = d.lock().unwrap().text("Late");
    let one = &t[t.rfind("BEGIN:VEVENT").unwrap()..];
    for l in ["SUMMARY:Late", "CLASS:CONFIDENTIAL", "COLOR:papayawhip", "X-OTHER-APP:keep me", &format!("RECURRENCE-ID:{}Z", stamp(mon() + D + 9 * H)), &format!("DTSTART:{}Z", stamp(mon() + D + 10 * H))] { assert_eq!(one.matches(l).count(), 1, "{l}: {t}") }
    assert!(!one.contains("RRULE") && one.matches("DTSTART").count() == 1 && one.matches("DTEND").count() == 1, "{t}");
}
#[test]
fn a_private_time_stays_private_when_its_series_moves() {
    let (w, g) = google_server(goo());
    let mut v = gev("Class", mon() + 9 * H); v["recurrence"] = json!(["RRULE:FREQ=DAILY;COUNT=3"]); g.lock().unwrap().put("class", v);
    let (u, a) = with_google(&w); let s = sign_in(&u, a).unwrap();
    let o = u.store.occurrences(mon(), mon() + 7 * D).unwrap()[1].clone();
    u.store.change_event(o.event_id, o.original_start, Scope::This, &EventDraft { title: "Clinic".into(), private: true, ..o.event.clone() }).unwrap();
    u.refresh(&s);
    let o = u.find("Class");
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { start: o.event.start + H, end: o.event.end + H, ..o.event.clone() }).unwrap();
    u.refresh(&s);
    let g = g.lock().unwrap();
    let all: Vec<_> = g.events.values().filter(|e| e["summary"] == "Clinic").collect();
    assert!(!all.is_empty() && all.iter().all(|e| e["visibility"] == "private"), "{all:?}");
}

#[test]
fn a_public_calendar_is_never_shown_as_none_and_can_be_taken_back() {
    let start = |c: Club| club_server(Club { kind: "oc-resource-sharing, oc-calendar-publishing", rights: "write-acl", ..c });
    let unpublished = |c: &Mutex<Club>| c.lock().unwrap().posts.iter().filter(|p| p.contains("unpublish-calendar")).count();
    // Behind a proxy it names itself with http.
    let (_w, c, u, _s, k) = start(Club { names: Some("http://cloud.example.org"), token: Some(7), ..Club::default() });
    let l = here(block_on(u.engine.sharing(k)).unwrap()).link.unwrap();
    assert!(l.sure && l.role == Some(Right::See) && l.address.is_empty() && l.why.contains("https://"), "{l:?}");
    let l = block_on(u.engine.set_calendar_link(k, None)).unwrap().link.unwrap();
    assert!(l.sure && l.role.is_none() && l.why.is_empty() && c.lock().unwrap().token.is_none());
    // Also when Ugot believes that there is none.
    let n = unpublished(&c);
    block_on(u.engine.set_calendar_link(k, None)).unwrap();
    assert_eq!(unpublished(&c), n + 1);
    // Without an address of its own host.
    let (_w, _c, u, _s, k) = start(Club { names: Some(""), token: Some(7), ..Club::default() });
    let l = here(block_on(u.engine.sharing(k)).unwrap()).link.unwrap();
    assert!(l.role.is_some() && l.address.starts_with("http://127.0.0.1:") && l.address.ends_with("/public-calendars/t7/?export"), "{l:?}");
    // It says yes, and the calendar is still there for everybody.
    let (_w, c, u, _s, k) = start(Club { token: Some(7), stays: true, ..Club::default() });
    assert!(block_on(u.engine.set_calendar_link(k, None)).unwrap_err().to_string().contains("nothing has changed") && unpublished(&c) == 1);
    // It does not say whether there is one.
    let (_w, c, u, _s, k) = start(Club { token: Some(7), withholds: Some("publish-url"), ..Club::default() });
    let l = here(block_on(u.engine.sharing(k)).unwrap()).link.unwrap();
    assert!(!l.sure && !l.why.is_empty());
    assert!(block_on(u.engine.set_calendar_link(k, None)).unwrap_err().to_string().contains("does not say") && unpublished(&c) == 1 && c.lock().unwrap().token.is_none());
    // Nor who has access.
    let (_w, _c, u, _s, k) = start(Club { withholds: Some("invite"), ..Club::default() });
    assert!(block_on(u.engine.sharing(k)).unwrap_err().to_string().contains("who has access"));
    // One that Ugot cannot make, and that is there.
    let (_w, c, u, _s, k) = club_server(Club { kind: "calendarserver-sharing", rights: "all", token: Some(7), ..Club::default() });
    let l = here(block_on(u.engine.sharing(k)).unwrap()).link.unwrap();
    assert!(l.role.is_some() && l.roles.is_empty());
    let _ = block_on(u.engine.set_calendar_link(k, None));
    assert!(c.lock().unwrap().token.is_none());
}

/// Both halves are at the service what they are here, by any clock, and none of the times is there twice or missing.
#[test]
fn this_and_all_after_it_ends_on_the_same_day_everywhere() {
    let all = |u: &Ugot, k: i64| { let mut v: Vec<_> = u.store.occurrences(mon() - D, mon() + 60 * D).unwrap().into_iter().filter(|o| o.event.calendar_id == k).map(|o| (o.event.start, o.event.end, o.event.title)).collect(); v.sort(); v };
    let cases = [("Europe/Madrid", false, 9), ("Asia/Tokyo", false, 0), ("America/Los_Angeles", false, 4), ("Pacific/Auckland", false, 12), ("UTC", false, 0), ("", true, 0)];
    for change in [false, true] { for rule in ["FREQ=DAILY;COUNT=6", "FREQ=DAILY", "FREQ=WEEKLY", "FREQ=DAILY;INTERVAL=2;COUNT=9"] { for (zone, whole, hour) in cases {
        let t = mon() + hour * H;
        let e = |k: i64| EventDraft { repeats: rule.into(), zone: zone.into(), all_day: whole, end: t + if whole { D } else { H }, ..draft(k, "Class", t) };
        let split = |u: &Ugot, k: i64| {
            let id = u.store.add_event(&e(k)).unwrap();
            for s in u.store.calendar_sources().unwrap() { u.refresh(&s) }
            let o = u.store.occurrences(t - D, t + 60 * D).unwrap().into_iter().filter(|o| o.event_id == id).nth(2).unwrap();
            if change { let by = if whole { D } else { 2 * H }; u.store.change_event(id, o.original_start, Scope::Following, &EventDraft { title: "Later".into(), start: o.event.start + by, end: o.event.end + by, ..o.event.clone() }).unwrap(); } else { u.store.remove_event(id, o.original_start, Scope::Following).unwrap(); }
            for s in u.store.calendar_sources().unwrap() { u.refresh(&s) }
        };
        let what = format!("{zone} {rule} {hour} change: {change}");
        { let (w, _g, u, a) = with_ms(Ms::default()); sign_in(&u, a).unwrap(); let k = u.calendar("Calendar MS"); split(&u, k);
          let (v, b) = on_ms(&w); sign_in(&v, b).unwrap(); assert_eq!(all(&u, k), all(&v, v.calendar("Calendar MS")), "Microsoft {what}");
          assert_eq!(all(&u, k).iter().filter(|e| e.2 == "Class").count(), 2, "{what}"); }
        { let (w, _g) = google_server(goo()); let (u, a) = with_google(&w); sign_in(&u, a).unwrap(); let k = u.calendar("Me"); split(&u, k);
          let (v, b) = with_google(&w); sign_in(&v, b).unwrap(); assert_eq!(all(&u, k), all(&v, v.calendar("Me")), "Google {what}"); }
        { let (w, _d) = dav_server(Dav::default()); let u = plain(); connect(&u, &w); let k = u.calendar("Work & more"); split(&u, k);
          let v = plain(); connect_again(&v, &w); assert_eq!(all(&u, k), all(&v, v.calendar("Work & more")), "CalDAV {what}"); }
    } } }
}

/// The service took the change, its answer was lost on the way, and the user changed something else, or the same once more.
#[test]
fn a_second_change_after_a_lost_answer_is_kept() {
    let t = mon() + 9 * H;
    let nth = &|u: &Ugot, n: usize| u.store.occurrences(mon(), mon() + 7 * D).unwrap().into_iter().nth(n).unwrap();
    // Which of them: an event, the event with every series, one time of it, one that had been moved before, and rules that
    // a service writes in other words.
    std::thread::scope(|all| for kind in 0..7 { for service in ["google", "caldav", "microsoft"] { all.spawn(move || for second in ["other", "same", "back", "delete"] {
        let what = format!("{service} {kind} {second}");
        let lose = Arc::new(std::sync::atomic::AtomicBool::new(false));
        // Does it, and says nothing.
        let deaf = { let l = lose.clone(); move |q: &Req, r: Res| if ["PATCH", "PUT"].contains(&&*q.method) && l.swap(false, SeqCst) { res(502, "") } else { r } };
        let (g, m, d) = (Arc::new(Mutex::new(goo())), Arc::new(Mutex::new(Ms { scope: format!("openid email profile {CALS}"), user: "me@test.dev".into(), ..Ms::default() })), Arc::new(Mutex::new(Dav::default())));
        let w = { let (g, m, d) = (g.clone(), m.clone(), d.clone()); Web::start(move |q| { let r = match service { "google" => google(&g, q), "microsoft" => graph(&m, q), _ => dav(&d, q) }; deaf(q, r) }) };
        let (u, s) = match service { "google" => { let (u, a) = with_google(&w); let s = sign_in(&u, a).unwrap(); (u, s) } "microsoft" => { let (u, a) = on_ms(&w); let s = sign_in(&u, a).unwrap(); (u, s) } _ => { let u = plain(); let s = connect(&u, &w); (u, s) } };
        let k = u.calendar(match service { "google" => "Me", "microsoft" => "Calendar MS", _ => "Work & more" });
        u.store.add_event(&EventDraft { repeats: match kind { 0 => String::new(), 4 => "FREQ=WEEKLY;COUNT=4".into(), 5 => "FREQ=MONTHLY".into(), 6 => format!("FREQ=DAILY;UNTIL={}Z", stamp(mon() + 3 * D - 1000)), _ => "FREQ=DAILY;COUNT=4".into() }, alerts: vec![15], ..draft(k, "Class", t) }).unwrap();
        for _ in 0..2 { u.refresh(&s) }
        let (n, scope) = if !(2..4).contains(&kind) { (0, Scope::All) } else { (1, Scope::This) };
        let change = |f: &dyn Fn(&mut EventDraft)| { let o = nth(&u, n); let mut d = o.event.clone(); f(&mut d); u.store.change_event(o.event_id, o.original_start, scope, &d).unwrap(); };
        if kind == 3 { change(&|d| { d.start += H; d.end += H }); for _ in 0..2 { u.refresh(&s) } }
        lose.store(true, SeqCst);
        change(&|d| d.place = "Room 1".into());
        until("the lost answer", || !lose.load(SeqCst));
        let mut heard = u.store.subscribe();
        match second { "other" => change(&|d| d.notes = "bring books".into()), "same" => change(&|d| d.place = "Room 2".into()), "back" => change(&|d| d.place.clear()), _ => { let o = nth(&u, n); u.store.remove_event(o.event_id, o.original_start, scope).unwrap(); } }
        let before: Vec<_> = u.store.occurrences(mon(), mon() + 7 * D).unwrap().into_iter().map(|o| (o.event.title, o.event.start, o.event.place, o.event.notes)).collect();
        for _ in 0..3 { let _ = block_on(u.engine.refresh_calendars(s.id)); }
        assert_eq!((alerts(&mut heard), u.store.source_uploads(s.id).unwrap()), (vec![], 0), "{what}");
        let now = |u: &Ugot| -> Vec<_> { u.store.occurrences(mon(), mon() + 7 * D).unwrap().into_iter().map(|o| (o.event.title, o.event.start, o.event.place, o.event.notes)).collect() };
        assert_eq!(now(&u), before, "{what}");
        // Another computer sees the same.
        let v = match service { "google" => { let (v, a) = with_google(&w); sign_in(&v, a).unwrap(); v } "microsoft" => { let (v, a) = on_ms(&w); sign_in(&v, a).unwrap(); v } _ => { let v = plain(); connect_again(&v, &w); v } };
        assert_eq!(now(&v), before, "{what}: there");
    }); } });
}
/// What somebody else wrote meanwhile is still theirs, also after a lost answer.
#[test]
fn a_change_of_somebody_else_after_a_lost_answer_counts() {
    let t = mon() + 9 * H;
    let (w, d) = dav_server(Dav::default());
    d.lock().unwrap().put("a.ics", &event("a@x", "Dentist", t, ""));
    let u = plain(); let s = connect(&u, &w);
    let change = |f: &dyn Fn(&mut EventDraft)| { let o = u.store.occurrences(mon(), mon() + 7 * D).unwrap().remove(0); let mut d = o.event.clone(); f(&mut d); u.store.change_event(o.event_id, o.original_start, Scope::All, &d).unwrap(); };
    d.lock().unwrap().drops = true;
    change(&|d| d.place = "Room 1".into());
    until("the lost answer", || !d.lock().unwrap().drops);
    d.lock().unwrap().put("a.ics", &event("a@x", "Doctor", t, "LOCATION:Room 1\r\n"));
    let mut heard = u.store.subscribe();
    change(&|d| d.notes = "mine".into());
    for _ in 0..3 { let _ = block_on(u.engine.refresh_calendars(s.id)); }
    assert!(alerts(&mut heard).iter().any(|a| a.contains("changed elsewhere")) && u.week() == at(&[("Doctor", 9 * H)]));
}

/// One time of a private series is deleted, taken back, and changed before Google hears of that.
#[test]
fn google_a_time_that_comes_back_says_all_that_is_other_than_the_series() {
    let (w, g) = google_server(goo());
    let mut v = gev("Class", mon() + 9 * H);
    merge(&mut v, &json!({ "recurrence": ["RRULE:FREQ=DAILY;COUNT=4"], "visibility": "private", "colorId": "11", "location": "Hall", "description": "all", "transparency": "transparent" }));
    g.lock().unwrap().put("class", v);
    for open in [true, false] {
        let (u, a) = with_google(&w); let s = sign_in(&u, a).unwrap();
        let nth = || u.store.occurrences(mon(), mon() + 7 * D).unwrap().into_iter().nth(if open { 0 } else { 1 }).unwrap();
        let o = nth();
        let undo = u.store.remove_event(o.event_id, o.original_start, Scope::This).unwrap();
        u.refresh(&s);
        u.store.undo_event(undo).unwrap();
        let o = nth();
        assert!(o.event.private && o.event.place == "Hall");
        let to = if open { EventDraft { private: false, color: None, free: false, place: String::new(), notes: String::new(), alerts: vec![], ..o.event.clone() } } else { EventDraft { title: "Class 2".into(), ..o.event.clone() } };
        u.store.change_event(o.event_id, o.original_start, Scope::This, &to).unwrap();
        for _ in 0..3 { u.refresh(&s) }
        let there = nth().event;
        assert_eq!((there.private, there.color, there.free, &there.place, &there.notes, &there.alerts, &there.title), (to.private, to.color, to.free, &to.place, &to.notes, &to.alerts, &to.title));
        let g = g.lock().unwrap();
        assert_eq!(g.events["class"]["visibility"], "private");
        assert!(g.events.iter().any(|e| e.0.contains('_') && e.1["visibility"] == if open { "default" } else { "private" }));
    }
}

/// No way into a call leaves with a copy, unless the user ticks that.
#[test]
fn a_copy_without_links_has_none() {
    let u = plain(); let k = u.store.calendars().unwrap()[0].id;
    u.store.keep_own_link("Room", "https://talk.studio.example/r/secret1").unwrap();
    let places = ["https://talk.studio.example/r/secret1", "HTTPS://zoom.us/j/1?pwd=secret2", "Studio, zoom.us/j/1?pwd=secret3", "https://bbb.school.example/b/secret4", "https://us02web.zoom.us/j/1?pwd=secret5"];
    for (i, p) in places.iter().enumerate() { u.store.add_event(&EventDraft { place: (*p).into(), notes: "https://zoom.us/j/1?pwd=secret6".into(), ..draft(k, &format!("P{i}"), mon() + i as i64 * H) }).unwrap(); }
    u.store.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=3".into(), ..draft(k, "Call https://us02web.zoom.us/j/1?pwd=secret7", mon() + 9 * H) }).unwrap();
    let o = u.store.occurrences(mon(), mon() + 7 * D).unwrap().into_iter().filter(|o| o.event.title.starts_with("Call")).nth(1).unwrap();
    u.store.change_event(o.event_id, o.original_start, Scope::This, &EventDraft { title: "Moved call zoom.us/j/1?pwd=secret8".into(), start: o.event.start + H, end: o.event.end + H, ..o.event.clone() }).unwrap();
    for range in [None, Some((mon(), mon() + 7 * D))] {
        let x = |o: Export| u.store.export_calendar(k, &Export { range, ..o }).unwrap().ics.replace("\r\n ", "");
        let bare = x(Export::default());
        assert!(!bare.contains("secret") && !bare.contains("http") && !bare.contains("CONFERENCE"), "{bare}");
        assert!(["LOCATION:Studio\r\n", "SUMMARY:Call\r\n", "SUMMARY:Moved call\r\n"].iter().all(|t| bare.contains(t)), "{bare}");
        let all = x(Export { notes: true, ..Export::default() });
        assert!((1..=8).all(|n| all.contains(&format!("secret{n}"))), "{all}");
    }
}

/// One time is made private and deleted before Google hears of either, and then taken back.
#[test]
fn google_a_time_made_private_and_deleted_comes_back_private() {
    let (w, g) = google_server(goo());
    let mut v = gev("Class", mon() + 9 * H); v["recurrence"] = json!(["RRULE:FREQ=DAILY;COUNT=4"]); g.lock().unwrap().put("class", v);
    let (u, a) = with_google(&w); let s = sign_in(&u, a).unwrap();
    let nth = || u.store.occurrences(mon(), mon() + 7 * D).unwrap().into_iter().nth(1).unwrap();
    let o = nth();
    u.store.change_event(o.event_id, o.original_start, Scope::This, &EventDraft { private: true, ..o.event.clone() }).unwrap();
    let undo = u.store.remove_event(o.event_id, o.original_start, Scope::This).unwrap();
    u.refresh(&s);
    u.store.undo_event(undo).unwrap();
    for _ in 0..3 { u.refresh(&s) }
    assert!(nth().event.private);
    assert!(g.lock().unwrap().events.iter().any(|e| e.0.contains('_') && e.1["visibility"] == "private" && e.1["status"] == "confirmed"));
}
/// One time is changed, deleted and taken back, and the service had heard of the change before or not. Every computer sees what the user wanted.
/// Microsoft brings no deleted time back, so there it stays gone everywhere, and the undo says so at once.
#[test]
fn a_time_that_is_deleted_and_taken_back_is_as_the_user_left_it() {
    let t = mon() + 9 * H;
    for service in ["google", "caldav", "microsoft"] { for heard in [false, true] { for what in ["private", "open", "color", "end zone", "alerts"] {
        let (g, m, d) = (Arc::new(Mutex::new(goo())), Arc::new(Mutex::new(Ms { scope: format!("openid email profile {CALS}"), user: "me@test.dev".into(), ..Ms::default() })), Arc::new(Mutex::new(Dav::default())));
        let w = { let (g, m, d) = (g.clone(), m.clone(), d.clone()); Web::start(move |q| match service { "google" => google(&g, q), "microsoft" => graph(&m, q), _ => dav(&d, q) }) };
        let new = || match service { "google" => { let (u, a) = with_google(&w); let s = sign_in(&u, a).unwrap(); (u, s) } "microsoft" => { let (u, a) = on_ms(&w); let s = sign_in(&u, a).unwrap(); (u, s) } _ => { let u = plain(); let s = connect_again(&u, &w); (u, s) } };
        let (u, s) = new();
        let k = u.calendar(match service { "google" => "Me", "microsoft" => "Calendar MS", _ => "Work & more" });
        u.store.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=4".into(), private: what == "open", ..draft(k, "Class", t) }).unwrap();
        for _ in 0..2 { u.refresh(&s) }
        let one = |u: &Ugot| u.store.occurrences(mon(), mon() + 7 * D).unwrap().into_iter().nth(1).unwrap();
        let o = one(&u); let mut to = o.event.clone();
        match what { "private" => to.private = true, "open" => to.private = false, "color" => to.color = Some(ugot_core::colors::GOOGLE[10].1), "end zone" => to.end_zone = "Asia/Tokyo".into(), _ => to.alerts = vec![45] }
        u.store.change_event(o.event_id, o.original_start, Scope::This, &to).unwrap();
        let to = one(&u).event;
        if heard { u.refresh(&s) }
        let undo = u.store.remove_event(o.event_id, o.original_start, Scope::This).unwrap();
        for _ in 0..2 { u.refresh(&s) }
        let mut heard_of = u.store.subscribe();
        let undone = u.store.undo_event(undo);
        for _ in 0..3 { u.refresh(&s) }
        let what = format!("{service} {what}, had gone up {heard}");
        let see = |e: &EventDraft| (e.private, e.color, e.end_zone.clone(), e.alerts.clone());
        let all = |u: &Ugot| u.store.occurrences(mon(), mon() + 7 * D).unwrap().into_iter().map(|o| (o.event.start, see(&o.event))).collect::<Vec<_>>();
        let (here, there) = (all(&u), all(&new().0));
        assert_eq!(here, there, "{what}");
        if service == "microsoft" { assert_eq!((here.len(), alerts(&mut heard_of).len(), undone.unwrap_err().to_string().contains("cannot bring back")), (3, 0, true), "{what}") } else { assert_eq!((here.len(), &here[1].1), (4, &see(&to)), "{what}") }
    } } }
}
/// A time deleted on another computer stays deleted at Microsoft when an older change is undone, and only a deletion of the user's own is refused.
#[test]
fn microsoft_undo_leaves_other_deletions_alone() {
    let m = Arc::new(Mutex::new(Ms { scope: format!("openid email profile {CALS}"), user: "me@test.dev".into(), ..Ms::default() }));
    let w = { let m = m.clone(); Web::start(move |q| graph(&m, q)) };
    let new = || { let (u, a) = on_ms(&w); let s = sign_in(&u, a).unwrap(); (u, s) };
    let (u, s) = new(); let k = u.calendar("Calendar MS");
    u.store.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=4".into(), ..draft(k, "Class", mon() + 9 * H) }).unwrap();
    u.refresh(&s);
    let o = u.find("Class");
    let undo = u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { place: "Hall".into(), ..o.event.clone() }).unwrap();
    u.refresh(&s);
    let (v, t) = new();
    let x = v.store.occurrences(mon(), mon() + 7 * D).unwrap().remove(1);
    v.store.remove_event(x.event_id, x.original_start, Scope::This).unwrap();
    v.refresh(&t);
    for _ in 0..2 { u.refresh(&s) }
    let mut said = u.store.subscribe();
    u.store.undo_event(undo).unwrap();
    for _ in 0..2 { u.refresh(&s) }
    let all = |u: &Ugot| u.store.occurrences(mon(), mon() + 7 * D).unwrap().into_iter().map(|o| (o.event.start, o.event.place)).collect::<Vec<_>>();
    let here = all(&u);
    assert_eq!(here, all(&new().0));
    assert!(here.len() == 3 && here.iter().all(|x| x.1.is_empty()) && alerts(&mut said).is_empty(), "{here:?}");
    // Before the deletion has gone up it can be taken back.
    let o = u.store.occurrences(mon(), mon() + 7 * D).unwrap().remove(1);
    let undo = u.store.remove_event(o.event_id, o.original_start, Scope::This).unwrap();
    u.store.undo_event(undo).unwrap();
    assert_eq!(all(&u), here);
}
/// Microsoft mails for each special time of a series again, so the question says so before.
#[test]
fn microsoft_says_that_there_may_be_more_than_one_mail() {
    use ugot_core::calendar::changes::{question, Change, Told};
    for service in ["google", "microsoft"] { for special in [false, true] {
        let (g, m) = (Arc::new(Mutex::new(goo())), Arc::new(Mutex::new(Ms { scope: format!("openid email profile {CALS}"), user: "me@test.dev".into(), ..Ms::default() })));
        let w = Web::start(move |q| if service == "google" { google(&g, q) } else { graph(&m, q) });
        let (u, a) = if service == "google" { with_google(&w) } else { on_ms(&w) }; let s = sign_in(&u, a).unwrap();
        let k = u.calendar(if service == "google" { "Me" } else { "Calendar MS" });
        let guest = Guest { email: "ana@test.dev".into(), name: "Ana".into(), answer: Answer::Waiting, organizer: false };
        u.store.add_event_and_tell(&EventDraft { repeats: "FREQ=DAILY;COUNT=5".into(), guests: vec![guest], ..draft(k, "Class", mon() + 9 * H) }).unwrap();
        u.refresh(&s);
        let nth = |n: usize| u.store.occurrences(mon(), mon() + 9 * D).unwrap().remove(n);
        if special { let o = nth(1); u.store.remove_event_and_tell(o.event_id, o.original_start, Scope::This).unwrap(); u.refresh(&s) }
        let o = Box::new(nth(2));
        let to = EventDraft { start: o.event.start + H, end: o.event.end + H, ..o.event.clone() };
        for (c, more) in [(Change::Set(o.clone(), Scope::All, to.clone()), true), (Change::Set(o.clone(), Scope::Following, to.clone()), true), (Change::Set(o.clone(), Scope::This, to), false), (Change::Remove(o.clone(), Scope::Following), true), (Change::Remove(o, Scope::All), false)] {
            let q = question(&u.store, &c).unwrap().1.unwrap();
            assert_eq!(q.text.contains("more than one mail"), more && special && service == "microsoft", "{service} {special}: {}", q.text);
            // Where the service mails by itself there is no answer that promises silence.
            assert!(service == "google" || q.ways.iter().all(|w| w.1 == Told::Service), "{}", q.text);
        }
    } }
}
/// While a change waits, somebody else adds what Ugot does not show. To the user nothing is different, and nobody loses anything.
#[test]
fn caldav_what_ugot_does_not_show_is_not_lost() {
    let (w, d) = dav_server(Dav::default());
    d.lock().unwrap().put("a.ics", &event("a@x", "Class", mon() + 9 * H, "RRULE:FREQ=DAILY;COUNT=4\r\n"));
    let u = plain(); let s = connect(&u, &w);
    let o = u.find("Class");
    let more = "CATEGORIES:School\r\nCOMMENT:third floor\r\nPRIORITY:1\r\nATTACH:https://files.example/plan\r\n";
    d.lock().unwrap().put("a.ics", &event("a@x", "Class", mon() + 9 * H, &format!("RRULE:FREQ=DAILY;COUNT=4\r\n{more}")));
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { place: "Hall".into(), ..o.event.clone() }).unwrap();
    for _ in 0..2 { u.refresh(&s) }
    let file = d.lock().unwrap().text("a@x");
    for l in more.lines().chain(["LOCATION:Hall", "X-OTHER-APP:keep me"]) { assert!(file.contains(l), "{l}: {file}") }
}
/// A server that throws away what it does not know. Ugot shows what is there, not what it asked for, and says that it can be read.
#[test]
fn what_a_service_did_not_keep_is_not_shown() {
    let d = Arc::new(Mutex::new(Dav { silent: true, ..Dav::default() }));
    let w = { let d = d.clone(); Web::start(move |q| dav(&d, &Req { method: q.method.clone(), path: q.path.clone(), heads: q.heads.clone(), body: q.body.replace("CLASS:PRIVATE\r\n", "") })) };
    let u = plain(); let s = connect(&u, &w); let k = u.calendar("Work & more");
    let mut heard = u.store.subscribe();
    u.store.add_event(&EventDraft { private: true, place: "Hall".into(), ..draft(k, "Doctor", mon() + 9 * H) }).unwrap();
    for _ in 0..2 { u.refresh(&s) }
    let e = u.find("Doctor").event;
    assert_eq!((e.private, &*e.place), (false, "Hall"));
    let said = alerts(&mut heard);
    assert!(said.len() == 1 && said[0].contains("is not private"), "{said:?}");
}
/// Rules that leave the day to the start, as Ugot and Apple write them. The series moves by an hour, by a day, or becomes whole days, and one
/// of its times had been deleted and another moved. Every computer sees the same.
#[test]
fn a_series_moves_with_all_that_is_special_in_it() {
    std::thread::scope(|all| for (service, keeps, meet) in [("google", false, false), ("caldav", false, false), ("microsoft", false, false), ("microsoft", true, false), ("microsoft", false, true), ("microsoft", true, true)] { all.spawn(move || for rule in ["FREQ=DAILY;COUNT=5", "FREQ=WEEKLY;COUNT=5", "FREQ=MONTHLY;COUNT=5", "FREQ=YEARLY;COUNT=5"] { for how in ["hour", "day", "following"] {
        let what = format!("{service} {rule} {how}, forgets {}, guests {meet}", !keeps);
        let (g, m, d) = (Arc::new(Mutex::new(goo())), Arc::new(Mutex::new(Ms { keeps, scope: format!("openid email profile {CALS}"), user: "me@test.dev".into(), ..Ms::default() })), Arc::new(Mutex::new(Dav::default())));
        let w = { let (g, m, d) = (g.clone(), m.clone(), d.clone()); Web::start(move |q| match service { "google" => google(&g, q), "microsoft" => graph(&m, q), _ => dav(&d, q) }) };
        let new = || match service { "google" => { g.lock().unwrap().tokens = 0; let (u, a) = with_google(&w); let s = sign_in(&u, a).unwrap(); (u, s) } "microsoft" => { let (u, a) = on_ms(&w); let s = sign_in(&u, a).unwrap(); (u, s) } _ => { let u = plain(); let s = connect_again(&u, &w); (u, s) } };
        let (u, s) = new();
        let k = u.calendar(match service { "google" => "Me", "microsoft" => "Calendar MS", _ => "Work & more" });
        let first = EventDraft { repeats: rule.into(), guests: if meet { vec![Guest { email: "me@test.dev".into(), name: String::new(), answer: Answer::Yes, organizer: true }, Guest { email: "ann@test.dev".into(), name: "Ann".into(), answer: Answer::Waiting, organizer: false }] } else { vec![] }, ..draft(k, "Class", mon() + 9 * H) };
        if meet { u.store.add_event_and_tell(&first) } else { u.store.add_event(&first) }.unwrap();
        u.refresh(&s);
        let times = |u: &Ugot| -> Vec<Occurrence> { u.store.occurrences(mon(), mon() + 2200 * D).unwrap().into_iter().filter(|o| o.event.title == "Class").collect() };
        let seen = |u: &Ugot| -> Vec<(i64, i64, String)> { times(u).into_iter().map(|o| (o.event.start - mon(), o.event.end - o.event.start, o.event.place)).collect() };
        let set = |n: usize, scope: Scope, f: &dyn Fn(&mut EventDraft)| { let o = times(&u).remove(n); let mut d = o.event.clone(); f(&mut d); if meet { u.store.change_event_and_tell(o.event_id, o.original_start, scope, &d) } else { u.store.change_event(o.event_id, o.original_start, scope, &d) }.unwrap(); u.refresh(&s); };
        set(2, Scope::This, &|d| { d.start += 2 * H; d.end += 2 * H; d.place = "Hall".into() });
        let o = times(&u).remove(1); if meet { u.store.remove_event_and_tell(o.event_id, o.original_start, Scope::This) } else { u.store.remove_event(o.event_id, o.original_start, Scope::This) }.unwrap(); u.refresh(&s);
        m.lock().unwrap().mails.clear();
        let mut heard = u.store.subscribe();
        match how { "hour" => set(0, Scope::All, &|d| { d.start += H; d.end += H }), "day" => set(0, Scope::All, &|d| { d.start += D; d.end += D }), _ => set(3, Scope::Following, &|d| d.place = "Room 9".into()) }
        for _ in 0..2 { u.refresh(&s) }
        assert_eq!((alerts(&mut heard), u.store.source_uploads(s.id).unwrap()), (vec![], 0), "{what}");
        let mails = m.lock().unwrap().mails.clone();
        // Microsoft mails with every request: one for the series, one for each time that it forgot, one for a new second half. Never twice.
        assert!(mails.len() <= if !meet { 0 } else if keeps && how == "hour" { 1 } else if how == "following" { 4 } else { 3 }, "{what}: {mails:?}");
        let here = seen(&u);
        // If the old ones stayed on their days they would hit other times now, and Microsoft takes no deletion back. Then that is shown.
        if keeps && how == "day" { assert_eq!(here, seen(&new().0), "{what}"); continue }
        assert_eq!(here.len(), 4, "{what}: {here:?}");
        assert!(here[1].2 == "Hall", "{what}: {here:?}");
        // What Google does with a changed time when its series moves is written nowhere, so this made-up one cannot say it either.
        if service == "google" && how != "following" { continue }
        let (v, _) = new();
        assert_eq!(here, seen(&v), "{what}");
    } }); });
}
/// Every field of a series is changed on its own, and every field of a time that has its own stays as it was, whatever the service forgets.
#[test]
fn a_time_of_its_own_keeps_every_field_when_its_series_changes() { every_field(false) }
/// The answer to the change got lost, so the next try finds a series without that time.
#[test]
fn a_time_of_its_own_keeps_every_field_after_a_lost_answer() { every_field(true) }
/// The answer to a change of the series got lost, and somebody else changes something too: that is told, and stays.
#[test]
fn microsoft_a_foreign_change_after_a_lost_answer_is_told() {
    for how in ["end zone", "hour"] { for keeps in [false, true] { for theirs in ["", "series", "hours", "time", "other time", "deleted", "both"] {
        let what = format!("{how} of the series, keeps {keeps}, somebody else: {theirs}");
        let m = Arc::new(Mutex::new(Ms { keeps, scope: format!("openid email profile {CALS}"), user: "me@test.dev".into(), ..Ms::default() }));
        let (lose, down) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let w = { let (m, l, x) = (m.clone(), lose.clone(), down.clone()); Web::start(move |q| {
            if x.load(SeqCst) { return res(503, "") }
            let r = graph(&m, q);
            if q.method == "PATCH" && l.swap(false, SeqCst) { x.store(true, SeqCst); res(502, "") } else { r }
        }) };
        let new = || { let (u, a) = on_ms(&w); let s = sign_in(&u, a).unwrap(); (u, s) };
        let (u, s) = new(); let k = u.calendar("Calendar MS");
        let guests = vec![Guest { email: "me@test.dev".into(), name: String::new(), answer: Answer::Yes, organizer: true }, Guest { email: "ann@test.dev".into(), name: "Ann".into(), answer: Answer::Waiting, organizer: false }];
        u.store.add_event_and_tell(&EventDraft { repeats: "FREQ=DAILY;COUNT=6".into(), guests, ..draft(k, "Class", mon() + 9 * H) }).unwrap(); u.refresh(&s);
        let at = |u: &Ugot, day: i64| u.store.occurrences(mon() + day * D, mon() + (day + 1) * D).unwrap().into_iter().next();
        let set = |u: &Ugot, day: i64, scope: Scope, f: &dyn Fn(&mut EventDraft)| { let o = at(u, day).unwrap(); let mut d = o.event.clone(); f(&mut d); u.store.change_event_and_tell(o.event_id, o.original_start, scope, &d).unwrap(); };
        set(&u, 2, Scope::This, &|d| d.private = true); u.refresh(&s);
        let o = at(&u, 3).unwrap(); u.store.remove_event_and_tell(o.event_id, o.original_start, Scope::This).unwrap(); u.refresh(&s);
        m.lock().unwrap().mails.clear();
        let mut heard = u.store.subscribe();
        lose.store(true, SeqCst);
        set(&u, 0, Scope::All, &|d| match how { "hour" => { d.start += H; d.end += H } _ => d.end_zone = "Asia/Tokyo".into() });
        until("the lost answer", || down.load(SeqCst));
        let _ = block_on(u.engine.refresh_calendars(s.id));
        // Somebody else, before Ugot gets through again.
        let id = m.lock().unwrap().events.keys().next().unwrap().clone();
        let day = |n: i64| format!("/me/events/{id}~{}", &iso(mon() + n * D)[..10]);
        let act = |method: &str, path: String, body: Value| { let r = graph(&m, &Req { method: method.into(), path, heads: vec![("authorization".into(), "Bearer access".into()), ("prefer".into(), "ImmutableId".into())], body: body.to_string() }); assert!(r.status < 300, "{what}") };
        let whole = format!("/me/events/{id}");
        if ["series", "both"].contains(&theirs) { act("PATCH", whole.clone(), json!({ "location": { "displayName": "Their hall" } })) }
        if theirs == "hours" { act("PATCH", whole, json!({ "start": { "dateTime": &iso(mon() + 15 * H)[..19], "timeZone": "UTC" }, "end": { "dateTime": &iso(mon() + 16 * H)[..19], "timeZone": "UTC" } })) }
        if ["time", "both"].contains(&theirs) { act("PATCH", day(2), json!({ "subject": "Theirs" })) }
        if theirs == "other time" { act("PATCH", day(1), json!({ "subject": "Theirs" })) }
        if theirs == "deleted" { act("DELETE", day(1), json!({})) }
        let own = m.lock().unwrap().mails.len();
        down.store(false, SeqCst);
        for _ in 0..3 { let _ = block_on(u.engine.refresh_calendars(s.id)); }
        let see = |u: &Ugot| u.store.occurrences(mon(), mon() + 9 * D).unwrap().into_iter().map(|o| (o.event.start - mon(), o.event.end - o.event.start, o.event.title, o.event.place, o.event.private)).collect::<Vec<_>>();
        let (here, there, said) = (see(&u), see(&new().0), alerts(&mut heard));
        assert_eq!(here, there, "{what}");
        let has = |day: i64| here.iter().find(|e| e.0.div_euclid(D) == day);
        match theirs {
            "" => assert!(said.is_empty() && has(2).unwrap().4 && has(3).is_none(), "{what}: {said:?} {here:?}"),
            _ => assert!(said.len() == 1 && said[0].contains("changed elsewhere"), "{what}: {said:?}"),
        }
        match theirs {
            "series" => assert!(here[0].3 == "Their hall", "{what}"), "hours" => assert_eq!(here[0].0, 15 * H, "{what}"),
            "time" => assert_eq!(has(2).unwrap().2, "Theirs", "{what}"), "other time" => assert_eq!(has(1).unwrap().2, "Theirs", "{what}"),
            "deleted" => assert!(has(1).is_none(), "{what}"), "both" => assert!(here[0].3 == "Their hall" && has(2).unwrap().2 == "Theirs", "{what}"), _ => {}
        }
        // One mail for the series, which arrived the first time, and one for each special time that needs it. None where somebody else was first.
        let mails = m.lock().unwrap().mails.clone();
        assert!(own - usize::from(!theirs.is_empty()) <= 1 + usize::from(theirs == "both") && mails.len() - own <= if theirs.is_empty() { 2 } else { 0 }, "{what}: {own} {mails:?}");
    } } }
}
fn every_field(lost: bool) {
    let fields = ["title", "place", "notes", "longer", "shorter", "end zone", "alerts", "free", "private", "color", "hour", "zone", "rule", "whole"];
    std::thread::scope(|all| for (service, keeps) in [("google", true), ("caldav", true), ("microsoft", true), ("microsoft", false)] { all.spawn(move || for open in [false, true] { for how in fields {
        // A time of its own has no rule, and what Google does with a changed time of a series that moves is written nowhere.
        if service == "google" && ["hour", "zone", "rule", "whole"].contains(&how) || lost && (service != "microsoft" || ["title", "place", "notes", "alerts", "free", "private", "color"].contains(&how)) { continue }
        let what = format!("{service}, keeps {keeps}: {how} of the series, private series {open}, answer lost {lost}");
        let (g, m, d) = (Arc::new(Mutex::new(goo())), Arc::new(Mutex::new(Ms { keeps, scope: format!("openid email profile {CALS}"), user: "me@test.dev".into(), ..Ms::default() })), Arc::new(Mutex::new(Dav::default())));
        let lose = Arc::new(AtomicBool::new(false));
        let w = { let (g, m, d, l) = (g.clone(), m.clone(), d.clone(), lose.clone()); Web::start(move |q| { let r = match service { "google" => google(&g, q), "microsoft" => graph(&m, q), _ => dav(&d, q) }; if q.method == "PATCH" && l.swap(false, SeqCst) { res(502, "") } else { r } }) };
        let new = || match service { "google" => { let (u, a) = with_google(&w); let s = sign_in(&u, a).unwrap(); (u, s) } "microsoft" => { let (u, a) = on_ms(&w); let s = sign_in(&u, a).unwrap(); (u, s) } _ => { let u = plain(); let s = connect_again(&u, &w); (u, s) } };
        let (u, s) = new();
        let k = u.calendar(match service { "google" => "Me", "microsoft" => "Calendar MS", _ => "Work & more" });
        u.store.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=15".into(), zone: "Europe/Madrid".into(), private: open, alerts: vec![10], ..draft(k, "Class", mon() + 9 * H) }).unwrap();
        for _ in 0..2 { u.refresh(&s) }
        let nth = |n: usize| u.store.occurrences(mon() - D, mon() + 20 * D).unwrap().remove(n);
        let set = |d: &mut EventDraft, f: &str, n: i64| match f {
            "title" => d.title = format!("Course {n}"), "place" => d.place = format!("Hall {n}"), "notes" => d.notes = format!("Books {n}"), "longer" => d.end += n * H, "shorter" => d.end -= n * H / 4,
            "end zone" => d.end_zone = if n == 1 { "Asia/Tokyo" } else { "Asia/Kolkata" }.into(), "alerts" => d.alerts = vec![20 + n as i32], "free" => d.free = !d.free, "private" => d.private = !d.private,
            "color" => d.color = Some(ugot_core::colors::GOOGLE[n as usize].1), "hour" => { d.start += n * H; d.end += n * H } "zone" => d.zone = if n == 1 { "Asia/Tokyo" } else { "Asia/Kolkata" }.into(), "rule" => d.repeats = "FREQ=DAILY;COUNT=16".into(),
            _ => { d.start = d.start.div_euclid(D) * D; d.end = d.start + D; d.all_day = true; d.zone.clear(); d.end_zone.clear() }
        };
        // One time for each field.
        for (n, own) in fields.iter().filter(|f| **f != "rule").enumerate() {
            let o = nth(n + 1); let mut e = o.event.clone(); set(&mut e, own, 1);
            u.store.change_event(o.event_id, o.original_start, Scope::This, &e).unwrap();
        }
        for _ in 0..2 { u.refresh(&s) }
        let mut heard = u.store.subscribe();
        let o = nth(0); let mut e = o.event.clone(); set(&mut e, how, 2);
        lose.store(lost, SeqCst);
        u.store.change_event(o.event_id, o.original_start, Scope::All, &e).unwrap();
        let see = |u: &Ugot| u.store.occurrences(mon() - D, mon() + 20 * D).unwrap().into_iter().map(|o| { let e = o.event; (e.title, e.start, e.end, e.all_day, e.zone, e.end_zone, e.place, e.notes, e.alerts, e.free, e.private, e.color) }).collect::<Vec<_>>();
        let wished = see(&u);
        for _ in 0..3 { let _ = block_on(u.engine.refresh_calendars(s.id)); }
        assert_eq!(see(&u), wished, "{what}");
        assert_eq!(see(&new().0), wished, "{what}, on the next computer");
        assert!(alerts(&mut heard).is_empty(), "{what}");
    } }); });
}
/// Microsoft takes the change of the series, forgets the private time, and does not keep it private when it is sent again. The user is told.
#[test]
fn microsoft_a_forgotten_time_that_does_not_stay_private_is_told() {
    let m = Arc::new(Mutex::new(Ms { scope: format!("openid email profile {CALS}"), user: "me@test.dev".into(), ..Ms::default() }));
    let deaf = Arc::new(AtomicBool::new(false));
    let w = { let (m, x) = (m.clone(), deaf.clone()); Web::start(move |q| {
        if !x.load(SeqCst) || q.method != "PATCH" { return graph(&m, q) }
        let mut b = q.json(); b.as_object_mut().unwrap().remove("sensitivity");
        graph(&m, &Req { method: q.method.clone(), path: q.path.clone(), heads: q.heads.clone(), body: b.to_string() })
    }) };
    let (u, a) = on_ms(&w); let s = sign_in(&u, a).unwrap(); let k = u.calendar("Calendar MS");
    u.store.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=5".into(), ..draft(k, "Class", mon() + 9 * H) }).unwrap();
    u.refresh(&s);
    let o = nth(&u, "Class", 2); u.store.change_event(o.event_id, o.original_start, Scope::This, &EventDraft { private: true, ..o.event.clone() }).unwrap();
    for _ in 0..2 { u.refresh(&s) }
    deaf.store(true, SeqCst);
    let mut heard = u.store.subscribe();
    let o = nth(&u, "Class", 0); u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { end: o.event.end + H, ..o.event.clone() }).unwrap();
    for _ in 0..2 { u.refresh(&s) }
    let said = alerts(&mut heard);
    assert!(said.len() == 1 && said[0].contains("is not private") && !nth(&u, "Class", 2).event.private, "{said:?}");
}

// ----------------------------------------------------------------- found in the review of 0.1.7, for 0.1.8

type Seen = Vec<(String, i64, i64, bool, String, String, String, bool, bool)>;
fn view(u: &Ugot, k: i64) -> Seen {
    let m = mon();
    let mut v: Seen = u.store.occurrences(m - 40 * D, m + 60 * D).unwrap().into_iter().filter(|o| o.event.calendar_id == k && !o.cancelled).map(|o| { let e = o.event; (e.title, e.start - m, e.end - e.start, e.all_day, e.zone, e.end_zone, e.place, e.private, e.free) }).collect();
    v.sort(); v
}
fn days(u: &Ugot, k: i64, title: &str) -> Vec<(i64, i64, bool)> { view(u, k).into_iter().filter(|e| e.0 == title).map(|e| (e.1.div_euclid(D), e.1.rem_euclid(D) / H, e.3)).collect() }
fn nth(u: &Ugot, title: &str, n: usize) -> Occurrence { u.store.occurrences(mon(), mon() + 7 * D).unwrap().into_iter().filter(|o| o.event.title == title).nth(n).unwrap() }
fn goo_series(title: &str) -> (Web, Arc<Mutex<Goo>>, Ugot, Source, i64) {
    let (w, g) = google_server(goo());
    let (u, a) = with_google(&w); let s = sign_in(&u, a).unwrap(); let k = u.calendar("Me");
    u.store.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=4".into(), private: true, ..draft(k, title, mon() + 9 * H) }).unwrap();
    u.refresh(&s);
    (w, g, u, s, k)
}
/// One time of a series becomes a whole day, or one of whole days gets hours: another computer sees the same.
#[test]
fn caldav_one_time_becomes_a_whole_day() {
    let (w, _d) = dav_server(Dav::default());
    let u = plain(); let s = connect(&u, &w); let k = u.calendar("Work & more");
    for (title, zone, whole) in [("Hours", "Europe/Madrid", false), ("Days", "", true)] {
        let t = mon() + if whole { 0 } else { 9 * H };
        u.store.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=4".into(), zone: zone.into(), all_day: whole, end: t + if whole { D } else { H }, ..draft(k, title, t) }).unwrap();
        u.refresh(&s);
        let o = u.store.occurrences(mon(), mon() + 7 * D).unwrap().into_iter().filter(|o| o.event.title == title).nth(1).unwrap();
        let day = o.event.start.div_euclid(D) * D;
        let e = if whole { EventDraft { start: day + 9 * H, end: day + 10 * H, all_day: false, zone: "Europe/Madrid".into(), ..o.event.clone() } } else { EventDraft { start: day, end: day + D, all_day: true, zone: String::new(), ..o.event.clone() } };
        u.store.change_event(o.event_id, o.original_start, Scope::This, &e).unwrap();
        let wished = view(&u, k);
        u.refresh(&s);
        assert_eq!(view(&u, k), wished, "{title}");
    }
    let v = plain(); connect_again(&v, &w); let j = v.calendar("Work & more");
    assert_eq!(view(&u, k), view(&v, j));
}
/// A time that was moved long ago is changed again, while somebody else changes the whole series.
#[test]
#[ignore = "0.1.8: the moved time is shown at its old hour"]
fn google_a_moved_time_after_a_conflict() {
    let (_w, g, u, s, k) = goo_series("Class");
    let o = nth(&u, "Class", 1);
    u.store.change_event(o.event_id, o.original_start, Scope::This, &EventDraft { start: o.event.start + 4 * H, end: o.event.end + 4 * H, ..o.event.clone() }).unwrap();
    for _ in 0..2 { u.refresh(&s) }
    // Elsewhere: another title for all. Here at the same time: a place for the moved one, and a title.
    { let mut g = g.lock().unwrap(); let (id, mut v) = g.events.iter().find(|e| !e.0.contains('_')).map(|e| (e.0.clone(), e.1.clone())).unwrap(); v["location"] = "Hall".into(); g.put(&id, v); }
    let o = nth(&u, "Class", 1);
    u.store.change_event(o.event_id, o.original_start, Scope::This, &EventDraft { place: "Room 9".into(), ..o.event.clone() }).unwrap();
    let o = nth(&u, "Class", 0);
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { notes: "bring books".into(), ..o.event.clone() }).unwrap();
    for _ in 0..4 { u.refresh(&s) }
    assert!(days(&u, k, "Class").contains(&(1, 13, false)), "the moved time is shown at its old hour, although it is moved at Google and for everybody else");
}
/// A series becomes whole days, and one time of it had been moved.
#[test]
fn whole_days_with_a_moved_time() {
    let u = plain(); let k = u.store.calendars().unwrap()[0].id;
    u.store.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=4".into(), ..draft(k, "Class", mon() + 9 * H) }).unwrap();
    let o = nth(&u, "Class", 1);
    u.store.change_event(o.event_id, o.original_start, Scope::This, &EventDraft { start: o.event.start + 4 * H, end: o.event.end + 4 * H, ..o.event.clone() }).unwrap();
    let o = nth(&u, "Class", 0);
    let day = o.event.start.div_euclid(D) * D;
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { start: day, end: day + D, all_day: true, zone: String::new(), ..o.event.clone() }).unwrap();
    let all: Vec<_> = view(&u, k).into_iter().map(|e| (e.1, e.2, e.3)).collect();
    assert!(all.iter().all(|e| e.0 % D == 0 && e.1 % D == 0), "a whole day with hours in it");
    assert_eq!(all.iter().map(|e| e.0).collect::<Vec<_>>(), (0..4).map(|n| n * D).collect::<Vec<_>>());
    // One of them on another day, and all with hours again.
    let o = nth(&u, "Class", 1);
    u.store.change_event(o.event_id, o.original_start, Scope::This, &EventDraft { start: o.event.start + 5 * D, end: o.event.end + 5 * D, ..o.event.clone() }).unwrap();
    let o = nth(&u, "Class", 0);
    let start = o.event.start + 9 * H;
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { start, end: start + H, all_day: false, zone: "UTC".into(), ..o.event.clone() }).unwrap();
    assert_eq!(view(&u, k).into_iter().map(|e| (e.1, e.2, e.3)).collect::<Vec<_>>(), [0, 2, 3, 6].map(|n| (n * D + 9 * H, H, false)));
}
/// What a server gives as the address for everybody may lead to another host, or hold somebody's password. Neither is passed on.
#[test]
#[ignore = "0.1.8: such an address is shown"]
fn a_public_address_on_another_host_or_with_a_password() {
    for (what, wrong) in [("https://evil.example/x", "evil.example"), ("https://me:pw@evil.example/x", "pw@")] {
        let (d, c) = (Mutex::new(Dav::default()), Mutex::new(Club { kind: "oc-resource-sharing, oc-calendar-publishing", rights: "write-acl", ..Club::default() }));
        let w = Web::start(move |q| {
            if q.method != "PROPFIND" || !q.body.contains("invite") { return club(&c, &d, q) }
            res(207, format!("{DAV}<D:response><D:href>/cal/me/work/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/><C:calendar/></D:resourcetype><S:publish-url><D:href>{what}</D:href></S:publish-url></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response></D:multistatus>"))
        });
        let u = plain(); let _s = connect(&u, &w); let k = u.calendar("Work & more");
        let l = here(block_on(u.engine.sharing(k)).unwrap()).link.unwrap();
        assert!(!l.address.contains(wrong) && !l.why.is_empty(), "{l:?}");
    }
}
/// Everybody is no person, however the service writes the word.
#[test]
#[ignore = "0.1.8: everybody is listed as a person"]
fn google_everybody_in_capitals() {
    let (_w, r, u, _s, k) = sharing_google();
    allow(&u, &r, k).unwrap();
    r.lock().unwrap().rules.push(json!({ "id": "default", "role": "reader", "scope": { "type": "DEFAULT" } }));
    let s = here(block_on(u.engine.sharing(k)).unwrap());
    assert!(s.link.is_some_and(|l| l.role.is_some()) && s.people.len() == 2, "{:?}", s.people);
}
/// Two o'clock comes twice that night. A time from two to two is an hour long, also for the next computer.
#[test]
#[ignore = "0.1.8: the second part begins with 0 minutes there"]
fn a_cut_on_the_night_the_clocks_go_back() {
    let t = 1_824_681_600_000; // 28 October 2027, two o'clock in Madrid
    let mut bad = vec![];
    for service in ["google", "caldav", "microsoft"] {
        let (g, m, d) = (Arc::new(Mutex::new(goo())), Arc::new(Mutex::new(Ms { scope: format!("openid email profile {CALS}"), user: "me@test.dev".into(), ..Ms::default() })), Arc::new(Mutex::new(Dav::default())));
        let w = Web::start(move |q| match service { "google" => google(&g, q), "microsoft" => graph(&m, q), _ => dav(&d, q) });
        let new = || match service { "google" => { let (u, a) = with_google(&w); let s = sign_in(&u, a).unwrap(); (u, s) } "microsoft" => { let (u, a) = on_ms(&w); let s = sign_in(&u, a).unwrap(); (u, s) } _ => { let u = plain(); let s = connect_again(&u, &w); (u, s) } };
        let (u, s) = new(); let k = u.calendar(match service { "google" => "Me", "microsoft" => "Calendar MS", _ => "Work & more" });
        u.store.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=8".into(), zone: "Europe/Madrid".into(), ..draft(k, "Night", t) }).unwrap();
        let all = |u: &Ugot| u.store.occurrences(t - D, t + 12 * D).unwrap().into_iter().map(|o| (o.event.start, (o.event.end - o.event.start) / 60_000)).collect::<Vec<_>>();
        let before = all(&u);
        let o = u.store.occurrences(t - D, t + 12 * D).unwrap().remove(3);
        u.store.change_event(o.event_id, o.original_start, Scope::Following, &EventDraft { place: "Hall".into(), ..o.event.clone() }).unwrap();
        for _ in 0..2 { u.refresh(&s) }
        for (who, v) in [("here", all(&u)), ("there", all(&new().0))] { if v != before { bad.push(format!("{service} {who}: {v:?}")) } }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}
/// A time that is left out of a series stays out when a later change is undone, although the change had put a time in its place.
#[test]
fn an_undo_brings_back_no_time_that_was_left_out() {
    let (w, _d) = dav_server(Dav::default());
    let u = plain(); let s = connect(&u, &w); let k = u.calendar("Work & more");
    u.store.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=5".into(), ..draft(k, "Class", mon() + 9 * H) }).unwrap();
    let o = nth(&u, "Class", 1); u.store.remove_event(o.event_id, o.original_start, Scope::This).unwrap();
    let o = nth(&u, "Class", 0); u.store.change_event(o.event_id, o.original_start, Scope::This, &EventDraft { place: "Hall".into(), ..o.event.clone() }).unwrap();
    for _ in 0..2 { u.refresh(&s) }
    let before = view(&u, k);
    let o = nth(&u, "Class", 0);
    let undo = u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { start: o.event.start + D, end: o.event.end + D, ..o.event.clone() }).unwrap();
    u.store.undo_event(undo).unwrap();
    assert_eq!(view(&u, k), before);
    for _ in 0..2 { u.refresh(&s) }
    assert_eq!(view(&u, k), before);
}
/// Ugot is closed and opened again.
fn reopened(u: Ugot, service: &str, w: &Web) -> Ugot {
    let (store, secrets) = (u.store.clone(), u.secrets.clone());
    drop(u);
    let mut s = Services { system: System(None), ..Services::default() };
    match service {
        "google" => { s.google_calendar = w.url("/cal/"); (s.google.auth_url, s.google.token_url) = (w.url("/auth"), w.url("/token")) }
        "microsoft" => { s.graph_calendar = w.url("/me/"); (s.microsoft.auth_url, s.microsoft.token_url) = (w.url("/auth"), w.url("/token")) }
        _ => {}
    }
    let client = || Some(OAuthClient { id: "client-1".into(), secret: None });
    Ugot { engine: Engine::start_with(store.clone(), secrets.clone(), Config { google: client(), microsoft: client(), google_calendar: true, google_sharing: true, ..Config::default() }, s).unwrap(), store, secrets }
}
/// Whatever Ugot wanted to be there before the first try stands there after any number of them, whichever answer got lost, and also when Ugot
/// was closed in between.
#[test]
fn whichever_answer_gets_lost_all_arrives() {
    let t = mon() + 9 * H;
    let bad = Mutex::new(vec![]);
    std::thread::scope(|all| for (service, keeps) in [("google", true), ("caldav", true), ("microsoft", true), ("microsoft", false)] { let bad = &bad; all.spawn(move || for change in ["title", "hour", "rule", "cut", "cut and place", "cut and hour", "delete", "delete one"] {
        // What Google does with a changed time of a series that moves is written nowhere.
        if service == "google" && ["hour", "rule"].contains(&change) { continue }
        for lost in 1.. {
            let how = ["once", "again", "closed"][lost % 3];
            let what = format!("{service}, keeps {keeps}: {change}, answer {lost} lost, {how}");
            let (g, m, d) = (Arc::new(Mutex::new(goo())), Arc::new(Mutex::new(Ms { keeps, scope: format!("openid email profile {CALS}"), user: "me@test.dev".into(), ..Ms::default() })), Arc::new(Mutex::new(Dav::default())));
            // After how many answers one gets lost, and how many times that happens.
            let left = Arc::new(Mutex::new((0usize, 0usize)));
            let times = if how == "again" { 3 } else { 1 };
            let w = { let (g, m, d, l) = (g.clone(), m.clone(), d.clone(), left.clone()); Web::start(move |q| {
                let r = match service { "google" => google(&g, q), "microsoft" => graph(&m, q), _ => dav(&d, q) };
                let mut l = l.lock().unwrap();
                if l.1 == 0 { return r }
                l.0 -= 1;
                if l.0 == 0 { *l = (lost, l.1 - 1); res(502, "") } else { r }
            }) };
            let new = || match service { "google" => { let (u, a) = with_google(&w); let s = sign_in(&u, a).unwrap(); (u, s) } "microsoft" => { let (u, a) = on_ms(&w); let s = sign_in(&u, a).unwrap(); (u, s) } _ => { let u = plain(); let s = connect_again(&u, &w); (u, s) } };
            let (u, s) = new();
            let k = u.calendar(match service { "google" => "Me", "microsoft" => "Calendar MS", _ => "Work & more" });
            let id = u.store.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=9".into(), ..draft(k, "Class", t) }).unwrap();
            u.refresh(&s);
            let at = |n: i64| u.store.occurrences(mon() - D, mon() + 20 * D).unwrap().into_iter().find(|o| o.event_id == id && o.original_start == t + n * D).unwrap();
            // Whether Google keeps such times behind the end of a series is written nowhere, and the other Microsoft is made up.
            for n in [1, 2, 3, 6, 7].into_iter().filter(|n| *n < 5 || service == "caldav" || !keeps) {
                let o = at(n); let mut e = o.event.clone();
                match n { 1 | 6 => e.private = true, 2 | 7 => { e.start += 2 * H; e.end += 2 * H } _ => e.place = "Hall".into() }
                u.store.change_event(id, o.original_start, Scope::This, &e).unwrap();
            }
            u.store.remove_event(id, t + 4 * D, Scope::This).unwrap();
            for _ in 0..2 { u.refresh(&s) }
            assert_eq!(u.store.source_uploads(s.id).unwrap(), 0, "{what}");
            let mut heard = u.store.subscribe();
            let o = at(if change.starts_with("cut") { 5 } else { 0 }); let mut e = o.event.clone();
            *left.lock().unwrap() = (lost, times);
            let scope = if change.starts_with("cut") { Scope::Following } else if change == "delete one" { Scope::This } else { Scope::All };
            match change { "title" => e.title = "Course".into(), "rule" => e.repeats = "FREQ=DAILY;COUNT=10".into(), "cut and place" => e.place = "Room".into(), _ => { e.start += H; e.end += H } }
            if ["cut", "delete", "delete one"].contains(&change) { u.store.remove_event(id, o.original_start, scope).unwrap(); } else { u.store.change_event(id, o.original_start, scope, &e).unwrap(); }
            let see = |u: &Ugot| u.store.occurrences(mon() - D, mon() + 20 * D).unwrap().into_iter().filter(|o| !o.cancelled).map(|o| (o.event.title, (o.event.start - t) / H, (o.event.end - t) / H, o.event.place, o.event.private)).collect::<Vec<_>>();
            let wished = see(&u);
            let _ = block_on(u.engine.refresh_calendars(s.id));
            let u = if how == "closed" { reopened(u, service, &w) } else { u };
            for _ in 0..times + 2 { let _ = block_on(u.engine.refresh_calendars(s.id)); }
            // As many as there are.
            let enough = std::mem::take(&mut *left.lock().unwrap()).1 == times;
            for _ in 0..2 { let _ = block_on(u.engine.refresh_calendars(s.id)); }
            let (here, there, said) = (see(&u), see(&new().0), alerts(&mut heard));
            if here != wished || there != wished || !said.is_empty() { bad.lock().unwrap().push(format!("{what}: gone {:?}, too much here {:?}, there {:?}, said {said:?}", wished.iter().filter(|x| !here.contains(x) || !there.contains(x)).collect::<Vec<_>>(), here.iter().filter(|x| !wished.contains(x)).collect::<Vec<_>>(), there.iter().filter(|x| !wished.contains(x)).collect::<Vec<_>>())) }
            if enough { break }
        }
    }); });
    let bad = bad.into_inner().unwrap();
    assert!(bad.is_empty(), "{} wrong\n{}", bad.len(), bad.join("\n"));
}
/// The answer to a new event gets lost, and the user changes it before the next try. Also what Microsoft says in its own way.
#[test]
fn microsoft_another_change_after_a_new_one_lost_its_answer() {
    for what in ["rule", "end", "cut", "private", "nothing"] {
        let (w, g, u, a) = with_ms(Ms::default());
        let s = sign_in(&u, a).unwrap(); let k = u.calendar("Calendar MS");
        g.lock().unwrap().drops = true;
        let id = u.store.add_event(&EventDraft { repeats: "FREQ=WEEKLY;COUNT=5".into(), ..draft(k, "Class", mon() + 9 * H) }).unwrap();
        let _ = block_on(u.engine.refresh_calendars(s.id));
        let all = |u: &Ugot| u.store.occurrences(mon(), mon() + 60 * D).unwrap().into_iter().filter(|o| !o.cancelled).map(|o| (o.event.start - mon(), o.event.private)).collect::<Vec<_>>();
        let o = nth(&u, "Class", 0); let e = o.event.clone();
        match what {
            "rule" => { u.store.change_event(id, o.original_start, Scope::All, &EventDraft { repeats: "FREQ=DAILY;COUNT=3".into(), ..e }).unwrap(); }
            "end" => { u.store.change_event(id, o.original_start, Scope::All, &EventDraft { repeats: "FREQ=WEEKLY;COUNT=2".into(), ..e }).unwrap(); }
            "cut" => { u.store.remove_event(id, o.original_start + 14 * D, Scope::Following).unwrap(); }
            "private" => { u.store.change_event(id, o.original_start, Scope::All, &EventDraft { private: true, ..e }).unwrap(); }
            _ => {}
        }
        let wished = all(&u);
        for _ in 0..3 { let _ = block_on(u.engine.refresh_calendars(s.id)); }
        let (v, b) = on_ms(&w); sign_in(&v, b).unwrap();
        assert_eq!((all(&u), all(&v)), (wished.clone(), wished), "{what}");
        if what == "nothing" { assert_eq!(w.count(|q| q.method == "PATCH"), 0) }
    }
}
/// A series made west of Greenwich becomes whole days, and then one of them moves by a day. The made-up server names its days by the clocks
/// that the series was made by. What the real one does then is not written anywhere.
#[test]
#[ignore = "0.1.8: the change of one day is lost"]
fn microsoft_one_of_the_whole_days_that_had_hours() {
    let (_w, _g, u, a) = with_ms(Ms::default());
    let s = sign_in(&u, a).unwrap(); let k = u.calendar("Calendar MS");
    u.store.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=5".into(), zone: "America/New_York".into(), ..draft(k, "Class", mon() + 23 * H) }).unwrap();
    for _ in 0..2 { u.refresh(&s) }
    let o = nth(&u, "Class", 2);
    let start = o.event.start.div_euclid(D) * D;
    u.store.change_event(o.event_id, o.original_start, Scope::All, &EventDraft { all_day: true, zone: String::new(), start, end: start + D, ..o.event }).unwrap();
    for _ in 0..2 { u.refresh(&s) }
    let o = nth(&u, "Class", 0);
    u.store.change_event(o.event_id, o.original_start, Scope::This, &EventDraft { start: o.event.start + D, end: o.event.end + D, ..o.event }).unwrap();
    let before = days(&u, k, "Class");
    for _ in 0..2 { u.refresh(&s) }
    assert_eq!(days(&u, k, "Class"), before);
}
/// "This and all after it" in two parts: the service takes the new one and refuses to end the old one.
#[test]
#[ignore = "0.1.8: the new part stays beside the old one"]
fn microsoft_a_cut_that_is_refused_leaves_nothing_twice() {
    let m = Arc::new(Mutex::new(Ms { scope: format!("openid email profile {CALS}"), user: "me@test.dev".into(), ..Ms::default() }));
    let no = Arc::new(AtomicBool::new(false));
    let w = { let (m, no) = (m.clone(), no.clone()); Web::start(move |q| if q.method == "PATCH" && no.load(SeqCst) { res(403, "") } else { graph(&m, q) }) };
    let (u, a) = on_ms(&w); let s = sign_in(&u, a).unwrap(); let k = u.calendar("Calendar MS");
    u.store.add_event(&EventDraft { repeats: "FREQ=DAILY;COUNT=5".into(), ..draft(k, "Class", mon() + 9 * H) }).unwrap();
    for _ in 0..2 { u.refresh(&s) }
    no.store(true, SeqCst);
    let o = nth(&u, "Class", 2);
    u.store.change_event(o.event_id, o.original_start, Scope::Following, &EventDraft { place: "Hall".into(), ..o.event }).unwrap();
    for _ in 0..3 { let _ = block_on(u.engine.refresh_calendars(s.id)); }
    assert_eq!(days(&u, k, "Class").len(), 5);
}
// Also for 0.1.8, without a test yet:
// - Undo after the host was told may send an answer from before once more.
// - A host who is only a urn:uuid in the file, without EMAIL, has no name in the question.
// - Whether Google and Microsoft keep moved times behind the new end of a series is written nowhere. If they do, those stay there.
