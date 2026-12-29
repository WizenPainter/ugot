//! Made-up weeks for `ugot --demo`, around today: calendars of Ugot's own and of a service, which knows the guests of one event.

use super::days::{date, moment, spot, whole};
use crate::zones::Zone;
use chrono::Datelike;
use std::collections::HashMap;
use crate::calendar::{flights::{Choices, Seen, Sketch, Status, Stop}, sync::{Item, Remote, Source, What}, Answer, Entry, EventDraft, Found, Guest, Origin};
use crate::{actions::Action, now_ms, Address, Draft, IncomingMessage, Result, Role, Store, ThreadQuery, View};

/// `planned`: with mail that goes out or comes back on these days as well.
pub fn fill(s: &Store, planned: bool) -> Result<()> {
    let z = Zone::here();
    let today = spot(&z, now_ms()).0;
    let monday = today - date(today).weekday().num_days_from_monday() as i32;
    let studio = s.calendars()?[0].id;
    s.change_calendar(studio, "Studio", 0x3B82F6)?;
    let home = s.add_calendar("Home")?;
    s.change_calendar(home, "Home", 0x22A06B)?;
    let me = "alex.demo@example.org";
    let source = s.save_calendar_source(&Source { id: 0, origin: Origin::Google, account_id: s.accounts()?.iter().find(|a| a.email == me).map(|a| a.id), title: "Google".into(), address: String::new(), username: me.into(), secret: String::new(), mails: true, checked_at: None, error: None })?;
    let there = s.found_calendars(source.id, &[Remote { remote_id: "clients".into(), name: "Clients".into(), color: Some(0xD97706), writable: true }, Remote { remote_id: "holidays".into(), name: "Holidays".into(), color: Some(0x8B5CF6), writable: false }])?;
    let of = |name: &str| there.iter().find(|c| c.name == name).map_or(studio, |c| c.id);
    let (clients, holidays) = (of("Clients"), of("Holidays"));

    let guest = |name: &str, email: &str, answer| Guest { email: email.into(), name: name.into(), answer, organizer: false };
    let draft = |cal: i64, title: &str, day: i32, from: i32, long: i32, repeats: &str, place: &str, guests: Vec<Guest>| {
        let all_day = long >= 1440;
        let (start, end) = if all_day { (whole(monday + day), whole(monday + day + long / 1440)) } else { let t = moment(&z, monday + day, from); (t, t + i64::from(long) * 60_000) };
        EventDraft { calendar_id: cal, title: title.into(), start, end, all_day, zone: if all_day { String::new() } else { z.id.clone() }, place: place.into(), notes: String::new(), repeats: repeats.into(), guests, alerts: if all_day { vec![] } else { vec![10] }, free: false, ..Default::default() }
    };
    let call = "https://meet.ugotmai.co/demo-studio";
    let mut ids = HashMap::new();
    for d in [
        draft(studio, "Stand-up", -28, 555, 15, "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR", call, vec![]),
        draft(studio, "Weekly plan", -28, 600, 45, "FREQ=WEEKLY;BYDAY=MO", "Room 2", vec![guest("Marta Lind", "marta@studio.example", Answer::Yes)]),
        draft(clients, "Site visit, Harbour Street", 1, 600, 150, "", "Harbour Street 12", vec![guest("Ines Moreau", "ines@moreau.example", Answer::Yes), guest("Tom Becker", "tom@becker.example", Answer::Waiting)]),
        draft(studio, "Floor plan review", 1, 660, 60, "", "", vec![guest("Marta Lind", "marta@studio.example", Answer::Yes)]),
        draft(clients, "Call with Priya", 2, 540, 45, "", call, vec![guest("Priya Nair", "priya@nair.example", Answer::Yes)]),
        draft(studio, "Samples", 2, 570, 60, "", "", vec![]),
        draft(home, "Lunch with Olu", 2, 780, 60, "", "Café Sol", vec![]),
        draft(studio, "Drawing", 3, 540, 180, "", "", vec![]),
        draft(studio, "Photos", 3, 870, 45, "", "", vec![]),
        draft(home, "Swimming", -28 + 3, 1110, 60, "FREQ=WEEKLY;BYDAY=TH", "", vec![]),
        draft(studio, "Contract, second draft", 4, 600, 90, "", "", vec![]),
        draft(home, "Dinner with Jonas", 4, 1170, 120, "", "By the harbour", vec![guest("Jonas Weber", "jonas@weber.example", Answer::Maybe)]),
        draft(home, "Market", 5, 600, 75, "", "", vec![]),
        draft(home, "Night train", 6, 1350, 480, "", "Platform 4", vec![]),
        draft(studio, "Trade fair", 1, 0, 3 * 1440, "", "", vec![]),
        draft(home, "Hugo stays over", 4, 0, 3 * 1440, "", "", vec![]),
    ] { let id = s.add_event(&d)?; ids.insert(d.title, id); }
    // The service has them, and mails the guests of the call by itself whatever is changed.
    for p in s.calendar_uploads(clients)? { s.went_up(&p, &format!("made-{}", p.id), "1", None, ids.get("Call with Priya") == Some(&p.id), &[])? }
    let came = |name: &str, d: EventDraft| Item { remote_id: name.into(), etag: "1".into(), raw: None, what: What::Event { found: Found { uid: format!("{name}@example.com"), entry: Entry::new(d), times: vec![] }, whole: true } };
    let host = Guest { organizer: true, ..guest("Tom Becker", "tom@becker.example", Answer::Yes) };
    s.came_down(clients, &[came("budget", draft(clients, "Budget review", 3, 840, 60, "", "Room 1", vec![host.clone(), guest("Alex Rivera", me, Answer::Waiting)])),
        came("talk", draft(clients, "Evening talk", 2, 1140, 90, "", "Town hall", vec![host, guest("Alex Rivera", me, Answer::No)]))], None, "")?;
    s.came_down(holidays, &[came("holiday", EventDraft { free: true, ..draft(holidays, "Town holiday", 4, 0, 1440, "", "", vec![]) })], None, "")?;
    if !planned { return Ok(()) }

    let account_id = s.accounts()?[0].id;
    let mail = |to: &str, subject: &str, day: i32, minute: i32| s.schedule(&Draft { account_id, to: vec![to.into()], subject: subject.into(), body: "See you then.\n\nAlex".into(), ..Default::default() }, moment(&z, monday + 7 + day, minute));
    mail("jonas@weber.example", "Table for Friday", 1, 510)?;
    mail("priya@nair.example", "Numbers for the review", 3, 960)?;
    let threads = s.threads(&ThreadQuery { limit: 8, ..ThreadQuery::new(View::Inbox) })?.threads;
    if let Some(t) = threads.get(6) { s.act(Action::Snooze(moment(&z, monday + 9, 480)), &[t.id])?; }
    let folder_id = s.folders(account_id)?.iter().find(|f| f.role == Role::Sent).map_or(0, |f| f.id);
    let sent = IncomingMessage { account_id, folder_id, uid: 90_000, role: Role::Sent, seen: true, flagged: false, message_id: "<demo-offer@example.com>".into(), references: vec![], subject: "Offer for the stairs".into(), from: Address::new("Alex Rivera", "alex@example.com"), reply_to: vec![],
        to: vec![Address::new("Carla Ruiz", "carla@ruiz.example")], cc: vec![], bcc: vec![], date: now_ms() - 2 * super::days::MS, text: "Here is the offer. Does the date suit you?".into(), html: String::new(), attachments: vec![], category: None, unsubscribe: None, list_id: false, bulk: false, extra: Default::default() };
    if let Some(t) = s.ingest(&sent)?.and_then(|id| s.message(id).ok().flatten()) { s.remind(t.thread_id, moment(&z, monday + 11, 540))?; }
    // Two invitations: one from its host, and one whose sender is somebody else and claims to change an event that is here.
    let inbox = s.folders(account_id)?.iter().find(|f| f.role == Role::Inbox).map_or(0, |f| f.id);
    let own = s.accounts()?[0].email.clone();
    let z_time = |day: i32, minute: i32| format!("{}", z.clock(moment(&z, monday + 7 + day, minute)).format("%Y%m%dT%H%M%S"));
    let ics = |uid: &str, title: &str, name: &str, host: &str, day: i32, minute: i32| format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Demo//EN\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20260101T000000Z\r\nSEQUENCE:1\r\nDTSTART;TZID={0}:{1}\r\nDTEND;TZID={0}:{2}\r\nSUMMARY:{title}\r\nLOCATION:Room 4\r\nORGANIZER;CN={name}:mailto:{host}\r\nATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:{own}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n", z.id, z_time(day, minute), z_time(day, minute + 60));
    let mail = |uid: u32, from: Address, subject: &str, ics: String| IncomingMessage { uid, folder_id: inbox, role: Role::Inbox, seen: false, message_id: format!("<demo-invite-{uid}@example.com>"), subject: subject.into(), from, to: vec![Address::new("Alex Rivera", own.clone())], date: now_ms() - i64::from(uid - 90_000) * 60_000, text: "Can you make it?".into(), extra: ugot_core::Extra { invitation: Some(ics), ..Default::default() }, ..sent.clone() };
    s.ingest(&mail(90_001, Address::new("Ines Moreau", "ines@moreau.example"), "Invitation: Kitchen samples", ics("kitchen@moreau.example", "Kitchen samples", "Ines Moreau", "ines@moreau.example", 2, 630)))?;
    s.ingest(&mail(90_002, Address::new("Tom Becker", "tom@evil.example"), "Changed: Budget review", ics("budget@example.com", "Budget review", "Tom Becker", "tom@becker.example", 3, 1200)))?;
    trip(s, monday, studio, &mail)
}

/// A journey that nobody made: two flights with little time between them, one of them late, and a booking that is only in the mail.
fn trip(s: &Store, monday: i32, calendar: i64, mail: &dyn Fn(u32, Address, &str, String) -> IncomingMessage) -> Result<()> {
    let day = |n: i32| i64::from(monday + n - super::days::EPOCH);
    let stop = |code: &str, terminal: &str, gate: &str| Stop { terminal: terminal.into(), gate: gate.into(), ..Stop::new(code) };
    let flight = |number: &str, from: Stop, to: Stop, on: i32, leaves: i32, lands: i32| Sketch { number: number.into(), from, to, day: Some(day(on)), leaves: Some(leaves), lands: Some(lands), code: "EXMPL1".into(), travellers: vec!["Alex Rivera".into()], seat: "14C".into(), ..Sketch::default() }.flight();
    let (one, two) = (flight("ZZ214", stop("FRA", "1", "B42"), stop("LIS", "1", ""), 16, 1005, 1130)?, flight("ZZ88", stop("LIS", "1", ""), stop("GRU", "3", ""), 16, 1185, 175)?);
    let (first, _) = s.add_flight(calendar, &one, &Choices { travel: Some(45), ..s.flight_choices(&one, std::slice::from_ref(&two))? }, None)?;
    s.add_flight(calendar, &two, &s.flight_choices(&two, &[])?, None)?;
    s.seen_flight(first, "Demo", &Seen { status: Status::Delayed, departs: Some(one.departs + 25 * 60_000), arrives: Some(one.arrives + 20 * 60_000), flight: one }, now_ms())?;
    let back = flight("ZZ305", Stop::new("MAD"), Stop::new("LHR"), 23, 580, 665)?;
    let time = |ms: i64, at: &Stop| at.airport().and_then(|a| Zone::by_id(a.zone)).map(|z| z.clock(ms).format("%Y-%m-%dT%H:%M:%S").to_string()).unwrap_or_default();
    let html = format!(r#"<script type="application/ld+json">{{"@context":"http://schema.org","@type":"FlightReservation","reservationNumber":"EXMPL2","reservationStatus":"http://schema.org/ReservationConfirmed","underName":{{"@type":"Person","name":"Alex Rivera"}},"reservationFor":{{"@type":"Flight","flightNumber":"305","airline":{{"@type":"Airline","name":"Example Air","iataCode":"ZZ"}},"departureAirport":{{"@type":"Airport","name":"Madrid","iataCode":"MAD"}},"departureTime":"{}","arrivalAirport":{{"@type":"Airport","name":"London Heathrow","iataCode":"LHR"}},"arrivalTime":"{}"}}}}</script><p>Hello Alex,</p><p>your flight is booked. Thank you.</p><p>Fare Light, hand baggage only</p><p>Example Air</p>"#, time(back.departs, &back.from), time(back.arrives, &back.to));
    let text = "Hello Alex,\n\nyour flight is booked. Thank you.\n\nFare Light, hand baggage only\n\nExample Air".to_string();
    s.ingest(&IncomingMessage { html, text, attachments: vec![], ..mail(90_003, Address::new("Example Air", "bookings@air.example"), "Your booking: Madrid to London", String::new()) })?;
    Ok(())
}
