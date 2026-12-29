//! Services about flights, all of them made up on this computer.
use futures_executor::block_on;
use serde_json::{json, Value};
use std::{collections::HashMap, io::{BufRead, BufReader, Write}, net::TcpListener, sync::{Arc, Mutex}};
use ugot_core::{calendar::{flights::*, zones}, *};
use ugot_mail::{flights::FlightService, Config, Engine, Error, Services};

const MIN: i64 = 60_000;
const H: i64 = 60 * MIN;

type Answer = Arc<Mutex<(u16, String)>>;
struct Server { url: String, seen: Arc<Mutex<Vec<String>>>, says: Answer }
/// Gives the same answer until it is changed, and keeps what it was asked.
fn server(status: u16, body: impl ToString) -> Server {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let (url, seen, says) = (format!("http://127.0.0.1:{}", l.local_addr().unwrap().port()), Arc::<Mutex<Vec<String>>>::default(), Arc::new(Mutex::new((status, body.to_string()))));
    let (log, answer) = (seen.clone(), says.clone());
    std::thread::spawn(move || for c in l.incoming() {
        let Ok(mut c) = c else { return };
        let mut r = BufReader::new(c.try_clone().unwrap());
        let mut all = String::new();
        loop { let mut l = String::new(); if r.read_line(&mut l).unwrap_or(0) == 0 || l == "\r\n" { break } all.push_str(&l) }
        log.lock().unwrap().push(all);
        let (status, body) = answer.lock().unwrap().clone();
        let _ = write!(c, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nLocation: http://127.0.0.1:1/\r\nConnection: close\r\n\r\n{body}", body.len());
    });
    Server { url, seen, says }
}
impl Server {
    fn asked(&self) -> Vec<String> { self.seen.lock().unwrap().clone() }
    fn now(&self, status: u16, body: impl ToString) { *self.says.lock().unwrap() = (status, body.to_string()) }
}

struct Ugot { engine: Engine, store: Store, secrets: Arc<MemorySecrets> }
impl Drop for Ugot { fn drop(&mut self) { self.engine.shutdown() } }
fn ugot(at: &[(&'static str, &Server)]) -> Ugot {
    let (store, secrets) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()));
    let flight_data = at.iter().map(|(id, s)| (*id, s.url.clone())).collect::<HashMap<_, _>>();
    Ugot { engine: Engine::start_with(store.clone(), secrets.clone(), Config::default(), Services { flight_data, ..Services::default() }).unwrap(), store, secrets }
}
impl Ugot {
    fn add(&self, from: &str, to: &str, departs: i64) -> i64 {
        let departs = departs / MIN * MIN;
        let f = Flight { number: "LH506".into(), from: Stop::new(from), to: Stop::new(to), departs, arrives: departs + 90 * MIN, boards: None, code: "EXMPL1".into(), travellers: vec!["Ann Example".into()], seat: String::new(), desk: String::new(), belt: String::new(), logo: Default::default() };
        self.store.add_flight(self.store.calendars().unwrap()[0].id, &f, &Choices::default(), None).unwrap().0
    }
    fn service(&self, id: &str) -> FlightService { self.engine.flight_services().into_iter().find(|s| s.id == id).unwrap() }
    fn trip(&self, id: i64) -> Trip { self.store.trip(id).unwrap().unwrap() }
}
fn utc(ms: i64) -> String { let s = ms / 1000; let (y, m, d) = zones::date(s.div_euclid(86_400)); let t = s.rem_euclid(86_400); format!("{y}-{m:02}-{d:02} {:02}:{:02}Z", t / 3600, t / 60 % 60) }
/// As its public description has it.
fn answer(from: &str, to: &str, departs: i64, late: i64, status: &str) -> Value {
    let time = |t: i64| json!({ "utc": utc(t), "local": "not read" });
    json!({ "departure": { "airport": { "iata": from, "name": "A" }, "scheduledTime": time(departs), "revisedTime": time(departs + late), "terminal": "1", "checkInDesk": "410-420", "gate": "A12", "quality": ["Basic", "Live"] },
        "arrival": { "airport": { "iata": to, "name": "B" }, "scheduledTime": time(departs + 90 * MIN), "predictedTime": time(departs + 90 * MIN + late), "baggageBelt": "7", "quality": ["Basic"] },
        "lastUpdatedUtc": utc(departs), "number": "LH 506", "status": status, "codeshareStatus": "IsOperator", "isCargo": false, "airline": { "name": "Example", "iata": "LH" } })
}
const RAPID: &str = "aerodatabox-rapidapi";

#[test]
fn nothing_leaves_before_it_is_turned_on() {
    let (s, faa) = (server(200, "[]"), server(200, "x"));
    let u = ugot(&[(RAPID, &s), ("faa", &faa)]);
    u.add("JFK", "BOS", now_ms() + 100 * MIN);
    block_on(u.engine.look_after_flights()).unwrap();
    assert!(matches!(block_on(u.engine.look_up_flight("LH 506", 20_000)), Err(Error::Invalid(_))));
    assert!(block_on(u.engine.airport_busy("JFK")).unwrap().is_empty());
    assert!(s.asked().is_empty() && faa.asked().is_empty());
    assert!(u.engine.flight_services().iter().all(|s| !s.on && !s.has_key && !s.host.is_empty()));
    assert!(u.engine.set_flight_service(RAPID, true, None).is_err(), "it needs a key");
    assert!(u.engine.set_flight_service(RAPID, true, Some("two words")).is_err() && u.engine.set_flight_service("x", true, None).is_err());
}

#[test]
fn a_flight_is_looked_up_with_only_its_number_and_day() {
    let departs = now_ms() / MIN * MIN + 30 * 24 * H;
    let s = server(200, json!([answer("FRA", "GRU", departs, 0, "Expected"), { "departure": {}, "arrival": [] }, 5]));
    let u = ugot(&[(RAPID, &s)]);
    u.engine.set_flight_service(RAPID, true, Some(" made-up-key ")).unwrap();
    assert!(u.service(RAPID).on && u.service(RAPID).has_key && !u.service("aerodatabox").on);
    assert!(!format!("{:?}", u.store.setting::<Value>("flight_services").unwrap()).contains("made-up"), "the key is not in the database");
    let day = departs / (24 * H);
    let found = block_on(u.engine.look_up_flight("lh 0506", day)).unwrap();
    assert_eq!(found.len(), 1);
    let f = &found[0].flight;
    assert_eq!((f.from.code.as_str(), f.from.terminal.as_str(), f.desk.as_str(), f.departs, f.minutes()), ("FRA", "1", "410-420", departs, 90));
    let a = s.asked().remove(0);
    let (y, m, d) = zones::date(day);
    assert!(a.starts_with(&format!("GET /flights/number/LH506/{y}-{m:02}-{d:02}?dateLocalRole=Departure")) && a.contains("withFlightPlan=false") && a.to_lowercase().contains("x-rapidapi-key: made-up-key\r\n"), "{a}");
    assert!(!a.contains("EXMPL1") && !a.contains("Ann") && !a.to_lowercase().contains("referer") && !a.to_lowercase().contains("ugot"), "{a}");

    // What is here is found without a question to anybody.
    let said = Sketch { number: "LH506".into(), day: Some(day), ..Sketch::default() };
    assert_eq!(block_on(u.engine.find_flight(said.clone(), None)).unwrap(), Finding::Nothing);
    u.add("FRA", "GRU", departs + 7 * 24 * H);
    assert!(matches!(block_on(u.engine.find_flight(said, None)).unwrap(), Finding::Like(_)) && s.asked().len() == 1 && u.engine.flight_service() == Some("AeroDataBox"));

    s.now(204, "");
    assert!(block_on(u.engine.look_up_flight("LH506", day)).unwrap().is_empty());
    s.now(401, "secret words of the server");
    let e = block_on(u.engine.look_up_flight("LH506", day)).unwrap_err();
    assert!(matches!(&e, Error::SignIn(t) if t == "AeroDataBox does not accept this key"), "{e:?}");
    assert_eq!(u.service(RAPID).trouble.as_deref(), Some("AeroDataBox does not accept this key"));
    s.now(429, "");
    assert!(matches!(block_on(u.engine.look_up_flight("LH506", day)), Err(Error::Busy(_))));
    // A key is not carried to where an answer points.
    s.now(302, "");
    assert!(matches!(block_on(u.engine.look_up_flight("LH506", day)), Err(Error::Server(_))));
    for bad in ["{}", "<html>", "", &"[".repeat(200_000)] { s.now(200, bad); assert!(matches!(block_on(u.engine.look_up_flight("LH506", day)), Err(Error::Server(_))), "{}", &bad[..bad.len().min(9)]) }
    s.now(200, "[]");
    block_on(u.engine.look_up_flight("LH506", day)).unwrap();
    assert!(u.service(RAPID).trouble.is_none());

    // Enough is enough.
    let mut n = s.asked().len();
    while block_on(u.engine.look_up_flight("LH506", day)).is_ok() { n += 1; assert!(n < 100) }
    assert_eq!((n, s.asked().len()), (40, 40));

    u.engine.set_flight_service(RAPID, false, Some("")).unwrap();
    assert!(!u.service(RAPID).on && u.secrets.get("flight-service-aerodatabox-rapidapi").unwrap().is_none());
}

/// The names under which 0.1.8 kept a key and what is on. Users have them.
#[test]
fn what_was_saved_by_0_1_8_goes_on_working() {
    let departs = now_ms() / MIN * MIN + 30 * 24 * H;
    for (id, seller) in [("aerodatabox-rapidapi", "RapidAPI"), ("aerodatabox-market", "API.Market"), ("aerodatabox", "AeroDataBox")] {
        let s = server(200, json!([answer("FRA", "GRU", departs, 0, "Expected")]));
        let u = ugot(&[(id, &s)]);
        u.secrets.set(&format!("flight-service-{id}"), "made-up-key").unwrap();
        u.store.set_setting("flight_services", &json!({ "flights": id, "airports": [], "trouble": { id: "AeroDataBox (RapidAPI) cannot be reached just now" } })).unwrap();
        let k = u.service(id);
        assert!(k.on && k.has_key && (k.name, k.seller) == ("AeroDataBox", seller) && u.engine.flight_services().iter().filter(|s| s.on).count() == 1);
        assert_eq!(block_on(u.engine.look_up_flight("LH506", departs / (24 * H))).unwrap().len(), 1);
        assert!(s.asked()[0].contains(": made-up-key\r\n") && u.service(id).trouble.is_none());
        // Another seller takes over with a key of its own, and this one is kept.
        let other = if id == "aerodatabox" { "aerodatabox-market" } else { "aerodatabox" };
        assert!(u.engine.set_flight_service(other, true, None).is_err() && u.service(id).on);
        u.engine.set_flight_service(other, true, Some("made-up-key-2")).unwrap();
        assert!(!u.service(id).on && u.service(id).has_key && u.service(other).on);
    }
}

#[test]
fn news_comes_by_itself_and_seldom() {
    let departs = now_ms() / MIN * MIN + 100 * MIN;
    let s = server(200, json!([answer("MUC", "FRA", departs - 3 * H, 0, "Arrived"), answer("FRA", "BER", departs, 40 * MIN, "Delayed")]));
    let u = ugot(&[("aerodatabox", &s)]);
    u.engine.set_flight_service("aerodatabox", true, Some("made-up-key")).unwrap();
    let id = u.add("FRA", "BER", departs);
    u.add("MUC", "BER", departs + 90 * 24 * H);
    let mut events = u.store.subscribe();
    for _ in 0..3 { block_on(u.engine.look_after_flights()).unwrap(); }
    assert_eq!(s.asked().len(), 1, "once, and only for the one that is near");
    let t = u.trip(id);
    assert_eq!((t.live.as_ref().unwrap().seen.status, t.flight.from.gate.as_str(), t.flight.belt.as_str(), t.news.len(), t.flight.code.as_str()), (Status::Delayed, "A12", "7", 2, "EXMPL1"));
    let told: Vec<Event> = std::iter::from_fn(|| events.try_recv().ok()).filter(|e| matches!(e, Event::Alert { .. })).collect();
    assert!(matches!(&told[..], [Event::Alert { title, text, .. }] if title.starts_with("LH 506") && text.contains("Gate A12.")), "{told:?}");
    assert_eq!(t.times.0, departs, "the calendar waits for the user");
    u.store.take_news(id).unwrap();
    assert_eq!(u.trip(id).times, (departs + 40 * MIN, departs + 130 * MIN));
    // By hand as often as the limit allows.
    s.now(200, json!([answer("FRA", "BER", departs, 0, "Canceled")]));
    block_on(u.engine.refresh_flight(id)).unwrap();
    assert_eq!(u.trip(id).news, ["LH 506 is cancelled, says AeroDataBox."]);
    let mut n = 2;
    while block_on(u.engine.refresh_flight(id)).is_ok() { n += 1; assert!(n < 50) }
    assert_eq!((n, s.asked().len()), (12, 12));
}

#[test]
fn how_busy_an_airport_is() {
    let xml = r#"<AIRPORT_STATUS_INFORMATION><Update_Time>x</Update_Time><Delay_type><Ground_Delay_List><Ground_Delay><ARPT>SFO</ARPT><Reason>wind</Reason><Avg>1 hour</Avg><Max>3 hours and 18 minutes</Max></Ground_Delay></Ground_Delay_List></Delay_type>
        <Delay_type><Arrival_Departure_Delay_List><Delay><ARPT>SFO</ARPT><Reason>WX:Wind</Reason><Arrival_Departure Type="Departure"><Min>16 minutes</Min><Max>30 minutes</Max></Arrival_Departure></Delay></Arrival_Departure_Delay_List></Delay_type>
        <Delay_type><Airport_Closure_List><Airport><ARPT>SFO</ARPT><Reason>!SFO AD AP CLSD TO NON SKED TRANSIENT GA ACFT</Reason><Reopen>May 28</Reopen></Airport><Airport><ARPT>LAX</ARPT><Reason>!LAX AD AP CLSD</Reason><Reopen>May 28 at 16:00 UTC.</Reopen></Airport></Airport_Closure_List></Delay_type></AIRPORT_STATUS_INFORMATION>"#;
    let queues = json!([{ "Id": 1, "QueueName": "Terminal 5", "CurrentTime": utc(now_ms()).replace(' ', "T").replace('Z', ":00Z"), "CurrentProjectedWaitTime": 44, "IsFastTrack": false, "Terminal": "5", "Overflow": false }, { "queueName": "Fast", "currentProjectedWaitTime": 3, "isFastTrack": true, "terminal": "5" }, { "queueName": "Full", "currentProjectedWaitTime": 90, "overflow": true }, 7]);
    let (faa, swe) = (server(200, xml), server(200, queues));
    let u = ugot(&[("faa", &faa), ("swedavia", &swe)]);
    u.engine.set_flight_service("faa", true, None).unwrap();
    u.engine.set_flight_service("swedavia", true, Some("made-up-key")).unwrap();
    let sfo = block_on(u.engine.airport_busy("SFO")).unwrap();
    assert_eq!(sfo[0].notes, ["Departures to this airport wait, up to 3 hours and 18 minutes (wind)", "Departures are late, up to 30 minutes (WX:Wind)"]);
    assert_eq!(block_on(u.engine.airport_busy("LAX")).unwrap()[0].notes, ["The airport is closed. It opens again: May 28 at 16:00 UTC."]);
    assert!(!faa.asked().concat().contains("SFO"), "it is not told which airport");
    assert!(block_on(u.engine.airport_busy("FRA")).unwrap().is_empty() && block_on(u.engine.airport_busy("???")).unwrap().is_empty() && swe.asked().is_empty());

    let id = u.add("ARN", "FRA", now_ms() + 200 * MIN);
    let before = u.trip(id).plan.recommended;
    for _ in 0..2 { block_on(u.engine.look_after_flights()).unwrap(); }
    assert!(swe.asked().len() == 1 && swe.asked()[0].starts_with("GET /ARN ") && swe.asked()[0].contains("made-up-key"));
    let t = u.trip(id);
    assert!(t.busy.as_ref().is_some_and(|b| b.queues.len() == 2) && (10 * MIN..=15 * MIN).contains(&(before - t.plan.recommended)) && t.there == Some(before), "{:?}", t.plan);
    assert!(t.plan.reasons.iter().any(|r| r.text.starts_with("Security: Swedavia measured 44 min at")));
    for bad in ["", "<a/>", "<!DOCTYPE x [<!ENTITY a \"aa\">]><AIRPORT_STATUS_INFORMATION>&a;</AIRPORT_STATUS_INFORMATION>", &"<a>".repeat(100_000)] { faa.now(200, bad); assert!(block_on(u.engine.airport_busy("SFO")).is_err()) }
}
