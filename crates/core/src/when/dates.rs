//! A date with or without its year: "25 jan 2027", "jan 25, 2027", "25.1.2027", "1/25/2027", "2027-01-25". Which number is the month
//! goes by the region of the user, and where both could be it is not guessed: a date that is wrong is worse than one that is not read.

use chrono::{Datelike, NaiveDate};
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order { Unknown, Day, Month, Year }
use Order::*;
static ORDER: AtomicU8 = AtomicU8::new(0);
/// By the region of a language such as "en-US". Without one named, a region is only taken from languages that all write it one way.
fn order_of(locale: &str) -> Order {
    let mut parts = locale.split(['-', '_', '.', '@']);
    let language = parts.next().unwrap_or_default().to_lowercase();
    let has = |l: &str, x: &str| l.split(' ').any(|r| r == x);
    match parts.find(|p| p.len() == 2).map(str::to_uppercase) {
        Some(r) if has("US PH PR GU VI AS MP UM FM MH PW", &r) => Month,
        Some(r) if has("CN JP KR KP TW HU LT MN BT ZA", &r) => Year,
        // Both ways are usual there.
        Some(r) if r == "CA" => Unknown,
        Some(_) => Day,
        None if has("ja ko zh hu lt mn", &language) => Year,
        None if language == "en" || language.is_empty() || language == "c" => Unknown,
        None => Day,
    }
}
/// Said once when the app starts.
pub fn set_region(locale: &str) { ORDER.store(order_of(locale) as u8, Relaxed) }
pub(super) fn order() -> Order { [Unknown, Day, Month, Year][ORDER.load(Relaxed) as usize & 3] }

/// How much stands for a date.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Where { /// Somewhere in the line of an event, where "1/2" can belong to the title and "9.30" is a time.
    Event, /// In the line of a flight, where "9.30" is one still.
    Flight, /// In a field for a day.
    Field }

pub(super) struct Found { pub day: NaiveDate, /// How many words it took.
    pub used: usize, /// The year was said.
    pub year: bool }

fn made(y: i32, m: u32, d: u32) -> Option<NaiveDate> { NaiveDate::from_ymd_opt(y, m, d).filter(|_| (1900..2200).contains(&y)) }
/// The next time that there is this day.
fn next(today: NaiveDate, m: u32, d: u32) -> Option<NaiveDate> { made(today.year(), m, d).filter(|d| *d >= today).or_else(|| made(today.year() + 1, m, d)) }
fn digits(s: &str) -> bool { !s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit()) }
/// "25", "25.", "1st", "1er", "1º"
fn nth(s: &str) -> Option<u32> {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    if end > 2 || !matches!(&s[end..], "" | "." | "st" | "nd" | "rd" | "th" | "er" | "e" | "o" | "º" | "°" | "ª" | ".º") { return None }
    s[..end].parse().ok()
}
pub(super) fn year(s: &str) -> Option<i32> { if s.len() == 4 && digits(s) { s.parse().ok().filter(|y| (1900..2200).contains(y)) } else { None } }

fn in_digits(s: &str, today: NaiveDate, at: Where, order: Order) -> Option<(NaiveDate, bool)> {
    let by = s.chars().find(|c| !c.is_ascii_digit()).filter(|c| matches!(c, '.' | '/' | '-'))?;
    let end = by == '.' && s.ends_with('.');
    let p: Vec<&str> = s[..s.len() - usize::from(end)].split(by).collect();
    if !p.iter().all(|x| digits(x)) { return None }
    let n = |i: usize| p[i].parse::<u32>().unwrap_or(0);
    // The day first or the month, where only one of them can be, or the region says so.
    let either = |make: &dyn Fn(u32, u32) -> Option<NaiveDate>| {
        let (day, month) = (make(n(1), n(0)), make(n(0), n(1)));
        match (day, month) {
            (Some(a), Some(b)) if a != b => match (by, order) { ('.', Day | Unknown) | (_, Day) => Some(a), ('.', _) | (_, Unknown) => None, (_, Month) => Some(b), (_, Year) => (p.len() == 2).then_some(b) },
            (a, b) => a.or(b),
        }
    };
    match p.len() {
        3 if p[0].len() == 4 => Some((made(n(0) as i32, n(1), n(2))?, true)),
        3 if p[0].len() < 3 && p[1].len() < 3 => {
            let y = match p[2].len() { 4 => n(2) as i32, 2 if by != '-' && matches!(order, Day | Month) => 2000 + n(2) as i32, _ => return None };
            Some((either(&|m, d| made(y, m, d))?, true))
        }
        2 if p.iter().all(|x| x.len() < 3) && match by { '/' => at != Where::Event, '.' => at == Where::Field || end && order == Day, _ => false } => Some((either(&|m, d| next(today, m, d))?, false)),
        _ => None,
    }
}
/// At the beginning of these words.
pub(super) fn at_the_start(w: &[&str], today: NaiveDate, at: Where, order: Order) -> Option<Found> {
    // "25. 1. 2027"
    for used in (1..=w.len().min(3)).rev() {
        if !w[..used - 1].iter().all(|x| x.ends_with('.') && digits(&x[..x.len() - 1])) { continue }
        if let Some((day, year)) = in_digits(&w[..used].concat(), today, at, order) { return Some(Found { day, used, year }) }
    }
    let skip = |i: usize| i + usize::from(w.get(i).is_some_and(|x| matches!(*x, "de" | "del" | "of")));
    let second = skip(1);
    let (a, b) = (*w.first()?, *w.get(second)?);
    let (d, m) = match (nth(a), super::month(b)) { (Some(d), Some(m)) => (d, m), _ => (nth(b)?, super::month(a)?) };
    let third = skip(second + 1);
    if let Some(y) = w.get(third).and_then(|x| year(x)) { return Some(Found { day: made(y, m, d)?, used: third + 1, year: true }) }
    Some(Found { day: next(today, m, d)?, used: second + 1, year: false })
}

/// Somebody meant a day with this, whether there is one or not: "30.2.2027", "31 june", "1/2/2027".
pub(super) fn meant(w: &[&str]) -> bool {
    match w {
        [x] => { let p: Vec<&str> = x.split(['.', '/', '-']).collect(); p.len() == 3 && p.iter().all(|x| digits(x)) && (p[0].len() == 4 || p[2].len() == 4) }
        [a, b] => nth(a).is_some() && super::month(b).is_some() || super::month(a).is_some() && nth(b).is_some(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{super::{day_from, english_from}, *};
    fn at(y: i32, m: u32, d: u32) -> NaiveDate { NaiveDate::from_ymd_opt(y, m, d).unwrap() }
    /// A Tuesday.
    fn today() -> NaiveDate { at(2026, 12, 29) }
    fn say(code: &str, region: &str, typed: &str, kind: Where) -> Option<NaiveDate> { let t = english_from(typed, code); day_from(&t.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>(), today(), kind, order_of(region)) }

    #[test]
    fn dates_with_a_year_in_every_language() {
        let want = Some(at(2028, 1, 25));
        for (code, region, all) in [
            ("en", "en-US", &["25 Jan 2028", "Jan 25, 2028", "January 25 2028", "january 25th, 2028", "the 25th of January 2028", "Tue 25 Jan 2028", "Tuesday, January 25, 2028", "1/25/2028", "01/25/2028", "1/25/28", "1-25-2028"][..]),
            ("en", "en-GB", &["25 Jan 2028", "25/1/2028", "25/01/28", "25-01-2028", "25.1.2028", "Tuesday 25 January 2028"]),
            ("es-419", "es-MX", &["25 ene 2028", "25 de enero de 2028", "25 enero 2028", "mar 25 ene 2028", "martes, 25 de enero de 2028", "25/1/2028"]),
            ("es-ES", "es-ES", &["25 ene 2028", "25 de enero de 2028", "el 25 de enero del 2028", "25/01/2028", "25-1-2028"]),
            ("pt-BR", "pt-BR", &["25 jan 2028", "25 de janeiro de 2028", "25 de jan. de 2028", "terça-feira, 25 de janeiro de 2028", "25/01/2028"]),
            ("fr", "fr-FR", &["25 janv. 2028", "25 janvier 2028", "le 25 janvier 2028", "mar. 25 janv. 2028", "mardi 25 janvier 2028", "25/01/2028"]),
            ("de", "de-DE", &["25. Jan 2028", "25. Januar 2028", "25 Januar 2028", "Di, 25. Jan 2028", "Dienstag, 25. Januar 2028", "am 25.1.2028", "25.1.2028", "25.01.2028", "25.1.28", "25. 1. 2028", "25/1/2028"]),
            ("it", "it-IT", &["25 gen 2028", "25 gennaio 2028", "mar 25 gen 2028", "martedì 25 gennaio 2028", "25/1/2028"]),
            ("zh-Hans", "zh-CN", &["2028年1月25日", "2028年1月25号", "2028/1/25", "2028.1.25", "2028年1月25日 周二"]),
            ("zh-Hant", "zh-TW", &["2028年1月25日", "2028/01/25", "2028年1月25日 週二"]),
            ("ja", "ja-JP", &["2028年1月25日", "2028/1/25", "2028年1月25日 火曜日", "2028年1月25日(火)"]),
            ("ko", "ko-KR", &["2028년 1월 25일", "2028. 1. 25.", "2028.1.25", "2028년 1월 25일 화요일"]),
        ] { for t in all.iter().chain(&["2028-01-25"]) { assert_eq!(say(code, region, t, Where::Field), want, "{code} {region}: {t:?} is {:?}", english_from(t, code)) } }
        // The first day has a form of its own in some.
        for (code, t) in [("fr", "1er janvier 2028"), ("it", "1° gennaio 2028"), ("pt-BR", "1º de janeiro de 2028"), ("en", "jan 1st, 2028")] { assert_eq!(say(code, "fr-FR", t, Where::Field), Some(at(2028, 1, 1)), "{t}") }
    }
    /// Whatever Ugot writes as a day can be typed again.
    #[test]
    fn every_day_as_ugot_writes_it() {
        use chrono::Locale::*;
        for (code, locale) in [("en", en_US), ("es-419", es_MX), ("es-ES", es_ES), ("pt-BR", pt_BR), ("fr", fr_FR), ("de", de_DE), ("it", it_IT), ("zh-Hans", zh_CN), ("zh-Hant", zh_TW), ("ja", ja_JP), ("ko", ko_KR)] {
            let file = match code { "es-419" | "es-ES" => "es", c => c };
            let all: serde_json::Value = if code == "en" { serde_json::json!({}) } else { serde_json::from_str(&std::fs::read_to_string(format!("{}/lang/{file}.json", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap() };
            for n in (0..366).step_by(5) {
                let d = at(2028, 1, 1) + chrono::Duration::days(n);
                for pattern in ["%-d %b %Y", "%A %-d %B %Y", "%a %-d %b"] {
                    let own = all[pattern].as_str().unwrap_or(pattern);
                    let mut t = d.format_localized(own, locale).to_string();
                    if !pattern.contains("%Y") { t += " 2028" }
                    if (d.month(), d.day()) == (2, 29) { continue }
                    assert_eq!(say(code, "", &t, Where::Field), Some(d), "{code}: {t:?} is {:?}", english_from(&t, code));
                }
            }
        }
    }
    #[test]
    fn what_the_region_decides() {
        for (region, want) in [("de-DE", Some(at(2027, 2, 1))), ("en-US", Some(at(2027, 1, 2))), ("es-US", Some(at(2027, 1, 2))), ("en-CA", None), ("en", None), ("", None), ("ja-JP", None), ("de", Some(at(2027, 2, 1)))] { assert_eq!(say("en", region, "1/2/2027", Where::Field), want, "{region}") }
        for (region, t, want) in [("en-US", "1/2", Some(at(2027, 1, 2))), ("ja-JP", "1/2", Some(at(2027, 1, 2))), ("fr-FR", "1/2", Some(at(2027, 2, 1))), ("de-DE", "1.2.", Some(at(2027, 2, 1))), ("de-DE", "1.2", Some(at(2027, 2, 1))), ("en-US", "1.2.2027", None), ("en-CA", "1/2", None),
            // Only one of the two can be the month.
            ("en-CA", "13/1/2027", Some(at(2027, 1, 13))), ("de-DE", "1/25/2027", Some(at(2027, 1, 25))), ("ja-JP", "27/1/25", None), ("", "27-01-25", None), ("en-GB", "05-01-27", None)] { assert_eq!(say("en", region, t, Where::Field), want, "{region}: {t}") }
    }
    #[test]
    fn what_is_no_day() {
        for t in ["", "25 jan 27", "25 jan 14", "32 jan 2027", "29 feb 2027", "30.2.2027", "13/13/2027", "wed 25 jan 2028", "25 jan 2027 foo", "25 jan 0207", "25 jan 20277", "14:00", "9", "2027", "jan 2027", "in 3 hours", "tomorrow 9:00", "2027-1", "25-1", "1/2/3/4", "25 jan 2027 26 jan 2027", "2027-01-25-01", "99.99.9999", "é/1/2027"] { assert_eq!(say("en", "en-GB", t, Where::Field), None, "{t}") }
        for (t, d) in [("today", 0), ("tomorrow", 1), ("tue", 7), ("fri", 3), ("next fri", 3), ("in 2 weeks", 14), ("3 days", 3), ("24 dec", 360), ("29 dec", 0), ("28 dec", 364), ("28 dec 2026", -1), ("29 feb 2028", 427)] { assert_eq!(say("en", "en-GB", t, Where::Field), Some(today() + chrono::Duration::days(d)), "{t}") }
        // In the title of an event these are something else.
        for t in ["1/2", "9.10", "1.5"] { assert_eq!(say("en", "en-GB", t, Where::Event), None, "{t}") }
    }
}
