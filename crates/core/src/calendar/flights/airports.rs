//! Airports and airlines by their codes, from the tables beside this file; see README.md there.

use crate::zones::plain;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq)]
pub struct Airport { pub code: &'static str, pub city: &'static str, /// Empty where the city says it all.
    pub name: &'static str, /// Two letters.
    pub country: &'static str, pub at: (f64, f64), pub zone: &'static str }
impl Airport {
    /// "London Heathrow", "Munich".
    pub fn called(&self) -> String {
        // "Frankfurt Main" of Frankfurt am Main has the city in it already.
        let first = self.city.split(' ').next().unwrap_or_default();
        if self.name.is_empty() { self.city.into() } else if self.name.split(' ').next() == Some(first) { self.name.into() } else { format!("{} {}", self.city, self.name) }
    }
}

fn all() -> &'static [Airport] {
    static ALL: OnceLock<Vec<Airport>> = OnceLock::new();
    ALL.get_or_init(|| include_str!("airports.tsv").lines().filter_map(|l| {
        let mut f = l.split('\t');
        let mut next = || f.next();
        Some(Airport { code: next()?, city: next()?, name: next()?, country: next()?, at: (next()?.parse().ok()?, next()?.parse().ok()?), zone: next()? })
    }).collect())
}
/// By its three letters.
pub fn airport(code: &str) -> Option<&'static Airport> { let c = code.trim().to_ascii_uppercase(); all().binary_search_by(|a| a.code.cmp(c.as_str())).ok().map(|i| &all()[i]) }
/// Where a city has several, the one that most flights go to.
const BIG: &str = "ATL AMS BKK BCN PEK EZE BOG ORD CPH DFW DEN DEL DOH DXB DUB FRA GVA CAN HAM HEL HKG IAH IST CGK JNB KUL LIS LHR LAX MAD MNL MEX MIA MXP MUC JFK OSL CDG FCO GIG SCL GRU ICN PVG SIN ARN SYD TPE HND YYZ VIE WAW IAD ZRH YUL BRU BUD OTP AUH NBO SFO SEA BER KIX NGO BHX MAN";
/// What can be meant by a code or the beginning of a name, the likeliest first. For a field where one is typed.
pub fn search(text: &str, most: usize) -> Vec<&'static Airport> {
    let t = plain(text);
    if t.is_empty() { return vec![] }
    let mut found: Vec<(u8, &Airport)> = all().iter().filter_map(|a| {
        let (city, name) = (plain(a.city), plain(a.name));
        let rank = if a.code.eq_ignore_ascii_case(&t) { 0 } else if city == t { 1 } else if city.starts_with(&t) { 2 } else if name.starts_with(&t) { 3 } else if t.len() > 2 && plain(&a.called()).contains(&t) { 4 } else { return None };
        Some((rank, a))
    }).collect();
    found.sort_by_key(|f| (f.0, !BIG.contains(f.1.code)));
    found.into_iter().take(most).map(|f| f.1).collect()
}
/// The one airport that this name means, or none if it could be several.
pub fn named(text: &str) -> Option<&'static Airport> {
    // "Frankfurt (FRA)"
    if let Some(a) = text.split(['(', ')']).skip(1).step_by(2).find_map(airport) { return Some(a) }
    let t = plain(text);
    let t = t.trim_end_matches(" airport").trim_end_matches(" international");
    if t.len() < 3 { return None }
    let mut same = all().iter().filter(|a| plain(a.city) == t || plain(a.name) == t || plain(&a.called()) == t);
    same.next().filter(|_| same.next().is_none())
}
/// In kilometres, as the crow flies.
pub fn distance(a: &Airport, b: &Airport) -> f64 {
    let (p, q) = (a.at.0.to_radians(), b.at.0.to_radians());
    let h = ((q - p) / 2.).sin().powi(2) + p.cos() * q.cos() * ((b.at.1 - a.at.1).to_radians() / 2.).sin().powi(2);
    12_742. * h.sqrt().min(1.).asin()
}
/// Whether passports are looked at in between. Within the Schengen area they usually are not.
pub fn border(a: &Airport, b: &Airport) -> bool {
    const SCHENGEN: [&str; 29] = ["AT", "BE", "BG", "CH", "CZ", "DE", "DK", "EE", "ES", "FI", "FR", "GR", "HR", "HU", "IS", "IT", "LI", "LT", "LU", "LV", "MT", "NL", "NO", "PL", "PT", "RO", "SE", "SI", "SK"];
    a.country != b.country && !(SCHENGEN.contains(&a.country) && SCHENGEN.contains(&b.country))
}

/// Code, name, and the colour where there is one.
fn airlines() -> impl Iterator<Item = (&'static str, &'static str, Option<&'static str>)> { include_str!("airlines.tsv").lines().filter_map(|l| { let mut l = l.split('\t'); Some((l.next()?, l.next()?, l.next())) }) }
pub fn airline(code: &str) -> Option<&'static str> { airlines().find(|l| l.0 == code).map(|l| l.1) }
/// As 0xRRGGBB.
pub(super) fn colour(code: &str) -> Option<u32> { airlines().find(|l| l.0 == code).and_then(|l| u32::from_str_radix(l.2?, 16).ok()) }
/// "LH 0506", or "506" with "LH" beside it, as "LH506".
pub fn number(raw: &str, airline: &str) -> Option<String> {
    let clean = |s: &str| s.chars().filter(|c| !c.is_whitespace() && !matches!(c, '-' | '.' | '/')).collect::<String>().to_ascii_uppercase();
    let (t, a) = (clean(raw), clean(airline));
    if t.len() > 8 || !t.is_ascii() { return None }
    let code = |c: &str| c.len() == 2 && c.bytes().all(|b| b.is_ascii_alphanumeric()) && c.bytes().any(|b| b.is_ascii_alphabetic());
    let count = |n: &str| {
        let (d, end) = n.split_at(n.find(|c: char| !c.is_ascii_digit()).unwrap_or(n.len()));
        let d = d.trim_start_matches('0');
        ((1..=4).contains(&d.len()) && end.len() <= 1 && end.bytes().all(|b| b.is_ascii_alphabetic())).then(|| format!("{d}{end}"))
    };
    if t.len() > 2 && code(&t[..2]) { if let Some(n) = count(&t[2..]) { return Some(format!("{}{n}", &t[..2])) } }
    if code(&a) { count(&t).map(|n| format!("{a}{n}")) } else { None }
}
/// "LH 506"
pub fn shown(number: &str) -> String { if number.len() > 2 && number.is_ascii() { format!("{} {}", &number[..2], &number[2..]) } else { number.into() } }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::zones::zone;
    #[test]
    fn the_tables_are_whole() {
        assert_eq!(all().len(), include_str!("airports.tsv").lines().count());
        for w in all().windows(2) { assert!(w[0].code < w[1].code) }
        for a in all() { assert!(a.code.len() == 3 && a.country.len() == 2 && zone(a.zone).is_some() && a.at.0.abs() <= 90. && a.at.1.abs() <= 180., "{a:?}") }
        for (c, n, x) in airlines() { assert!(c.len() == 2 && !n.is_empty() && x.is_none_or(|x| x.len() == 6 && colour(c).is_some()), "{c}") }
        assert_eq!(airlines().count(), include_str!("airlines.tsv").lines().count());
        for (c, z) in [("FRA", "Europe/Berlin"), ("JFK", "America/New_York"), ("PVR", "America/Mexico_City"), ("CUN", "America/Cancun"), ("URC", "Asia/Shanghai"), ("PHX", "America/Phoenix"), ("KEF", "Atlantic/Reykjavik"), ("LPA", "Atlantic/Canary"), ("BNE", "Australia/Brisbane")] { assert_eq!(airport(c).unwrap().zone, z, "{c}") }
        assert!(airport("XXQ").is_none() && airport("").is_none());
    }
    #[test]
    fn names_and_numbers() {
        assert_eq!(airport("lhr").unwrap().called(), "London Heathrow");
        assert_eq!(search("fra", 3)[0].code, "FRA");
        assert_eq!(search("são paulo", 9)[0].city, "São Paulo");
        assert_eq!((named("Munich").unwrap().code, named("Paris (CDG)").unwrap().code), ("MUC", "CDG"));
        assert!(named("London").is_none() && named("").is_none());
        for (raw, a, want) in [("LH 506", "", Some("LH506")), ("lh0506", "", Some("LH506")), ("506", "LH", Some("LH506")), ("0007", "BA", Some("BA7")), ("U2 8123", "", Some("U28123")), ("3U8888", "", Some("3U8888")), ("BA123A", "", Some("BA123A")), ("506", "", None), ("LH", "", None), ("LH50612", "", None), ("", "LH", None), ("ÄÖ12", "LH", None), ("0000", "LH", None)] { assert_eq!(number(raw, a).as_deref(), want, "{raw}") }
        assert_eq!((shown("LH506").as_str(), airline("LH"), airline("ZZ1")), ("LH 506", Some("Lufthansa"), None));
        let d = distance(airport("FRA").unwrap(), airport("JFK").unwrap());
        assert!((6100. ..6300.).contains(&d), "{d}");
        let far = |a, b| border(airport(a).unwrap(), airport(b).unwrap());
        assert!(!far("FRA", "MUC") && !far("FRA", "MAD") && far("FRA", "LHR") && far("JFK", "LHR"));
    }
}
