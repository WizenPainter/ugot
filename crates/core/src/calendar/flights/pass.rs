//! A boarding pass as airlines mail it for a phone: a zip with a `pass.json`. It comes from outside, so whatever is in it, the work
//! is bounded and nothing here may panic. Its signature is not checked: what it says is only offered to the user.

use super::{airports, badge::{self, Logo}, mail::{text, time}, Flight, Sketch, Stop};
use crate::calendar::zones::{self, DAY};
use serde_json::Value;
use std::io::Read;

/// Of the whole file, and of what is read of it, unpacked.
pub const MOST: usize = 20 << 20;
const MOST_JSON: usize = 1 << 20;
const MOST_FILES: usize = 300;

/// By its name and kind, before it is fetched.
pub fn is_one(a: &crate::Attachment) -> bool { (a.mime.eq_ignore_ascii_case("application/vnd.apple.pkpass") || a.filename.to_ascii_lowercase().ends_with(".pkpass")) && a.size <= MOST as u64 }
/// `now` tells the year, which the code on a pass leaves out. `None`: not a pass for a flight, or not readable.
pub fn read(file: &[u8], now: i64) -> Option<Sketch> {
    if file.len() > MOST { return None }
    let raw = unpack(file, b"pass.json", MOST_JSON)?;
    let v: Value = serde_json::from_slice(raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&raw)).ok()?;
    let pass = v.get("boardingPass")?;
    if pass.get("transitType").and_then(Value::as_str).is_some_and(|t| t != "PKTransitTypeAir") { return None }
    let tags = tagged(&v, pass);
    let code = [v.get("barcode")].into_iter().flatten().chain(v.get("barcodes").and_then(Value::as_array).into_iter().flatten().take(5)).filter_map(|b| b.get("message")?.as_str()).find_map(|m| printed(m, now));
    match (tags, code) {
        (Some(mut a), Some(b)) => {
            // Both are on the same pass. Where they are at odds, the tags are read by people and the code is for a gate.
            if a.number.is_empty() { a.number = b.number }
            if a.from.code.is_empty() { a.from.code = b.from.code }
            if a.to.code.is_empty() { a.to.code = b.to.code }
            if a.code.is_empty() { a.code = b.code }
            if a.seat.is_empty() { a.seat = b.seat }
            a.day = a.day.or(b.day);
            Some(a)
        }
        (a, b) => a.or(b),
    }.filter(|s| !s.number.is_empty()).map(|s| Sketch { logo: logo(file), ..s })
}
/// The sharpest one first. The one called a logo is mostly the name, and too wide.
fn logo(file: &[u8]) -> Logo { ["icon@3x.png", "icon@2x.png", "logo@3x.png", "logo@2x.png", "icon.png", "logo.png"].iter().find_map(|n| Logo::read(&unpack(file, n.as_bytes(), badge::MOST)?)).unwrap_or_default() }

/// The same flight with what the pass knows more of. Its times stay: those on a pass can be old or new.
pub fn onto(pass: &Sketch, known: &Flight) -> Sketch {
    let mut s = known.sketch();
    let put = |to: &mut String, from: &str| if !from.is_empty() { *to = from.into() };
    put(&mut s.seat, &pass.seat);
    put(&mut s.from.gate, &pass.from.gate);
    put(&mut s.from.terminal, &pass.from.terminal);
    put(&mut s.to.terminal, &pass.to.terminal);
    if s.code.is_empty() { s.code = pass.code.clone() }
    s.boards = pass.boards.or(s.boards);
    if !pass.logo.is_empty() { s.logo = pass.logo.clone() }
    s
}

// ------------------------------------------------------------------- the file

fn n16(b: &[u8], at: usize) -> Option<usize> { Some(usize::from(u16::from_le_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?))) }
fn n32(b: &[u8], at: usize) -> Option<usize> { usize::try_from(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?)).ok() }
/// One file out of a zip, found by the list at its end.
fn unpack(b: &[u8], name: &[u8], most: usize) -> Option<Vec<u8>> {
    let from = b.len().saturating_sub(22 + 65_535);
    let end = b[from..].windows(4).rposition(|w| w == b"PK\x05\x06")? + from;
    let (count, mut at) = (n16(b, end + 10)?.min(MOST_FILES), n32(b, end + 16)?);
    for _ in 0..count {
        if b.get(at..at.checked_add(4)?)? != b"PK\x01\x02" { return None }
        let (flags, how, size, names, more) = (n16(b, at + 8)?, n16(b, at + 10)?, n32(b, at + 20)?, n16(b, at + 28)?, n16(b, at + 30)? + n16(b, at + 32)?);
        let start = n32(b, at + 42)?;
        if b.get(at + 46..at + 46 + names)? == name {
            if flags & 1 != 0 || b.get(start..start.checked_add(4)?)? != b"PK\x03\x04" { return None }
            let data = start + 30 + n16(b, start + 26)? + n16(b, start + 28)?;
            let packed = b.get(data..data.checked_add(size)?)?;
            let mut out = vec![];
            let more = most as u64 + 1;
            match how { 0 => packed.take(more).read_to_end(&mut out), 8 => flate2::read::DeflateDecoder::new(packed).take(more).read_to_end(&mut out), _ => return None }.ok()?;
            return (out.len() <= most).then_some(out);
        }
        at += 46 + names + more;
    }
    None
}

// ----------------------------------------------------------- understanding it

/// Apple's semantic tags, for the whole pass or beside a single field.
fn tagged(v: &Value, pass: &Value) -> Option<Sketch> {
    let mut all: Vec<&Value> = v.get("semantics").into_iter().collect();
    for k in ["headerFields", "primaryFields", "secondaryFields", "auxiliaryFields", "backFields"] {
        all.extend(pass.get(k).and_then(Value::as_array).into_iter().flatten().take(50).filter_map(|f| f.get("semantics")));
    }
    let get = |k: &str| all.iter().find_map(|s| s.get(k));
    let short = |k: &str| text(get(k)).chars().take(20).collect::<String>();
    let airport = |k: &str| airports::airport(&short(k)).map(|a| a.code).unwrap_or_default();
    let company = short("airlineCode");
    let number = airports::number(&short("flightCode"), &company).or_else(|| airports::number(&short("flightNumber"), &company)).unwrap_or_default();
    let from = Stop { terminal: short("departureTerminal"), gate: short("departureGate"), ..Stop::new(airport("departureAirportCode")) };
    let to = Stop { terminal: short("destinationTerminal"), gate: String::new(), ..Stop::new(airport("destinationAirportCode")) };
    if number.is_empty() && from.code.is_empty() { return None }
    // By the clock at the airport. The original times are those of the booking, and a delay is often taken back.
    let there = |a: &str, b: &str, s: &Stop| time(get(a).or_else(|| get(b))).map(|t| t.1.filter(|_| s.airport().is_some()).map_or(t.0, |m| zones::local(m, &s.zone())));
    let (a, b) = (there("originalDepartureDate", "currentDepartureDate", &from), there("originalArrivalDate", "currentArrivalDate", &to));
    let boards = time(get("originalBoardingDate").or_else(|| get("currentBoardingDate"))).and_then(|t| t.1.or_else(|| zones::moment(t.0, &from.zone())));
    let seat = get("seats").and_then(Value::as_array).and_then(|s| s.first()).map(|s| { let n = text(s.get("seatNumber")); if n.is_empty() || n.bytes().any(|b| b.is_ascii_digit()) { n } else { text(s.get("seatRow")) + &n } }).unwrap_or_default().chars().take(20).collect();
    let minute = |t: i64| (t.rem_euclid(DAY) / 60) as i32;
    Some(Sketch { number, from, to, day: a.map(|t| t.div_euclid(DAY)), leaves: a.map(minute), lands: b.map(minute), lands_on: b.map(|t| t.div_euclid(DAY)), boards, code: tidy(&short("confirmationNumber")), travellers: vec![], seat, ..Sketch::default() })
}
fn tidy(code: &str) -> String { code.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_uppercase() }

/// The text in the square code, laid out by IATA with everything at its place. Of several flights the first.
fn printed(m: &str, now: i64) -> Option<Sketch> {
    if !m.is_ascii() || m.len() < 58 || !m.starts_with('M') || !m.as_bytes()[1].is_ascii_digit() { return None }
    let at = |a: usize, b: usize| m[a..b].trim();
    let number = airports::number(at(39, 44), at(36, 39))?;
    let (from, to) = (airports::airport(at(30, 33))?, airports::airport(at(33, 36))?);
    // The day of the year, and the year in which it is nearest.
    let nth = at(44, 47).parse::<i64>().ok().filter(|n| (1..=366).contains(n));
    let today = now.div_euclid(DAY * 1000);
    let year = zones::date(today).0;
    let day = nth.and_then(|n| (year - 1..=year + 1).map(|y| zones::days(y, 1, 1) + n - 1).min_by_key(|d| (d - today).abs()));
    let seat = at(48, 52).trim_start_matches('0');
    let seat = if seat.bytes().any(|b| b.is_ascii_digit()) && seat.bytes().all(|b| b.is_ascii_alphanumeric()) { seat.to_string() } else { String::new() };
    Some(Sketch { number, from: Stop::new(from.code), to: Stop::new(to.code), day, code: tidy(at(23, 30)), seat, ..Sketch::default() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const NOW: i64 = 1_798_000_000_000; // 23 December 2026
    fn zip(files: &[(&str, &[u8])], packed: bool) -> Vec<u8> {
        let (mut out, mut list) = (vec![], vec![]);
        for (name, data) in files {
            let body = if packed { let mut e = flate2::write::DeflateEncoder::new(vec![], flate2::Compression::default()); e.write_all(data).unwrap(); e.finish().unwrap() } else { data.to_vec() };
            let how = if packed { 8u16 } else { 0 };
            let mut shared = vec![];
            shared.extend(20u16.to_le_bytes()); shared.extend(0u16.to_le_bytes()); shared.extend(how.to_le_bytes()); shared.extend([0; 8]);
            shared.extend((body.len() as u32).to_le_bytes()); shared.extend((data.len() as u32).to_le_bytes()); shared.extend((name.len() as u16).to_le_bytes()); shared.extend(0u16.to_le_bytes());
            let start = out.len() as u32;
            out.extend(b"PK\x03\x04"); out.extend(&shared); out.extend(name.as_bytes()); out.extend(&body);
            list.extend(b"PK\x01\x02"); list.extend(20u16.to_le_bytes()); list.extend(&shared); list.extend([0; 10]); list.extend(start.to_le_bytes()); list.extend(name.as_bytes());
        }
        let start = out.len() as u32;
        out.extend(&list); out.extend(b"PK\x05\x06"); out.extend([0; 4]); out.extend([files.len() as u8, 0, files.len() as u8, 0]); out.extend((list.len() as u32).to_le_bytes()); out.extend(start.to_le_bytes()); out.extend([0; 2]);
        out
    }
    fn code() -> String {
        let s = format!("M1{:<20}E{:<7}FRALIS{:<3}{:<5}013Y014C0007 100", "RIVERA/ALEX", "EXMPL1", "ZZ", "0214");
        assert_eq!(s.len(), 60);
        s
    }
    const TAGS: &str = r#""semantics":{"airlineCode":"ZZ","flightNumber":214,"departureAirportCode":"FRA","destinationAirportCode":"LIS","departureGate":"B42","departureTerminal":"1","originalDepartureDate":"2027-01-13T16:45+01:00","currentDepartureDate":"2027-01-13T17:10+01:00","originalArrivalDate":"2027-01-13T18:50+00:00","originalBoardingDate":"2027-01-13T16:10+01:00","seats":[{"seatRow":"14","seatNumber":"C"}],"confirmationNumber":"exmpl1"}"#;

    #[test]
    fn a_pass_with_tags_and_one_with_only_a_code() {
        let json = format!(r#"{{"boardingPass":{{"transitType":"PKTransitTypeAir"}},{TAGS}}}"#);
        for packed in [true, false] {
            let s = read(&zip(&[("icon.png", b"x"), ("pass.json", json.as_bytes())], packed), NOW).unwrap();
            let f = s.flight().unwrap();
            assert_eq!((f.number.as_str(), f.from.code.as_str(), f.to.code.as_str(), f.from.gate.as_str(), f.from.terminal.as_str(), f.seat.as_str(), f.code.as_str()), ("ZZ214", "FRA", "LIS", "B42", "1", "14C", "EXMPL1"));
            assert_eq!((f.leaves_at().1, f.lands_at().1, (f.arrives - f.departs) / 60_000, f.boards.map(|b| (f.departs - b) / 60_000)), (16 * 60 + 45, 18 * 60 + 50, 185, Some(35)));
        }
        let json = format!(r#"{{"boardingPass":{{}},"barcodes":[{{"message":"{}"}}]}}"#, code());
        let s = read(&zip(&[("pass.json", json.as_bytes())], true), NOW).unwrap();
        assert_eq!((s.number.as_str(), s.from.code.as_str(), s.to.code.as_str(), s.seat.as_str(), s.code.as_str(), s.day, s.leaves), ("ZZ214", "FRA", "LIS", "14C", "EXMPL1", Some(zones::days(2027, 1, 13)), None));
    }
    #[test]
    fn its_picture_comes_along() {
        use badge::tests::{mark, picture};
        let json = format!(r#"{{"boardingPass":{{}},{TAGS}}}"#);
        let of = |files: &[(&str, &[u8])]| { let mut f = vec![("pass.json", json.as_bytes())]; f.extend(files); read(&zip(&f, true), NOW).unwrap() };
        let (good, wide) = (picture(58, 58, mark), picture(320, 100, mark));
        let s = of(&[("logo.png", &wide), ("icon.png", b"broken"), ("icon@2x.png", &good)]);
        assert!(!s.logo.is_empty() && s.flight().unwrap().sketch().logo == s.logo);
        assert!(of(&[("logo.png", &wide), ("icon@2x.png", b"broken")]).logo.is_empty() && of(&[]).logo.is_empty());
        let known = Flight { logo: Logo::default(), ..s.flight().unwrap() };
        assert_eq!(onto(&s, &known).logo, s.logo);
    }
    #[test]
    fn what_is_no_pass_for_a_flight() {
        let of = |json: &str| read(&zip(&[("pass.json", json.as_bytes())], true), NOW);
        assert!(of("{}").is_none() && of("[").is_none() && of(r#"{"boardingPass":7,"semantics":[]}"#).is_none());
        assert!(of(&format!(r#"{{"boardingPass":{{"transitType":"PKTransitTypeTrain"}},{TAGS}}}"#)).is_none());
        assert!(read(&zip(&[("other.json", b"{}")], true), NOW).is_none() && read(b"", NOW).is_none() && read(b"PK\x05\x06", NOW).is_none());
        // A small file that would fill the memory.
        let bomb = zip(&[("pass.json", &vec![b' '; 40 << 20])], true);
        assert!(bomb.len() < 100_000 && read(&bomb, NOW).is_none());
    }
    #[test]
    fn damaged_in_every_place() {
        let json = format!(r#"{{"boardingPass":{{}},{TAGS},"barcode":{{"message":"{}"}}}}"#, code());
        let good = zip(&[("a", b"b"), ("pass.json", json.as_bytes())], true);
        for i in 0..good.len() {
            let _ = read(&good[..i], NOW);
            for x in [0, 1, 0x7f, 0xff] { let mut b = good.clone(); b[i] = x; let _ = read(&b, NOW); }
        }
        let c = code();
        for i in 0..c.len() { let _ = printed(&c[..i], NOW); for x in ["\0", " ", "9", "é"] { let _ = printed(&format!("{}{x}{}", &c[..i], &c[i + 1..]), NOW); } }
    }
}
