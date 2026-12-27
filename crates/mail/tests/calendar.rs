//! Calendars that live elsewhere, all of them made up: no real account, no real calendar and nothing outside this computer.
use std::sync::atomic::Ordering::SeqCst;
use futures_executor::block_on;
use serde_json::{json, Value};
use std::{collections::BTreeMap, io::{BufRead, BufReader, Read, Write}, net::{TcpListener, TcpStream}, sync::{Arc, Mutex}, time::{Duration, Instant}};
use ugot_core::{calendar::{repeats::{Rule, Series}, sync::{Remote, Source}, zones, *}, *};
use ugot_mail::{calendar::{system::{Shown, System, SystemCalendars}, Access, CalendarServer}, Config, Engine, Error, Services};

const H: i64 = 3_600_000;
const D: i64 = 24 * H;
/// Next Monday at midnight UTC, so that everything is inside what the services are asked for.
fn mon() -> i64 { let d = now_ms().div_euclid(D); (d + 7 - i64::from(zones::weekday(d))) * D }
fn draft(calendar_id: i64, title: &str, start: i64) -> EventDraft { EventDraft { calendar_id, title: title.into(), start, end: start + H, all_day: false, zone: "UTC".into(), place: String::new(), notes: String::new(), repeats: String::new(), guests: vec![], alerts: vec![], free: false } }

struct Ugot { engine: Engine, store: Store, #[allow(dead_code)] secrets: Arc<MemorySecrets> }
impl Drop for Ugot { fn drop(&mut self) { self.engine.shutdown() } }
fn ugot(services: Services) -> Ugot {
    let (store, secrets) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()));
    let client = || Some(OAuthClient { id: "client-1".into(), secret: None });
    Ugot { engine: Engine::start_with(store.clone(), secrets.clone(), Config { google: client(), microsoft: client(), google_calendar: true, ..Config::default() }, services).unwrap(), store, secrets }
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
    stuck: std::sync::atomic::AtomicBool }
impl Mac {
    fn new(access: Access, answers: Access) -> Arc<Self> { Arc::new(Self { access: access.into(), answers, asked: 0.into(), events: Mutex::default(), heard: Mutex::default(), refuses: Mutex::default(), stuck: false.into() }) }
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
            (None, None) => { all.remove(i); }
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
            let s: String = d.files.iter().filter(|f| f.0.starts_with(p) && f.1.0 > since).map(|(h, f)| props(h, &format!("<D:getetag>{}</D:getetag>", tag(f.0)))).chain(d.gone.iter().filter(|g| g.1 > since).map(|g| format!("<D:response><D:href>{}</D:href><D:status>HTTP/1.1 404 Not Found</D:status></D:response>", g.0))).collect();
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
            if m == "DELETE" { d.gone.push((p.into(), n)); return res(if d.files.remove(p).is_some() { 204 } else { 404 }, "") }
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
fn connect(u: &Ugot, w: &Web) -> Source {
    let found = block_on(u.engine.calendar_server(w.url(""))).unwrap();
    assert_eq!(found.url, w.url("/dav/"));
    assert_eq!(w.count(|r| !r.head("authorization").is_empty()), 0, "no password before the user saw the server");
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
fn connect_again(u: &Ugot, w: &Web) -> Source { w.forget(); connect(u, w) }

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
    mailed: Vec<String>, unsaid: usize, scope: String, owner: String, tokens: usize, refuses: Option<(u16, &'static str)>, drops: bool, forgets: bool }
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
            merge(&mut v, &q.json());
            let v = g.put(&id, v);
            if std::mem::take(&mut g.drops) { return res(503, "") }
            js(200, v)
        }
        ("GET", [id, "instances"]) => {
            let at = q.param("originalStart").unwrap();
            let name = format!("{id}_{}", at.replace(['-', ':'], ""));
            js(200, json!({ "items": [g.events.get(&name).cloned().unwrap_or_else(|| { let mut v = g.events[*id].clone(); let m = v.as_object_mut().unwrap(); m.remove("recurrence"); let ms: i64 = zones::rfc3339(&at).unwrap(); m.insert("id".into(), name.clone().into()); m.insert("recurringEventId".into(), (*id).into()); m.insert("originalStartTime".into(), json!({ "dateTime": at })); m.insert("start".into(), json!({ "dateTime": at, "timeZone": "UTC" })); m.insert("end".into(), json!({ "dateTime": iso(ms + H), "timeZone": "UTC" })); v })] }))
        }
        ("GET", [id]) => match g.events.get(*id) { Some(e) => js(200, e.clone()), None => err(404, "notFound") },
        (m @ ("PATCH" | "DELETE"), [id]) => {
            let old = g.events.get(*id).cloned();
            if old.as_ref().is_some_and(|o| o["status"] == "cancelled") && m == "DELETE" { return err(410, "deleted") }
            if let (Some(o), false) = (&old, q.head("if-match").is_empty()) { if o["etag"] != q.head("if-match") { return err(412, "conditionNotMet") } }
            // A time of a series that never differed has no entry yet.
            let mut v = match (old, id.split_once('_')) { (Some(o), _) => o, (None, Some((of, at))) => { let mut v = g.events[of].clone(); let at = format!("{}-{}-{}T{}:{}:{}Z", &at[..4], &at[4..6], &at[6..8], &at[9..11], &at[11..13], &at[13..15]); v.as_object_mut().unwrap().remove("recurrence"); v["recurringEventId"] = of.into(); v["originalStartTime"] = json!({ "dateTime": at }); v } _ => return err(404, "notFound") };
            if m == "DELETE" { v["status"] = "cancelled".into(); g.put(id, v); return res(204, "") }
            merge(&mut v, &q.json());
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
    let q: BTreeMap<String, String> = url::Url::parse(&f.url).unwrap().query_pairs().into_owned().collect();
    let mut c = TcpStream::connect(("127.0.0.1", url::Url::parse(&q["redirect_uri"]).unwrap().port().unwrap())).unwrap();
    write!(c, "GET /?state={}&code=abc HTTP/1.1\r\nHost: x\r\n\r\n", q["state"]).unwrap();
    let mut s = String::new();
    c.read_to_string(&mut s).unwrap();
    block_on(f.finish())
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
    let mut v = gev("Dentist", t); v["colorId"] = "3".into();
    g.lock().unwrap().put("dent", v);
    edit("Dentist", "Mine");
    u.refresh(&s);
    { let v = g.lock().unwrap().titled("Mine"); assert!(v["colorId"] == "3" && alerts(&mut e).is_empty()); }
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
struct Ms { n: u64, events: BTreeMap<String, Value>, mails: Vec<String>, scope: String, user: String, drops: bool, refuses: Option<u16> }
const CALS: &str = "https://graph.microsoft.com/Calendars.ReadWrite";
fn mev(title: &str, start: i64) -> Value { json!({ "subject": title, "start": { "dateTime": &iso(start)[..19], "timeZone": "UTC" }, "end": { "dateTime": &iso(start + H)[..19], "timeZone": "UTC" }, "isAllDay": false, "originalStartTimeZone": "UTC", "isOrganizer": true, "organizer": { "emailAddress": { "address": "me@test.dev", "name": "Me" } }, "attendees": [], "body": { "contentType": "text", "content": "" }, "location": { "displayName": "" }, "showAs": "busy", "isReminderOn": false, "reminderMinutesBeforeStart": 15, "type": "singleInstance" }) }
fn person(m: &str, a: &str) -> Value { json!({ "type": "required", "status": { "response": a }, "emailAddress": { "address": m, "name": m } }) }
fn ms(v: &Value) -> i64 { let z = zones::zone(v["timeZone"].as_str().unwrap()).unwrap(); zones::moment(zones::rfc3339(&format!("{}Z", &v["dateTime"].as_str().unwrap()[..19])).unwrap() / 1000, &z).unwrap() }
impl Ms {
    fn put(&mut self, id: &str, mut v: Value) -> Value { self.n += 1; v["id"] = id.into(); v["changeKey"] = format!("k{}", self.n).into(); if v["iCalUId"].is_null() { v["iCalUId"] = format!("ical-{id}").into() }
        for w in ["start", "end"] { let t = ms(&v[w]); if w == "start" { if let Some(z) = v[w]["timeZone"].as_str().filter(|z| *z != "UTC").map(String::from) { v["originalStartTimeZone"] = z.into() } } v[w] = json!({ "dateTime": format!("{}.0000000", &iso(t)[..19]), "timeZone": "UTC" }) }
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
    if q.method != "GET" { if let Some(s) = g.refuses { return err(s) } }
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
            if m == "PATCH" { merge(&mut v, &q.json()) }
            g.mail(&v);
            if let Some((of, day)) = id.split_once('~') {
                let mut s = g.events[of].clone();
                let mut all = s["exceptionOccurrences"].as_array().cloned().unwrap_or_default();
                all.retain(|x| x["id"] != *id);
                if m == "PATCH" { v["type"] = "exception".into(); all.push(v.clone()) } else { let mut c = s["cancelledOccurrences"].as_array().cloned().unwrap_or_default(); c.push(format!("OID.{of}.{day}").into()); s["cancelledOccurrences"] = c.into() }
                s["exceptionOccurrences"] = all.into();
                g.put(of, s);
            } else if m == "PATCH" { v = g.put(id, v) } else { g.events.remove(*id); }
            if m == "PATCH" { js(200, v) } else { res(204, "") }
        }
        ("POST", ["events", id, verb]) => { let mut v = g.events[*id].clone(); v["responseStatus"] = json!({ "response": match *verb { "accept" => "accepted", "decline" => "declined", _ => "tentativelyAccepted" } }); if q.json()["sendResponse"] == true { g.mails.push(format!("{verb} to the organizer")) } if *verb == "decline" { g.events.remove(*id); } else { g.put(id, v); } res(202, "") }
        x => panic!("{x:?}"),
    }
}
fn with_ms(g: Ms) -> (Web, Arc<Mutex<Ms>>, Ugot, i64) {
    let g = Arc::new(Mutex::new(Ms { scope: format!("openid email profile {CALS}"), user: "me@test.dev".into(), ..g }));
    let w = { let g = g.clone(); Web::start(move |q| graph(&g, q)) };
    let mut s = Services { system: System(None), graph_calendar: w.url("/me/"), ..Services::default() };
    (s.microsoft.auth_url, s.microsoft.token_url) = (w.url("/auth"), w.url("/token"));
    let u = ugot(s);
    let e = |port| Endpoint::new("127.0.0.1", port, Security::Tls);
    let a = u.store.save_account(NewAccount { email: "me@test.dev".into(), name: String::new(), provider: Provider::Microsoft, auth: AuthKind::OAuth, settings: ServerSettings::imap(e(1), e(1), "me@test.dev") }).unwrap();
    (w, g, u, a.id)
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
      let mut v = mev("Teams", t + 2 * H); v["isOnlineMeeting"] = true.into(); v["onlineMeeting"] = json!({ "joinUrl": "https://teams.microsoft.com/l/x" }); g.put("teams", v); }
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
    meeting(&m, t);
    let u = with_mac(&m);
    let s = block_on(u.engine.add_system_calendars()).unwrap();
    let o = u.find("Meeting");
    assert!(u.store.gone_for_good(o.event_id, o.original_start, Scope::All).unwrap());
    // On its way there it can still be kept, with everybody.
    let undo = u.store.remove_event_and_tell(o.event_id, o.original_start, Scope::All).unwrap();
    u.store.undo_event(undo).unwrap();
    u.refresh(&s);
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
