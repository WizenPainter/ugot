//! Flights in the markup that airlines put into their mail for Gmail and others: schema.org `FlightReservation`, as JSON-LD or microdata.
//!
//! Anybody can send that. So there is a limit to everything here, nothing is fetched, no link out of it is kept, and what comes out is only offered.

use super::{airports::{self, airport, distance}, line, Luggage, Sketch, Stop};
use crate::calendar::zones::{self, DAY};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Of one mail: characters that are looked at, blocks, characters of them all, things in them, and flights that are kept.
const MOST_HTML: usize = 6 << 20;
const MOST_BLOCKS: usize = 50;
const MOST_JSON: usize = 1 << 20;
const MOST_THINGS: usize = 20_000;
const MOST_TAGS: usize = 100_000;
const MOST: usize = 24;
const DEEP: usize = 12;

/// One flight as a mail has it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Said { pub flight: Sketch, pub cancelled: bool }
/// What the mail says about luggage. Only ever a suggestion, shown with the line it comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint { pub luggage: Luggage, pub line: String }

/// Cheap, for every mail that comes in.
pub fn worth(html: &str) -> bool { html.len() <= MOST_HTML && html.contains("FlightReservation") }

pub fn read(html: &str) -> Vec<Said> {
    if !worth(html) { return vec![] }
    let (mut found, mut left) = (vec![], MOST_THINGS);
    for v in scripts(html) { collect(v, 0, &mut left, &mut found) }
    if found.is_empty() { found = microdata(html) }
    let mut out: Vec<Said> = vec![];
    for r in found.iter().take(200) {
        for s in reservation(r) {
            // Each traveller has a reservation of their own.
            let same = |o: &&mut Said| { let (a, b) = (&o.flight, &s.flight); o.cancelled == s.cancelled && (&a.number, &a.from.code, &a.to.code, a.day, a.leaves, &a.code) == (&b.number, &b.from.code, &b.to.code, b.day, b.leaves, &b.code) };
            let full = out.len() >= MOST;
            match out.iter_mut().find(same) {
                Some(o) => {
                    for t in s.flight.travellers { if !o.flight.travellers.contains(&t) && o.flight.travellers.len() < 20 { o.flight.travellers.push(t) } }
                    if !s.flight.seat.is_empty() && !o.flight.seat.split(", ").any(|x| x == s.flight.seat) && o.flight.seat.len() < 100 { if !o.flight.seat.is_empty() { o.flight.seat.push_str(", ") } o.flight.seat.push_str(&s.flight.seat) }
                }
                None if !full => out.push(s),
                None => {}
            }
        }
    }
    out.sort_by_key(|s| (s.flight.day, s.flight.leaves));
    out
}

// ----------------------------------------------------------------- finding it

fn scripts(html: &str) -> Vec<Value> {
    let low = html.to_ascii_lowercase();
    let (mut out, mut at, mut total) = (vec![], 0, 0);
    for _ in 0..MOST_BLOCKS {
        let Some(open) = low[at..].find("<script").map(|i| at + i) else { break };
        let Some(start) = low[open..].find('>').map(|i| open + i + 1) else { break };
        let Some(end) = low[start..].find("</script").map(|i| start + i) else { break };
        at = end + 8;
        let text = &html[start..end];
        if !low[open..start].contains("ld+json") || !text.contains("FlightReservation") { continue }
        total += text.len();
        if total > MOST_JSON { break }
        let text = text.trim().trim_start_matches("<!--").trim_end_matches("-->").trim();
        // Some write it as if it were text of the page.
        if let Ok(v) = serde_json::from_str(text).or_else(|_| serde_json::from_str(&plain(text, usize::MAX))) { out.push(v) }
    }
    out
}
fn is(v: &Value, name: &str) -> bool {
    let one = |t: &Value| t.as_str().is_some_and(|t| t.rsplit(['/', '#', ':']).next() == Some(name));
    match v.get("@type") { Some(Value::Array(a)) => a.iter().take(10).any(one), Some(t) => one(t), None => false }
}
fn collect(v: Value, deep: usize, left: &mut usize, out: &mut Vec<Value>) {
    if deep > DEEP || *left == 0 { return }
    *left -= 1;
    if is(&v, "FlightReservation") { out.push(v); return }
    match v { Value::Array(a) => a.into_iter().for_each(|x| collect(x, deep + 1, left, out)), Value::Object(o) => o.into_iter().for_each(|(_, x)| collect(x, deep + 1, left, out)), _ => {} }
}

/// Attributes of a tag, given what stands between its name and `>`.
fn attributes(mut s: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    while out.len() < 40 {
        s = s.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        if s.is_empty() { break }
        let n = s.find(|c: char| c.is_whitespace() || matches!(c, '=' | '/')).unwrap_or(s.len());
        let name = s[..n].to_ascii_lowercase();
        s = s[n..].trim_start();
        let mut value = "";
        if let Some(r) = s.strip_prefix('=') {
            let r = r.trim_start();
            (value, s) = match r.chars().next() {
                Some(q @ ('"' | '\'')) => { let e = r[1..].find(q).map_or(r.len(), |i| i + 1); (&r[1..e], r.get(e + 1..).unwrap_or("")) }
                _ => r.split_at(r.find(char::is_whitespace).unwrap_or(r.len())),
            };
        } else if n == 0 { break }
        if ["itemscope", "itemtype", "itemprop", "content", "href", "datetime"].contains(&name.as_str()) { out.push((name, plain(value, 500))) }
    }
    out
}
/// The end of a tag: a `>` that is not in quotes.
fn tag_end(s: &str) -> Option<usize> {
    let mut quote = None;
    // Quotes that are never closed would hide the rest of the mail.
    for (i, b) in s.bytes().enumerate().take(20_000) { match (quote, b) { (Some(q), b) if q == b => quote = None, (None, b'"' | b'\'') => quote = Some(b), (None, b'>') => return Some(i), _ => {} } }
    s.bytes().take(20_000).position(|b| b == b'>')
}

struct Open { name: String, /// The thing that begins here, or the property whose text this is.
    thing: Option<Map<String, Value>>, prop: Option<String>, from: usize }
/// The same as JSON-LD would have it.
fn microdata(html: &str) -> Vec<Value> {
    const VOID: [&str; 14] = ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];
    let mut out = vec![];
    let Some(mut at) = html.find("FlightReservation").and_then(|i| html[..i].rfind('<')) else { return out };
    let mut open: Vec<Open> = vec![];
    fn give(open: &mut [Open], prop: String, v: Value) {
        let Some(t) = open.iter_mut().rev().find_map(|o| o.thing.as_mut()) else { return };
        if t.len() > 100 { return }
        match t.get_mut(&prop) { Some(Value::Array(a)) => if a.len() < 100 { a.push(v) }, Some(old) => { let o = old.take(); *old = Value::Array(vec![o, v]) } None => { t.insert(prop, v); } }
    }
    let close = |open: &mut Vec<Open>, until: usize, out: &mut Vec<Value>| {
        let Some(o) = open.pop() else { return };
        match (o.thing, o.prop) {
            (Some(t), prop) => { let v = Value::Object(t); if is(&v, "FlightReservation") { if out.len() < 200 { out.push(v) } } else if let Some(p) = prop { give(open, p, v) } }
            (None, Some(p)) => { let text = plain(html.get(o.from..until).unwrap_or(""), 300); give(open, p, Value::String(text)) }
            _ => {}
        }
    };
    for _ in 0..MOST_TAGS {
        let Some(lt) = html[at..].find('<').map(|i| at + i) else { break };
        let rest = &html[lt + 1..];
        if rest.starts_with("!--") { match rest.find("-->") { Some(e) => { at = lt + 1 + e + 3; continue } None => break } }
        let Some(gt) = tag_end(rest).map(|i| lt + 1 + i) else { break };
        let tag = &html[lt + 1..gt];
        at = gt + 1;
        if let Some(name) = tag.strip_prefix('/') {
            let name = name.trim().to_ascii_lowercase();
            if let Some(i) = open.iter().rposition(|o| o.name == name) { while open.len() > i { close(&mut open, lt, &mut out) } }
            continue
        }
        let n = tag.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(tag.len());
        let name = tag[..n].to_ascii_lowercase();
        if name.is_empty() || !name.starts_with(|c: char| c.is_ascii_alphabetic()) { continue }
        let a = if tag[n..].contains("item") { attributes(&tag[n..]) } else { vec![] };
        let get = |k: &str| a.iter().find(|x| x.0 == k).map(|x| x.1.clone());
        let mut thing = get("itemscope").map(|_| Map::from_iter([("@type".to_string(), Value::String(get("itemtype").unwrap_or_default()))]));
        let mut prop = get("itemprop").filter(|p| !p.is_empty());
        if thing.is_none() { if let Some(v) = get("content").or_else(|| get("datetime")).or_else(|| get("href")) { if let Some(p) = prop.take() { give(&mut open, p, Value::String(v)) } } }
        if VOID.contains(&name.as_str()) || tag.ends_with('/') { if let (Some(t), Some(p)) = (thing.take(), prop.take()) { give(&mut open, p, Value::Object(t)) } continue }
        if open.len() < 200 { open.push(Open { name, thing, prop, from: at }) }
    }
    while !open.is_empty() { close(&mut open, html.len(), &mut out) }
    out
}

/// Without tags and with the characters that `&…;` stands for, on one line.
fn plain(s: &str, most: usize) -> String {
    let (mut out, mut tag, mut i) = (String::new(), false, 0);
    let all = most == usize::MAX;
    while let Some(c) = s[i..].chars().next() {
        if out.len() >= most || !all && i > 3_000 { break }
        i += c.len_utf8();
        match c {
            '<' if !all => { tag = true; out.push(' ') }
            '>' if tag => tag = false,
            _ if tag => {}
            '&' => {
                let end = s.as_bytes()[i..].iter().take(10).position(|b| *b == b';');
                let known = end.and_then(|e| s.get(i..i + e)).and_then(|n| match n { "amp" => Some('&'), "lt" => Some('<'), "gt" => Some('>'), "quot" => Some('"'), "apos" => Some('\''), "nbsp" => Some(' '),
                    n => n.strip_prefix('#').and_then(|n| match n.strip_prefix(['x', 'X']) { Some(h) => u32::from_str_radix(h, 16).ok(), None => n.parse().ok() }).and_then(char::from_u32) });
                match known { Some(c) => { out.push(c); i += end.unwrap_or(0) + 1 } None => out.push('&') }
            }
            c => out.push(c),
        }
    }
    if all { out } else { line(&out, most) }
}

// ----------------------------------------------------------------- understanding it

/// A text, or the name of a thing.
pub(super) fn text(v: Option<&Value>) -> String {
    match v { Some(Value::String(s)) => line(s, 200), Some(Value::Number(n)) => n.to_string(), Some(o @ Value::Object(_)) => o.get("name").and_then(Value::as_str).map(|s| line(s, 200)).unwrap_or_default(), Some(Value::Array(a)) => a.first().filter(|x| !x.is_array()).map(|x| text(Some(x))).unwrap_or_default(), _ => String::new() }
}
fn several(v: Option<&Value>) -> Vec<&Value> { match v { Some(Value::Array(a)) => a.iter().take(MOST).collect(), Some(v) => vec![v], None => vec![] } }
fn stop(v: Option<&Value>, terminal: Option<&Value>, gate: Option<&Value>) -> Stop {
    let code = v.and_then(|v| v.get("iataCode")).map(|c| text(Some(c))).filter(|c| airport(c).is_some());
    let code = code.or_else(|| { let n = text(v); airport(&n).map(|a| a.code).or_else(|| airports::named(&n).map(|a| a.code)).map(String::from) }).unwrap_or_default();
    Stop { terminal: text(terminal).chars().take(20).collect(), gate: text(gate).chars().take(20).collect(), ..Stop::new(&code) }
}
/// What the clock shows, in seconds, and the moment if the time zone was said.
pub(super) fn time(v: Option<&Value>) -> Option<(i64, Option<i64>)> {
    let t = text(v);
    if !t.is_ascii() || t.len() < 16 || !matches!(t.as_bytes()[10], b'T' | b' ') { return None }
    let n = |a: usize, b: usize| t[a..b].parse::<i64>().ok();
    let (y, m, d, h, min) = (n(0, 4)?, n(5, 7)?, n(8, 10)?, n(11, 13)?, n(14, 16)?);
    if !(2000..2100).contains(&y) || !(1..=12).contains(&m) || !(1..=i64::from(zones::month_length(y, m as u32))).contains(&d) || !(0..24).contains(&h) || !(0..60).contains(&min) { return None }
    // Some leave out the seconds, which the standard wants.
    let (date, rest) = (&t[..10], &t[16..]);
    let rest = if rest.starts_with(':') { rest.to_string() } else { format!(":00{rest}") };
    let moment = zones::rfc3339(&format!("{date}T{}{rest}", &t[11..16]));
    Some((zones::days(y, m as u32, d as u32) * DAY + h * 3600 + min * 60, moment))
}

fn reservation(r: &Value) -> Vec<Said> {
    let state = text(r.get("reservationStatus").or_else(|| r.get("status"))).to_ascii_lowercase();
    let cancelled = state.contains("cancel");
    let code: String = text(r.get("reservationNumber").or_else(|| r.get("reservationId"))).chars().filter(char::is_ascii_alphanumeric).take(20).collect::<String>().to_ascii_uppercase();
    let travellers: Vec<String> = several(r.get("underName")).into_iter().map(|p| text(Some(p))).filter(|n| !n.is_empty()).take(20).collect();
    let seat = { let s = text(r.get("airplaneSeat").or_else(|| r.get("reservedTicket").and_then(|t| t.get("ticketedSeat")).and_then(|s| s.get("seatNumber")))); s.chars().take(20).collect::<String>() };
    several(r.get("reservationFor")).into_iter().filter_map(|f| {
        let company = f.get("airline").or_else(|| f.get("provider")).or_else(|| f.get("seller"));
        let number = airports::number(&text(f.get("flightNumber")), &text(company.and_then(|a| a.get("iataCode"))))?;
        let (from, to) = (stop(f.get("departureAirport"), f.get("departureTerminal"), f.get("departureGate")), stop(f.get("arrivalAirport"), f.get("arrivalTerminal"), f.get("arrivalGate")));
        let (leaves, lands) = (time(f.get("departureTime")), time(f.get("arrivalTime")));
        let boards = time(f.get("boardingTime")).map(|t| t.1.or_else(|| zones::moment(t.0, &from.zone())).unwrap_or_default());
        // What the clock at the airport shows, once by the moment and once as written. Many give a wrong time zone, or none.
        let there = |t: Option<(i64, Option<i64>)>, s: &Stop| t.map(|t| t.1.filter(|_| s.airport().is_some()).map_or(t.0, |m| zones::local(m, &s.zone())));
        let (by_moment, written) = ((there(leaves, &from), there(lands, &to)), (leaves.map(|t| t.0), lands.map(|t| t.0)));
        let likely = |(a, b): (Option<i64>, Option<i64>)| (|| {
            let least = distance(from.airport()?, to.airport()?) / 1150. * 60.;
            let long = (zones::moment(b?, &to.zone())? - zones::moment(a?, &from.zone())?) as f64 / 60_000.;
            Some(long >= least && long <= least * 3. + 180.)
        })().unwrap_or(true);
        let unsure = by_moment != written;
        let (a, b) = if unsure && !likely(by_moment) && likely(written) { written } else { by_moment };
        let minute = |t: i64| (t.rem_euclid(DAY) / 60) as i32;
        Some(Said { cancelled: cancelled || text(f.get("flightStatus")).to_ascii_lowercase().contains("cancel"), flight: Sketch { number, from, to, day: a.map(|t| t.div_euclid(DAY)), leaves: a.map(minute), lands: b.map(minute), lands_on: b.map(|t| t.div_euclid(DAY)), boards, code: code.clone(), travellers: travellers.clone(), seat: seat.clone(), unsure, logo: Default::default(), unread: String::new() } })
    }).collect()
}

// ----------------------------------------------------------------- luggage

/// The line of a booking that says whether luggage may be checked in. In the languages of the app, and only where it is plain.
pub fn luggage(text: &str) -> Option<Hint> {
    const NONE: &[&str] = &["no checked bag", "no checked baggage", "without checked", "hand baggage only", "hand luggage only", "carry-on only", "cabin bag only", "checked baggage: 0", "checked bags: 0", "nur handgepäck", "ohne aufgabegepäck", "kein aufgabegepäck", "sin equipaje facturado", "solo equipaje de mano", "sólo equipaje de mano", "somente bagagem de mão", "apenas bagagem de mão", "sem bagagem despachada", "sans bagage en soute", "bagage cabine uniquement", "solo bagaglio a mano", "senza bagaglio da stiva", "仅限手提行李", "僅限手提行李", "無免費託運行李", "手荷物のみ", "預け手荷物なし", "기내 수하물만", "위탁 수하물 없음"];
    const SOME: &[&str] = &["1 checked bag", "2 checked bag", "1 x checked", "2 x checked", "checked baggage: 1", "checked baggage: 2", "checked bags: 1", "checked bags: 2", "1 aufgabegepäck", "1 x aufgabegepäck", "2 x aufgabegepäck", "aufgabegepäck: 1", "1 equipaje facturado", "equipaje facturado: 1", "1 bagagem despachada", "bagagem despachada: 1", "1 bagage en soute", "bagage en soute : 1", "1 bagaglio da stiva", "bagaglio da stiva: 1", "托运行李：1", "託運行李：1", "預け手荷物：1", "위탁 수하물: 1", "위탁 수하물 1"];
    let find = |words: &[&str], luggage| text.lines().take(5_000).filter(|l| l.len() < 2_000).find_map(|l| { let low = l.to_lowercase(); words.iter().any(|w| low.contains(w)).then(|| Hint { luggage, line: line(l, 160) }) });
    // Several fares in one mail say nothing about this one.
    match (find(NONE, Luggage::HandOnly), find(SOME, Luggage::Checked)) { (Some(h), None) | (None, Some(h)) => Some(h), _ => None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Instant;
    fn leg(n: &str, from: &str, to: &str, a: &str, b: &str) -> Value { json!({ "@type": "Flight", "flightNumber": n, "airline": { "@type": "Airline", "name": "Example", "iataCode": "LH" }, "departureAirport": { "@type": "Airport", "iataCode": from }, "departureTime": a, "arrivalAirport": { "@type": "Airport", "iataCode": to }, "arrivalTime": b }) }
    fn booked(who: &str, f: Value) -> Value { json!({ "@context": "http://schema.org", "@type": "FlightReservation", "reservationNumber": "EXMPL1", "reservationStatus": "http://schema.org/Confirmed", "underName": { "@type": "Person", "name": who }, "reservationFor": f }) }
    fn html(v: &Value) -> String { format!("<html><head><script type=\"application/ld+json\">{v}</script></head><body>Hi</body></html>") }
    fn out() -> Value { leg("506", "FRA", "GRU", "2027-01-14T22:05:00+01:00", "2027-01-15T05:50:00-03:00") }

    #[test]
    fn json_with_several_legs_and_travellers() {
        let back = leg("507", "GRU", "FRA", "2027-01-20T18:10:00-03:00", "2027-01-21T09:35:00+01:00");
        let v = json!({ "@graph": [booked("Ann Example", back.clone()), booked("Ann Example", out()), booked("Bo Example", json!([out(), back]))] });
        let all = read(&html(&v));
        assert_eq!(all.iter().map(|s| (s.flight.number.as_str(), s.flight.travellers.len(), s.flight.unsure)).collect::<Vec<_>>(), [("LH506", 2, false), ("LH507", 2, false)]);
        let f = all[0].flight.flight().unwrap();
        assert_eq!((f.minutes(), f.code.as_str(), f.leaves_at().1, f.lands_at().1), (11 * 60 + 45, "EXMPL1", 1325, 350));
        // Written as text of a page, in a comment, or with the type in full.
        let odd = html(&booked("A", out())).replace("\"FlightReservation\"", "[\"http://schema.org/FlightReservation\"]");
        assert_eq!(read(&odd).len(), 1);
        let escaped = format!("<SCRIPT type='application/ld+json'><!-- {} --></SCRIPT>", booked("A", out()).to_string().replace('"', "&quot;"));
        assert_eq!(read(&escaped).len(), 1);
    }
    #[test]
    fn microdata_is_read_as_well() {
        let h = r#"<p>Hello<div itemscope itemtype="http://schema.org/FlightReservation"><meta itemprop="reservationNumber" content="EXMPL2"/><link itemprop="reservationStatus" href="http://schema.org/ReservationCancelled">
            <div itemprop="underName" itemscope itemtype="http://schema.org/Person"><meta itemprop="name" content="Ann &amp; Bo"></div>
            <div itemprop="reservationFor" itemscope itemtype="http://schema.org/Flight"><b itemprop=flightNumber>BA <i>178</i></b>
            <div itemprop="departureAirport" itemscope itemtype="http://schema.org/Airport"><meta itemprop="iataCode" content="JFK"></div><div itemprop="arrivalAirport" itemscope itemtype="http://schema.org/Airport"><span itemprop="name">London Heathrow</span></div>
            <time itemprop="departureTime" datetime="2027-01-14T09:00:00-05:00">9 am<br></time><meta itemprop="arrivalTime" content="2027-01-14T20:55:00+00:00"></div></div>"#;
        let all = read(h);
        assert_eq!(all.len(), 1, "{all:?}");
        let f = &all[0].flight;
        assert!(all[0].cancelled && f.number == "BA178" && f.travellers == ["Ann & Bo"] && f.code == "EXMPL2" && (f.from.code.as_str(), f.to.code.as_str()) == ("JFK", "LHR") && f.flight().unwrap().minutes() == 415, "{f:?}");
    }
    #[test]
    fn times_without_or_with_a_wrong_zone() {
        let of = |a: &str, b: &str| read(&html(&booked("A", leg("506", "FRA", "GRU", a, b)))).remove(0).flight;
        let plain = of("2027-01-14T22:05", "2027-01-15T05:50:00");
        assert!(!plain.unsure && plain.flight().unwrap().minutes() == 705);
        // The clocks of the airports, but called UTC: that would be a flight of under eight hours.
        let z = of("2027-01-14T22:05:00Z", "2027-01-15T05:50:00Z");
        assert!(z.unsure && z.leaves == Some(1325) && z.flight().unwrap().minutes() == 705);
        // Really UTC.
        let u = of("2027-01-14T21:05:00Z", "2027-01-15T08:50:00Z");
        assert!(u.unsure && u.leaves == Some(1325) && u.lands == Some(350));
        let none = of("soon", "2027-02-31T05:50:00");
        assert!(none.day.is_none() && none.missing().len() == 3);
    }
    #[test]
    fn hostile_mail_costs_little() {
        let deep = format!("{}\"FlightReservation\"{}", "[".repeat(500_000), "]".repeat(500_000));
        let wide = json!({ "@graph": vec![booked("A", out()); 3000] });
        let many: Vec<Value> = (0..500).map(|i| booked("A", leg(&format!("{}", 100 + i), "FRA", "GRU", "2027-01-14T22:05:00+01:00", "2027-01-15T05:50:00-03:00"))).collect();
        let item = "<div itemscope itemtype=\"http://schema.org/FlightReservation\">";
        let mut all = vec![format!("<script type=ld+json>{deep}</script>"), html(&wide), item.repeat(60_000), format!("{item}{}", "<b itemprop=x>".repeat(300_000)), format!("{item}{}", "<b itemprop='".repeat(300_000)), format!("{item}{}", "</b>".repeat(1_000_000)), format!("{item}<p itemprop=a>{}", "é&".repeat(1_000_000)), "<script type=ld+json>FlightReservation".repeat(100_000), format!("{item}<!--"), format!("{item}<"), "FlightReservation".into(), format!("<i {}", "FlightReservation é=\"".repeat(1000))];
        for (n, x) in [("flightNumber", json!({ "a": 1 })), ("departureAirport", json!([[["FRA"]]])), ("departureTime", json!("2027-01-1é 22:05:00")), ("arrivalTime", json!("9999999999999999999")), ("airline", json!("ÄÖ"))] { let mut f = out(); f[n] = x; all.push(html(&booked("A", f))) }
        for h in &all {
            let t = Instant::now();
            let found = read(h);
            for s in &found { let _ = s.flight.flight(); }
            assert!(found.len() <= MOST && t.elapsed().as_secs() < 5, "{:?} for {}", t.elapsed(), &h.chars().take(80).collect::<String>());
        }
        assert_eq!(read(&html(&json!(many))).len(), MOST);
        assert!(!worth(&"FlightReservation".repeat(1 << 20)));
        let long = html(&booked(&"\u{202e}x\n".repeat(100_000), out()));
        assert!(read(&long)[0].flight.travellers[0].chars().count() <= 200);
    }
    #[test]
    fn luggage_is_only_a_hint() {
        let h = |t: &str| luggage(t).map(|h| h.luggage);
        assert_eq!(luggage("Your fare\n  Light:  Hand baggage only  \nBye").unwrap(), Hint { luggage: Luggage::HandOnly, line: "Light: Hand baggage only".into() });
        assert_eq!([h("Includes 1 checked bag (23 kg)"), h("Tarif Light: nur Handgepäck"), h("Baggage rules"), h("Light: hand baggage only\nClassic: 1 checked bag")], [Some(Luggage::Checked), Some(Luggage::HandOnly), None, None]);
    }
}
