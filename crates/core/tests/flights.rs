//! Flights from the mail to the calendar and back out of it. All of them are made up.
use ugot_core::{calendar::{flights::{typed, *}, *}, *};

const MIN: i64 = 60_000;
const H: i64 = 60 * MIN;
const D: i64 = 24 * H;
/// Thursday, 14 January 2027, midnight UTC.
const DAY: i64 = 20_832 * D;

struct World { s: Store, a: i64, k: i64, n: std::cell::Cell<i64> }
fn world() -> World {
    let s = Store::open_in_memory().unwrap();
    let e = Endpoint::new("h", 1, Security::Tls);
    let a = s.save_account(NewAccount { email: "me@test.dev".into(), name: "Me".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e, "me") }).unwrap().id;
    s.add_folder(a, "INBOX", Role::Inbox).unwrap();
    let k = s.calendars().unwrap()[0].id;
    World { s, a, k, n: 0.into() }
}
impl World {
    fn gets(&self, from: &str, html: &str, text: &str) -> i64 {
        self.n.set(self.n.get() + 1);
        let n = self.n.get();
        self.s.ingest(&IncomingMessage { account_id: self.a, folder_id: self.s.folders(self.a).unwrap()[0].id, uid: n as u32, role: Role::Inbox, seen: true, flagged: false, message_id: format!("<{n}@x>"), references: vec![], subject: "Your booking".into(), from: Address::new("", from), reply_to: vec![], to: vec![], cc: vec![], bcc: vec![],
            date: DAY - 9 * D + n * H, text: text.into(), html: html.into(), attachments: vec![], category: None, unsubscribe: None, list_id: false, bulk: false, extra: Extra::default() }).unwrap().unwrap()
    }
    fn see(&self) -> Vec<(String, i64, i64)> { self.s.occurrences(DAY - 30 * D, DAY + 30 * D).unwrap().into_iter().map(|o| (o.event.title, (o.event.start - DAY) / MIN, (o.event.end - DAY) / MIN)).collect() }
    fn event(&self, t: &Trip, p: Part) -> Occurrence { let id = t.events.iter().find(|e| e.0 == p).unwrap().1; self.s.occurrences(DAY - 30 * D, DAY + 30 * D).unwrap().into_iter().find(|o| o.event_id == id).unwrap() }
    fn put(&self, o: &Occurrence, d: EventDraft) -> EventUndo { self.s.change_event(o.event_id, o.original_start, Scope::All, &d).unwrap() }
    fn trip(&self) -> Trip { let t = self.s.trips(0, i64::MAX).unwrap(); assert_eq!(t.len(), 1); t.into_iter().next().unwrap() }
}
fn flight(text: &str) -> Flight { typed::read(text, DAY - D + 12 * H).unwrap().flight().unwrap() }
fn choices() -> Choices { Choices { travel: Some(45), ..Choices::default() } }
/// 09:00 to 10:10 in Germany, so an hour less in UTC.
const HOP: &str = "LH 100 14 jan FRA-BER 9:00 10:10";

fn leg(n: &str, from: &str, to: &str, a: &str, b: &str) -> String { format!(r#"{{"@type":"Flight","flightNumber":"{n}","airline":{{"iataCode":"LH"}},"departureAirport":{{"iataCode":"{from}"}},"departureTime":"{a}","arrivalAirport":{{"iataCode":"{to}"}},"arrivalTime":"{b}"}}"#) }
fn html(all: &[(&str, String)]) -> String { let r: Vec<String> = all.iter().map(|(s, f)| format!(r#"{{"@context":"http://schema.org","@type":"FlightReservation","reservationNumber":"EXMPL1","reservationStatus":"http://schema.org/{s}","underName":{{"name":"Ann Example"}},"reservationFor":{f}}}"#)).collect(); format!("<script type=\"application/ld+json\">[{}]</script><p>Hello", r.join(",")) }

#[test]
fn a_trip_hangs_together() {
    let w = world();
    let (id, undo) = w.s.add_flight(w.k, &flight(HOP), &choices(), None).unwrap();
    let whole = w.see();
    assert_eq!(whole, [("Leave for the airport: Frankfurt am Main".to_string(), 320, 365), ("At the airport: Frankfurt am Main".into(), 365, 480), ("LH 100 Frankfurt am Main → Berlin".into(), 480, 550), ("Luggage and way out: Berlin".into(), 550, 585)]);
    let t = w.trip();
    assert_eq!((t.id, t.there, t.events.len()), (id, Some(DAY + 365 * MIN), 4));
    let be = w.event(&t, Part::Be).event;
    assert!(be.notes.starts_with("Recommended, not a promise.") && be.notes.contains("because you have not said") && be.zone == "Europe/Berlin", "{}", be.notes);

    // The flight is moved by two hours, and everything goes with it. One undo takes all of it back.
    let fly = w.event(&t, Part::Fly);
    let u = w.put(&fly, EventDraft { start: fly.event.start + 2 * H, end: fly.event.end + 2 * H, ..fly.event.clone() });
    assert_eq!(w.see(), whole.iter().map(|e| (e.0.clone(), e.1 + 120, e.2 + 120)).collect::<Vec<_>>());
    assert_eq!(w.trip().flight.departs, DAY + 10 * H);
    w.s.undo_event(u).unwrap();
    assert!(w.see() == whole && w.trip() == t);

    // What the user drags is what the user chose.
    let b = w.event(&t, Part::Be);
    w.put(&b, EventDraft { start: b.event.start - 30 * MIN, title: "Coffee first".into(), ..b.event.clone() });
    assert_eq!(w.see()[..2], [("Leave for the airport: Frankfurt am Main".to_string(), 290, 335), ("Coffee first".into(), 335, 480)]);
    assert_eq!((w.trip().choices.there, w.trip().plan.recommended), (Some(145), t.plan.recommended));

    // Hand luggage only: one click changes both ends, and the user's own title stays.
    let t = w.trip();
    let u = w.s.change_flight(id, &t.flight, &Choices { luggage: Luggage::HandOnly, online: Some(true), there: None, ..t.choices.clone() }).unwrap();
    assert_eq!(w.see()[1..], [("Coffee first".to_string(), 385, 480), ("LH 100 Frankfurt am Main → Berlin".into(), 480, 550), ("Way out: Berlin".into(), 550, 565)]);
    w.s.undo_event(u).unwrap();

    // One part is taken out, and does not come back.
    let go = w.event(&w.trip(), Part::Go);
    w.s.remove_event(go.event_id, go.original_start, Scope::All).unwrap();
    let t = w.trip();
    assert!(w.see().len() == 3 && !t.choices.go);
    w.s.change_flight(id, &Flight { departs: t.flight.departs + H, arrives: t.flight.arrives + H, ..t.flight.clone() }, &t.choices).unwrap();
    assert_eq!(w.see().len(), 3);

    // The flight is deleted, so nobody has to be at the airport.
    let fly = w.event(&w.trip(), Part::Fly);
    let u = w.s.remove_event(fly.event_id, fly.original_start, Scope::All).unwrap();
    assert!(w.see().is_empty() && w.s.trips(0, i64::MAX).unwrap().is_empty() && w.s.trip(id).unwrap().is_none());
    w.s.undo_event(u).unwrap();
    assert!(w.see().len() == 3 && w.trip().id == id);
    w.s.remove_flight(id).unwrap();
    assert!(w.see().is_empty());
    drop(undo);

    let (_, u) = w.s.add_flight(w.k, &flight(HOP), &choices(), None).unwrap();
    w.s.undo_event(u).unwrap();
    assert!(w.see().is_empty() && w.s.trips(0, i64::MAX).unwrap().is_empty());
}

#[test]
fn into_another_calendar_and_out_of_reach() {
    let w = world();
    let (id, _) = w.s.add_flight(w.k, &flight(HOP), &choices(), None).unwrap();
    let whole = w.see();
    let other = w.s.add_calendar("Work").unwrap();
    let t = w.trip();
    let fly = w.event(&t, Part::Fly);
    let u = w.put(&fly, EventDraft { calendar_id: other, ..fly.event.clone() });
    let all = w.s.occurrences(DAY, DAY + D).unwrap();
    assert!(all.len() == 4 && all.iter().all(|o| o.event.calendar_id == other) && w.see() == whole && w.trip().calendar_id == other && w.trip().id == id, "{all:?}");
    assert!(w.s.trip_of(all[0].event_id).unwrap().is_some());
    w.s.undo_event(u).unwrap();
    assert!(w.see() == whole && w.trip() == t);
    // Dragged to another week, it is a usual event from then on.
    let b = w.event(&t, Part::Be);
    w.put(&b, EventDraft { start: b.event.start - 7 * D, end: b.event.end - 7 * D, ..b.event.clone() });
    assert!(w.trip().events.len() == 3 && !w.trip().choices.be && w.s.trip_of(b.event_id).unwrap().is_none() && w.see().len() == 4);
    assert!(w.s.add_flight(999, &flight(HOP), &choices(), None).is_err() && w.s.remove_flight(999).is_err() && w.see().len() == 4);
}

#[test]
fn a_mail_is_only_an_offer() {
    let w = world();
    let (out, back) = (leg("506", "FRA", "GRU", "2027-01-14T22:05:00+01:00", "2027-01-15T05:50:00-03:00"), leg("507", "GRU", "FRA", "2027-01-20T18:10:00-03:00", "2027-01-21T09:35:00+01:00"));
    let m = w.gets("booking@mail.lufthansa.example", &html(&[("Confirmed", out.clone()), ("Confirmed", back.clone())]), "Economy Light: hand baggage only");
    let states = |m: i64| w.s.flights_in(m).unwrap().iter().map(|o| o.state).collect::<Vec<_>>();
    use OfferState::*;
    let o = w.s.flights_in(m).unwrap();
    assert!(states(m) == [New, New] && w.see().is_empty(), "looking changes nothing");
    assert_eq!(o[0].luggage.as_ref().map(|h| (h.luggage, h.line.as_str())), Some((Luggage::HandOnly, "Economy Light: hand baggage only")));
    assert_eq!(w.s.flight_offers(DAY).unwrap().len(), 2);
    assert_eq!(w.s.flight_choices(&o[0].flight.flight().unwrap(), &[]).unwrap().luggage, Luggage::NotSaid, "a hint is no choice");
    let u = w.s.take_flight(m, 0, w.k, &choices()).unwrap();
    assert!(states(m) == [Known, New] && w.s.flight_offers(DAY).unwrap().len() == 1);
    let t = w.trip();
    assert_eq!((t.flight.code.as_str(), &t.flight.travellers[..]), ("EXMPL1", &["Ann Example".to_string()][..]));
    // Who has the code can change the booking, so it is in no event.
    assert!(w.s.occurrences(DAY, DAY + 9 * D).unwrap().iter().all(|o| !format!("{o:?}").contains("EXMPL1")));

    // Moved to the next day, and from somebody else.
    let later = leg("506", "FRA", "GRU", "2027-01-15T22:35:00+01:00", "2027-01-16T06:20:00-03:00");
    let c = w.gets("news@lufthansa.example", &html(&[("Confirmed", later.clone())]), "");
    let e = w.gets("eve@evil.example", &html(&[("ReservationCancelled", out.clone())]), "");
    assert!(states(c) == [Changed] && !w.s.flights_in(c).unwrap()[0].other_sender);
    assert!(states(e) == [Cancelled] && w.s.flights_in(e).unwrap()[0].other_sender && w.see().len() == 4);
    w.s.take_flight(c, 0, w.k, &Choices::default()).unwrap();
    assert_eq!((w.trip().id, w.trip().flight.leaves_at(), w.trip().choices.travel), (t.id, (20_833, 22 * 60 + 35), Some(45)));
    assert_eq!((states(c), states(m)), (vec![Known], vec![Old, New]));
    assert!(w.s.take_flight(m, 0, w.k, &choices()).is_err() && w.s.take_flight(m, 7, w.k, &choices()).is_err());

    let x = w.gets("news@lufthansa.example", &html(&[("ReservationCancelled", later)]), "");
    w.s.take_flight(x, 0, w.k, &choices()).unwrap();
    assert!(w.see().is_empty() && states(x) == [Gone]);
    w.s.decline_flights(m).unwrap();
    assert!(w.s.flight_offers(DAY).unwrap().iter().all(|o| o.message_id != m) && states(m).len() == 2);
    drop(u);

    // Mail from before is only read when asked, and nothing twice.
    assert_eq!(w.s.look_for_flights(0).unwrap(), 0);
    assert!(w.s.flights_in(w.gets("a@b.example", "<p>FlightReservation</p>", "")).unwrap().is_empty());
}

#[test]
fn a_number_is_filled_in_from_what_is_here() {
    let w = world();
    let day = DAY / D;
    let said = |day: Option<i64>| Sketch { number: "LH506".into(), day, ..Sketch::default() };
    let find = |s: &Sketch| w.s.find_flight(s, None, DAY - D).unwrap();
    assert_eq!(find(&said(Some(day))), Finding::Nothing);
    // Named, but not so that it can be read. Another number is not it, and neither is a time.
    w.gets("friend@x.example", "", "I land with LH 5061 at 5:06");
    assert_eq!(find(&said(Some(day))), Finding::Nothing);
    w.gets("friend@x.example", "", "I am on LH 506, see you there");
    assert!(matches!(find(&said(Some(day))), Finding::Named { from, .. } if from == "friend@x.example"));

    let out = |s: &str, d: &str, e: &str| (s.to_string(), leg("506", "FRA", "GRU", &format!("2027-01-{d}T22:05:00+01:00"), &format!("2027-01-{e}T05:50:00-03:00")));
    let send = |(s, l): (String, String)| w.gets("booking@air.example", &html(&[(&s, l)]), "Economy Light: hand baggage only");
    let m = send(out("Confirmed", "14", "15"));
    let Finding::Sure(all) = find(&said(Some(day))) else { panic!() };
    assert_eq!((all.len(), all[0].flight.leaves, all[0].flight.code.as_str()), (1, Some(1325), "EXMPL1"));
    assert!(matches!(&all[0].whence, Whence::Mail { message, from, hint: Some(h), .. } if *message == m && from == "booking@air.example" && h.luggage == Luggage::HandOnly));
    assert!(matches!(find(&said(None)), Finding::Sure(a) if a[0].flight.day == Some(day)), "without a day it is the one to come");
    assert_eq!(w.s.find_flight(&said(None), None, DAY + 5 * D).unwrap(), Finding::NoDay, "and not one that is over");
    assert!(matches!(find(&Sketch { from: Stop::new("MUC"), ..said(Some(day)) }), Finding::Elsewhere(_)), "what was typed is not doubted");
    // On another day it is no more than a proposal.
    let Finding::Like(k) = find(&said(Some(day + 7))) else { panic!() };
    assert_eq!(k.flight.day, Some(day));
    let p = k.flight.on(day + 7).under(&said(Some(day + 7))).flight().unwrap();
    assert_eq!((p.departs - DAY, p.minutes(), p.code.as_str()), (7 * D + 21 * H + 5 * MIN, 11 * 60 + 45, ""));

    // Moved by an hour: the later mail counts. Called off: then there is nothing to fill in.
    send(("Confirmed".into(), leg("506", "FRA", "GRU", "2027-01-14T23:05:00+01:00", "2027-01-15T06:50:00-03:00")));
    assert!(matches!(find(&said(Some(day))), Finding::Sure(a) if a.len() == 1 && a[0].flight.leaves == Some(1385)));
    send(out("ReservationCancelled", "14", "15"));
    assert!(matches!(find(&said(Some(day))), Finding::Off(_)) && !matches!(find(&said(None)), Finding::Sure(_)));

    // In the calendar, on that day and on others. The one that is being changed does not count.
    let (id, _) = w.s.add_flight(w.k, &flight("LH 506 14 jan FRA-GRU 21:55 5:40"), &choices(), None).unwrap();
    assert_eq!(find(&said(Some(day))), Finding::Here);
    assert!(matches!(w.s.find_flight(&said(Some(day)), Some(id), DAY).unwrap(), Finding::Off(_)));
    assert!(matches!(find(&said(Some(day + 1))), Finding::Like(k) if k.whence == Whence::Calendar && k.flight.leaves == Some(1315)));
    assert_eq!(w.trip().id, id, "looking changes nothing");
}

#[test]
fn a_changed_connection_in_one_mail() {
    let w = world();
    let (a, b) = (leg("100", "MUC", "FRA", "2027-01-14T18:00:00+01:00", "2027-01-14T19:00:00+01:00"), leg("506", "FRA", "GRU", "2027-01-14T19:40:00+01:00", "2027-01-15T04:25:00-03:00"));
    let m = w.gets("x@air.example", &html(&[("Confirmed", a), ("Confirmed", b.clone())]), "");
    let all: Vec<Flight> = w.s.flights_in(m).unwrap().iter().map(|o| o.flight.flight().unwrap()).collect();
    for (n, f) in all.iter().enumerate() { w.s.take_flight(m, n, w.k, &w.s.flight_choices(f, &all).unwrap()).unwrap(); }
    // Between the two nobody goes to the airport or out of it.
    assert_eq!(w.see().iter().map(|e| e.0.split(':').next().unwrap().to_string()).collect::<Vec<_>>(), ["At the airport", "LH 100 Munich → Frankfurt am Main", "LH 506 Frankfurt am Main → São Paulo", "Luggage and way out"]);
    let c = w.s.connections(0, i64::MAX).unwrap();
    assert!(c.len() == 1 && c[0].2.minutes == 40 && c[0].2.short, "{c:?}");
    // The first is replaced by an earlier one with another number, and the mail names the old one too.
    let new = leg("98", "MUC", "FRA", "2027-01-14T16:00:00+01:00", "2027-01-14T17:00:00+01:00");
    let n = w.gets("x@air.example", &html(&[("Confirmed", new), ("Confirmed", b)]), "");
    assert_eq!(w.s.flights_in(n).unwrap().iter().map(|o| o.state).collect::<Vec<_>>(), [OfferState::Changed, OfferState::Known]);
    w.s.take_flight(n, 0, w.k, &Choices::default()).unwrap();
    assert!(!w.s.connections(0, i64::MAX).unwrap()[0].2.short && w.see().len() == 4);
}

#[test]
fn news_of_a_service() {
    let w = world();
    let (id, _) = w.s.add_flight(w.k, &flight(HOP), &choices(), None).unwrap();
    let before = w.see();
    let f = Flight { from: Stop { terminal: "1".into(), gate: "A12".into(), ..Stop::new("FRA") }, ..w.trip().flight };
    let late = Seen { departs: Some(f.departs + 40 * MIN), arrives: Some(f.arrives + 35 * MIN), status: Status::Delayed, flight: f.clone() };
    assert_eq!(w.s.seen_flight(id, "Made-up", &late, DAY).unwrap().unwrap(), "Leaves at 09:40 instead of 09:00. Lands at 10:45 instead of 10:10. Gate A12.");
    assert_eq!(w.s.seen_flight(id, "Made-up", &late, DAY).unwrap(), None, "said once");
    assert!(w.see() == before && w.trip().news.len() == 2, "only shown");
    let u = w.s.take_news(id).unwrap();
    // One is still at the airport as planned: a delay can be taken back.
    let now = w.see();
    assert_eq!((now[1].1, now[1].2, now[2].1, now[2].2, now[3].1), (365, 520, 520, 585, 585));
    assert!(w.trip().news.is_empty() && w.trip().flight.departs == f.departs && w.trip().times.0 == f.departs + 40 * MIN);
    w.s.undo_event(u).unwrap();
    assert!(w.see() == before && w.trip().live.is_some());
    assert_eq!(w.s.seen_flight(id, "Made-up", &Seen { status: Status::Cancelled, ..late }, DAY).unwrap().unwrap(), "LH 100 is cancelled, says Made-up.");
    assert!(w.s.take_news(id).is_err() && w.see() == before);
    assert_eq!(w.s.seen_flight(999, "x", &Seen { flight: f, status: Status::Unknown, departs: None, arrives: None }, 0).unwrap(), None);
}

#[test]
fn usual_choices() {
    let w = world();
    assert_eq!(w.s.usual_choices(), Choices::default());
    w.s.set_usual_choices(&Choices { luggage: Luggage::HandOnly, travel: Some(30), there: Some(10), closes: Some(40), margin: 9_999, ..Choices::default() }).unwrap();
    let c = w.s.flight_choices(&flight(HOP), &[]).unwrap();
    assert_eq!((c.luggage, c.travel, c.there, c.closes, c.margin), (Luggage::HandOnly, Some(30), None, None, 600));
}
/// What is shown of it is made up, and all of it is there.
#[test]
fn the_demo_has_a_trip_and_a_booking() {
    let w = world();
    w.s.add_folder(w.a, "Sent", Role::Sent).unwrap();
    for n in 0..8 { w.gets("a@b.example", "<p>Hello</p>", &format!("Hello {n}")); }
    calendar::demo::fill(&w.s, true).unwrap();
    let trips = w.s.trips(0, i64::MAX).unwrap();
    assert_eq!((trips.len(), trips[0].news.len() > 0, trips[1].choices.be), (2, true, false));
    let c = w.s.connections(0, i64::MAX).unwrap();
    assert!(c.len() == 1 && c[0].2.short && c[0].2.together);
    let o = w.s.flight_offers(now_ms()).unwrap();
    assert!(o.len() == 1 && o[0].state == OfferState::New && o[0].flight.missing().is_empty() && o[0].luggage.is_some(), "{o:?}");
}

/// Where a flight has guests nobody hears of a change unasked, whichever way it comes, and all of them are named.
#[test]
fn guests_of_a_flight_are_asked_about() {
    use ugot_core::{calendar::changes::{self, Change, Told, Undone}, zones::Zone};
    let w = world();
    let z = Zone::fixed(0).unwrap();
    let (id, _) = w.s.add_flight(w.k, &flight(HOP), &choices(), None).unwrap();
    let about = |c: &Change| { let (g, q) = changes::question(&w.s, c).unwrap(); (g.iter().map(|g| g.name.clone()).collect::<Vec<_>>(), q.map(|q| (q.text, q.ways.iter().map(|x| x.1).collect::<Vec<_>>()))) };
    let set = |c: Choices| Change::Flight(id, Wish::Change(Box::new(w.trip().flight), Box::new(c)));
    // Nobody is there to tell. Only a deletion asks, as before.
    assert_eq!(about(&set(Choices { margin: 60, ..choices() })), (vec![], None));
    assert_eq!(about(&Change::Flight(id, Wish::Remove)), (vec![], Some(("The 3 events that belong to it go too. You can undo this.".into(), vec![Told::Nobody]))));
    let invite = |p: Part, name: &str| { let o = w.event(&w.trip(), p); w.put(&o, EventDraft { guests: vec![Guest { email: format!("{name}@people.example"), name: name.into(), answer: Answer::Waiting, organizer: false }], ..o.event.clone() }); };
    invite(Part::Fly, "Bo");
    invite(Part::Go, "Cy");
    let there = w.see();
    // More time at the airport is the business of who takes the user there, and not of who meets the flight.
    assert_eq!(about(&set(Choices { margin: 60, ..choices() })).0, ["Cy"]);
    assert_eq!(about(&set(w.trip().choices)), (vec![], None), "nothing changes");
    let f = w.trip().flight;
    let late = Seen { departs: Some(f.departs + 3 * H), arrives: Some(f.arrives + 3 * H), status: Status::Delayed, flight: f.clone() };
    w.s.seen_flight(id, "Made-up", &late, DAY).unwrap();
    let (who, q) = about(&Change::Flight(id, Wish::News));
    assert_eq!((who, q.unwrap().1), (vec!["Bo".to_string()], vec![Told::Letter, Told::Nobody]));
    // Dragged by the user, the way to the airport moves too.
    let fly = w.event(&w.trip(), Part::Fly);
    let later = Change::Set(Box::new(fly.clone()), Scope::All, EventDraft { start: fly.event.start + 2 * H, end: fly.event.end + 2 * H, ..fly.event.clone() });
    assert_eq!(about(&later).0, ["Bo", "Cy"]);
    for c in [&later, &Change::Flight(id, Wish::Remove), &Change::Remove(Box::new(fly.clone()), Scope::All)] {
        let (g, q) = changes::question(&w.s, c).unwrap();
        assert!(g.len() == 2 && w.see() == there, "trying it out keeps nothing");
        assert_eq!(q.unwrap().text.starts_with("The 3 events that belong to it go too."), !matches!(c, Change::Set(..)));
        // Said to nobody, and then to both, each about their own event.
        for told in [Told::Nobody, Told::Letter] {
            let k = changes::keep(&w.s, c, told, &g, &z).unwrap();
            assert!(w.see() != there && k.trouble.is_none());
            let mut to: Vec<_> = k.letters.iter().map(|l| (l.to[0].contains("bo@") || l.to[0].contains("Bo@"), l.body.contains("LH 100"), l.body.contains("Leave for the airport"), l.body.starts_with(if matches!(c, Change::Set(..)) { "This has changed:" } else { "This will not take place:" }))).collect();
            to.sort();
            assert_eq!(to, if told == Told::Nobody { vec![] } else { vec![(false, false, true, true), (true, true, false, true)] });
            assert!(matches!(changes::undo(&w.s, "x", &k.back).unwrap(), Undone::Done(_)));
            assert_eq!(w.see(), there);
        }
    }
}
/// The rest of a trip goes with its flight, also where nobody could keep it private.
#[test]
fn a_private_part_is_not_opened_with_its_flight() {
    use ugot_core::calendar::{changes::{question, Change}, sync::{Remote, Source}};
    let w = world();
    let src = w.s.save_calendar_source(&Source { id: 0, origin: Origin::System, account_id: None, title: "x".into(), address: "a".into(), username: String::new(), secret: String::new(), mails: true, checked_at: None, error: None }).unwrap().id;
    let mac = w.s.found_calendars(src, &[Remote { remote_id: "r".into(), name: "Mac".into(), color: None, writable: true }]).unwrap()[0].id;
    let (id, _) = w.s.add_flight(w.k, &flight(HOP), &Choices::default(), None).unwrap();
    let to_mac = || { let o = w.event(&w.trip(), Part::Fly); let to = EventDraft { calendar_id: mac, ..o.event.clone() }; question(&w.s, &Change::Set(Box::new(o), Scope::All, to)).unwrap().1.map(|q| q.text.contains("Mac")) };
    assert_eq!(to_mac(), None);
    let be = w.event(&w.trip(), Part::Be);
    w.put(&be, EventDraft { private: true, ..be.event.clone() });
    assert_eq!(to_mac(), Some(true), "the time at the airport is private");
    // What comes later is as private as the flight.
    let fly = w.event(&w.trip(), Part::Fly);
    w.put(&fly, EventDraft { private: true, ..fly.event.clone() });
    w.s.change_flight(id, &w.trip().flight, &choices()).unwrap();
    assert!(w.event(&w.trip(), Part::Go).event.private && !w.event(&w.trip(), Part::Out).event.private);
}

#[test]
fn the_picture_of_a_pass_stays_with_the_airline() {
    let w = world();
    let logo: Logo = serde_json::from_str("\"eA==\"").unwrap();
    let (id, _) = w.s.add_flight(w.k, &Flight { logo: logo.clone(), ..flight(HOP) }, &choices(), None).unwrap();
    let fly = w.trip().events.iter().find(|e| e.0 == Part::Fly).unwrap().1;
    assert_eq!(w.s.flying(0, i64::MAX).unwrap(), [(fly, "LH100".to_string(), logo.clone())]);
    let f = Flight { logo: Logo::default(), ..w.trip().flight };
    w.s.change_flight(id, &Flight { number: "LH102".into(), ..f.clone() }, &choices()).unwrap();
    assert_eq!(w.trip().flight.logo, logo);
    w.s.change_flight(id, &Flight { number: "BA102".into(), ..f }, &choices()).unwrap();
    assert!(w.trip().flight.logo.is_empty());
}
