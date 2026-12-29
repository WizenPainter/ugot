//! "LH 506 14 jan", "flight BA 178 friday", "U2 8123 tomorrow LTN-BCN 13:25 16:35".

use super::{airports::{self, airport}, Sketch, Stop};
use crate::{calendar::days, when, zones::plain};

const FLIGHT: &[&str] = &["flight", "flights", "flug", "vol", "vuelo", "voo", "volo", "航班", "便", "フライト", "항공편"];
const FROM: &[&str] = &["from", "von", "de", "desde", "da", "ab"];
const TO: &[&str] = &["to", "nach", "a", "à", "para", "hacia", "->", "→", "-", "–", ">"];

/// `None` when it is no flight. The day is that of the departure; without one it is left for the user.
pub fn read(text: &str, now: i64) -> Option<Sketch> {
    if text.len() > 500 { return None }
    // Between two airports "LH 71" is a flight as well.
    let route = |w: &str| w.split_once(['-', '–', '/', '→']).is_some_and(|(a, b)| [a, b].iter().all(|x| x.len() == 3 && x.bytes().all(|b| b.is_ascii_uppercase()) && airport(x).is_some()));
    if let Some(s) = one(text, now) { return Some(s) }
    if text.split_whitespace().any(route) { one(&format!("flight {text}"), now) } else { None }
}
fn one(text: &str, now: i64) -> Option<Sketch> {
    let mut w: Vec<&str> = text.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).collect();
    let said = w.iter().position(|x| FLIGHT.contains(&plain(x).as_str()) || FLIGHT.contains(x));
    if let Some(i) = said { w.remove(i); }
    let mut s = Sketch::default();
    // "AM 10" and "at 1000" are times and words, so without "flight" the airline has to be in capitals and the number long.
    let sure = |code: &str, n: &str| airports::airline(&code.to_ascii_uppercase()).is_some() && (said.is_some() || n.chars().filter(char::is_ascii_digit).count() > 2 && code.chars().all(|c| !c.is_ascii_lowercase()));
    let (at, long) = (0..w.len()).find_map(|i| {
        let t = w[i];
        if t.is_ascii() && t.len() > 2 && !t.contains([':', '.', '/', '-']) {
            // In one word there is no doubt, unless it is "2h30".
            if let Some(n) = airports::number(t, "") { if airports::airline(&n[..2]).is_some() && (n.len() > 4 || said.is_some()) && !(t.as_bytes()[0].is_ascii_digit() && t.len() < 6) { s.number = n; return Some((i, 1)) } }
        }
        let n = w.get(i + 1)?;
        // "room B2 100"
        let code = i == 0 || said.is_some() || t.bytes().all(|b| b.is_ascii_alphabetic());
        if t.len() == 2 && code && n.as_bytes()[0].is_ascii_digit() && sure(t, n) { s.number = airports::number(n, t)?; return Some((i, 2)) }
        None
    })?;
    w.drain(at..at + long);

    let code = |x: &str, any: bool| (x.len() == 3 && x.is_ascii() && (any || x.bytes().all(|b| b.is_ascii_uppercase()))).then(|| airport(x)).flatten();
    // "FRA-GRU"
    if let Some((i, a, b)) = w.iter().enumerate().find_map(|(i, x)| { let (a, b) = x.split_once(['-', '–', '/', '>', '→'])?; Some((i, code(a, true)?, code(b.trim_start_matches('>'), true)?)) }) { (s.from, s.to) = (Stop::new(a.code), Stop::new(b.code)); w.remove(i); }
    else if let Some((from, to, a, b)) = names(&w).or_else(|| { let c: Vec<(usize, &str)> = w.iter().enumerate().filter_map(|(i, x)| code(x, false).map(|a| (i, a.code))).collect(); let [a, b] = c[..] else { return None }; Some((a.0, b.0 + 1, a.1, b.1)) }) {
        (s.from, s.to) = (Stop::new(a), Stop::new(b));
        w.drain(from..to);
    }

    // The day comes out first, or its year would be a time.
    w.truncate(60);
    let day = take_day(&mut w, now);
    let mut times = vec![];
    let mut later = None;
    let all = std::mem::take(&mut w);
    let mut i = 0;
    while i < all.len() {
        let (t, next) = (all[i], all.get(i + 1).map(|x| x.to_lowercase()));
        // "1:25 pm"
        let half = next.filter(|n| matches!(n.as_str(), "am" | "pm"));
        let joined = half.as_ref().map(|h| format!("{t}{h}"));
        if let Some(d) = ["+1", "+2", "-1"].iter().position(|p| *p == t) { later = Some([1, 2, -1][d]) }
        else if let Some((m, d)) = joined.as_deref().and_then(clock) { times.push(m); later = later.or(d); i += 1 }
        else if let Some((m, d)) = clock(t) { times.push(m); later = later.or(d) }
        else if let Some(((a, _), (b, d))) = t.split_once(['-', '–']).and_then(|(a, b)| Some((clock(a)?, clock(b)?))) { times.extend([a, b]); later = later.or(d) }
        else if !(matches!(t, "-" | "–" | "→" | "->") && !times.is_empty()) { w.push(t) }
        i += 1;
    }
    (s.leaves, s.lands) = (times.first().copied(), times.get(1).copied());
    s.day = day.map(|d| i64::from(days::number(d)) - i64::from(days::number(chrono::NaiveDate::default())));
    // A second day, or numbers of which nobody knows what they mean. Without a day they can be one that was not understood.
    let other = take_day(&mut w.clone(), now).is_some_and(|d| Some(d) != day);
    // "25 jan 28": the year, or the hour.
    let number = w.iter().any(|x| x.starts_with(|c: char| c.is_ascii_digit()) && x.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '/' | '-')));
    if other || number || day.is_none() && w.iter().any(|x| x.chars().any(char::is_numeric)) { s.unread = w.join(" ").chars().take(60).collect() }
    s.lands_on = s.day.zip(later).map(|(d, n)| d + n);
    Some(s)
}
/// The longest run of words that is a day.
fn take_day(w: &mut Vec<&str>, now: i64) -> Option<chrono::NaiveDate> {
    let (a, n, day) = (1..=w.len().min(7)).rev().find_map(|n| (0..=w.len() - n).find_map(|a| Some((a, n, when::day(&w[a..a + n].join(" "), now, when::Where::Flight)?))))?;
    w.drain(a..a + n);
    Some(day)
}
/// "from Munich to Frankfurt": which words it takes, and the codes.
fn names(w: &[&str]) -> Option<(usize, usize, &'static str, &'static str)> {
    let mid = (1..w.len().saturating_sub(1)).filter(|i| TO.contains(&w[*i].to_lowercase().as_str()));
    let named = |x: &[&str]| { let t = x.join(" "); airport(&t).filter(|_| t.len() == 3).or_else(|| airports::named(&t)).map(|a| a.code) };
    mid.take(20).find_map(|m| {
        let (n, a) = (1..=m.min(4)).rev().find_map(|n| Some((n, named(&w[m - n..m])?)))?;
        let (k, b) = (1..=(w.len() - m - 1).min(4)).rev().find_map(|k| Some((k, named(&w[m + 1..=m + k])?)))?;
        let from = m - n;
        Some((from - usize::from(from > 0 && FROM.contains(&w[from - 1].to_lowercase().as_str())), m + k + 1, a, b))
    })
}
/// "13:25", "13h25", "1:25pm", "9am", "05:50+1": the minute of the day, and on which day after.
fn clock(t: &str) -> Option<(i32, Option<i64>)> {
    let t = t.to_ascii_lowercase();
    let (t, day) = match t.split_once('+') { Some((t, d)) => (t.to_string(), Some(d.parse::<i64>().ok().filter(|d| (1..=2).contains(d))?)), None => (t, None) };
    let (d, pm) = if let Some(d) = t.strip_suffix("pm") { (d, Some(true)) } else if let Some(d) = t.strip_suffix("am") { (d, Some(false)) } else { (t.as_str(), None) };
    let (h, m) = match d.split_once([':', 'h']) { Some((h, m)) if m.len() == 2 => (h, m), None if pm.is_some() => (d, "0"), _ => return None };
    let (h, m): (i32, i32) = (h.parse().ok()?, m.parse().ok()?);
    let h = match pm { Some(p) if (1..=12).contains(&h) => h % 12 + if p { 12 } else { 0 }, None if (0..24).contains(&h) => h, _ => return None };
    (0..60).contains(&m).then_some((h * 60 + m, day))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::zones;
    use chrono::{Local, TimeZone};
    /// Monday, 4 January 2027, at noon.
    fn now() -> i64 { Local.with_ymd_and_hms(2027, 1, 4, 12, 0, 0).unwrap().timestamp_millis() }
    fn see(t: &str) -> Option<(String, String, Option<i64>, Option<i32>, Option<i32>)> {
        read(t, now()).map(|s| (s.number, format!("{}{}", s.from.code, s.to.code), s.day.map(|d| d - zones::days(2027, 1, 4)), s.leaves, s.lands))
    }
    #[test]
    fn a_short_number_between_two_airports() {
        let s = read("LH 71 14 jan FRA-GRU 22:05 5:50", 1_798_000_000_000).unwrap();
        assert_eq!((s.number.as_str(), s.from.code.as_str(), s.to.code.as_str(), s.leaves), ("LH71", "FRA", "GRU", Some(1325)));
        assert!(read("LH 71 14 jan", 1_798_000_000_000).is_none());
    }
    #[test]
    fn as_people_type_them() {
        for (t, number, way, day, leaves, lands) in [
            ("LH 506 14 jan", "LH506", "", Some(10), None, None), ("flight BA 178 friday", "BA178", "", Some(4), None, None), ("lh506 tomorrow", "LH506", "", Some(1), None, None),
            ("U2 8123 tomorrow LTN-BCN 13:25 16:35", "U28123", "LTNBCN", Some(1), Some(805), Some(995)), ("LH 506 FRA GRU 14 jan 22:05-05:50+1", "LH506", "FRAGRU", Some(10), Some(1325), Some(350)),
            ("flight lh 100 from Munich to FRA fri 9am 10:05 am", "LH100", "MUCFRA", Some(4), Some(540), Some(605)), ("Flug LH 4 morgen", "LH4", "", None, None, None), ("QF1", "", "", None, None, None), ("flight QF1", "QF1", "", None, None, None), ("today EK 0046", "EK46", "", Some(0), None, None),
        ] {
            let got = see(t);
            if number.is_empty() { assert!(got.is_none(), "{t}: {got:?}"); continue }
            // The words of other languages are read when the app speaks them.
            let day = if t.contains("morgen") { got.as_ref().unwrap().2 } else { day };
            assert_eq!(got, Some((number.into(), way.into(), day, leaves, lands)), "{t}");
        }
        assert_eq!(read("LH 506 14 jan FRA-GRU 22:05 05:50+1", now()).unwrap().flight().unwrap().minutes(), 11 * 60 + 45);
    }
    #[test]
    fn the_day_is_never_guessed() {
        use zones::days;
        for (t, day, times) in [("LH 506 2026-12-28", Some(days(2026, 12, 28)), 0), ("LH 506 2026-12-28 FRA-GRU 22:05 5:50", Some(days(2026, 12, 28)), 2), ("LH 506 25 Jan 2028 FRA-GRU 22:05", Some(days(2028, 1, 25)), 1), ("LH 506 Jan 25, 2028 22:05", Some(days(2028, 1, 25)), 1), ("LH 506 25.1.2028", Some(days(2028, 1, 25)), 0),
            ("LH 506 2028年1月25日", Some(days(2028, 1, 25)), 0), ("LH 506 25/13/2027", None, 0), ("LH 506 30 feb 2027 FRA-GRU", None, 0), ("LH 506 1/2/2027", None, 0)] {
            let s = read(t, now()).unwrap();
            assert_eq!((s.day, usize::from(s.leaves.is_some()) + usize::from(s.lands.is_some())), (day, times), "{t}: {s:?}");
            assert_eq!(s.unread.is_empty(), day.is_some(), "{t}: {s:?}");
        }
        let unread = |t| read(t, now()).unwrap().unread;
        assert_eq!(unread("LH 506 25 jan 28"), "28");
        assert_eq!((unread("LH 506 14 jan 16 jan"), unread("LH 506 14 jan with Ana"), unread("LH 506 with Ana")), ("16 jan".into(), String::new(), String::new()));
    }
    #[test]
    fn what_is_no_flight() {
        for t in ["Lunch with Ana tomorrow 1pm", "call at 1000", "AM 10", "be 3 fri", "standup 9:00", "", "flight", "BA", "flight to Munich friday", "2h30 review", "room B2 100", "Q3 2027 plan", "Zürich ✈ ÄÖ 12", "- - -", "flight - 5", "→"] { assert!(see(t).is_none(), "{t}: {:?}", see(t)) }
        read(&"LH506 ".repeat(80), now());
        read(&"é→a ".repeat(100), now());
    }
}
