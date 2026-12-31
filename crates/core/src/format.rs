//! Dates, sizes and addresses as text. No UI, so all of it is tested.

use ugot_core::lang::{self, mark};
use chrono::{DateTime, Datelike, Duration, Local, NaiveTime, TimeZone, Timelike, Weekday};

pub fn local(ms: i64) -> DateTime<Local> { Local.timestamp_millis_opt(ms).single().unwrap_or_default() }

/// A date in the user's language. The pattern is one of those below, and each language has its own order.
pub fn write<Z: TimeZone>(d: &DateTime<Z>, pattern: &'static str) -> String where Z::Offset: std::fmt::Display {
    use chrono::Locale::*;
    let locale = match lang::now().code { "es-419" => es_MX, "es-ES" => es_ES, "pt-BR" => pt_BR, "fr" => fr_FR, "de" => de_DE, "it" => it_IT, "zh-Hans" => zh_CN, "zh-Hant" => zh_TW, "ja" => ja_JP, "ko" => ko_KR, _ => en_US };
    d.format_localized(lang::tr(pattern), locale).to_string()
}
/// The same for a clock somewhere else.
pub fn write_there(t: chrono::NaiveDateTime, pattern: &'static str) -> String { write(&t.and_utc(), pattern) }
pub const WEEKDAY: &str = mark("%a");
pub const DAY: &str = mark("%-d %b");
pub const DAY_AND_YEAR: &str = mark("%-d %b %Y");
pub const LONG: &str = mark("%a %-d %b %Y, %H:%M");
pub const FULL: &str = mark("%A %-d %B %Y, %H:%M:%S (UTC%:z)");
pub const MONTH_AND_YEAR: &str = mark("%B %Y");
pub const SHORT_MONTH_AND_YEAR: &str = mark("%b %Y");
/// In a narrow window. The year stands in what is read aloud.
pub const SHORT_MONTH: &str = "%b";
pub const LONG_DAY: &str = mark("%A %-d %B %Y");
pub const WEEKDAY_AND_DAY: &str = mark("%a %-d %b");
pub const WEEKDAY_AND_TIME: &str = mark("%a %H:%M");
pub const DAY_AND_TIME: &str = mark("%-d %b %H:%M");
pub const WEEKDAY_DAY_AND_TIME: &str = mark("%a %-d %b %H:%M");

/// Whether hours are written as "3:05 PM" instead of "15:05". Only the phone asks for it.
pub static TWELVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The hour on a clock: "15:05", or "3:05 PM".
pub fn hour(t: chrono::NaiveDateTime) -> String {
    if !TWELVE.load(std::sync::atomic::Ordering::Relaxed) { return t.format("%H:%M").to_string() }
    let half = write_there(t, "%p");
    let half = if half.is_empty() { if t.hour() < 12 { "a. m." } else { "p. m." }.into() } else { half };
    let clock = t.format("%-I:%M");
    if matches!(lang::now().code, "ja" | "ko" | "zh-Hans" | "zh-Hant") { format!("{half}{clock}") } else { format!("{clock} {half}") }
}
/// "Thu 17 Dec 15:05".
pub fn day_and_hour(t: chrono::NaiveDateTime) -> String {
    if TWELVE.load(std::sync::atomic::Ordering::Relaxed) { format!("{} {}", write_there(t, WEEKDAY_AND_DAY), hour(t)) } else { write_there(t, WEEKDAY_DAY_AND_TIME) }
}

/// Short, for the list: "14:05", "Tue", "3 Mar", "3 Mar 2024".
pub fn short_date(ms: i64, now: i64) -> String {
    let (d, n) = (local(ms), local(now));
    let days = (n.date_naive() - d.date_naive()).num_days();
    match days {
        0 => d.format("%H:%M").to_string(),
        1..=6 => write(&d, WEEKDAY),
        _ if d.year() == n.year() => write(&d, DAY),
        _ => write(&d, DAY_AND_YEAR),
    }
}
pub fn long_date(ms: i64) -> String { write(&local(ms), LONG) }

/// To the second and with the time zone, for the details of a message.
pub fn full_date(ms: i64) -> String { write(&local(ms), FULL) }

/// For something ahead: "today 18:00", "Fri 08:00", "3 Mar 08:00".
pub fn future_date(ms: i64, now: i64) -> String {
    let (d, n) = (local(ms), local(now));
    match (d.date_naive() - n.date_naive()).num_days() {
        i64::MIN..=0 => t!("today {}", d.format("%H:%M")),
        1 => t!("tomorrow {}", d.format("%H:%M")),
        2..=6 => write(&d, WEEKDAY_AND_TIME),
        _ => write(&d, DAY_AND_TIME),
    }
}

pub fn size(bytes: u64) -> String {
    match bytes {
        0..=1023 => t!("{} B||bytes", bytes),
        1024..=1_048_575 => t!("{} KB", bytes / 1024),
        _ => t!("{} MB", decimal(bytes as f64 / 1_048_576.0)),
    }
}
/// With one place, unless that is a zero, as the language writes it.
fn decimal(n: f64) -> String {
    let s = format!("{n:.1}");
    let s = s.strip_suffix(".0").unwrap_or(&s);
    if matches!(lang::now().code, "es-ES" | "pt-BR" | "fr" | "de" | "it") { s.replace('.', ",") } else { s.into() }
}

/// Choices offered for snooze and send later. Only ever in the future.
pub fn later_choices(now: i64) -> Vec<(&'static str, i64)> {
    let n = local(now);
    let at = |days: i64, hour: u32| {
        let day = n.date_naive() + Duration::days(days);
        Local.from_local_datetime(&day.and_time(NaiveTime::from_hms_opt(hour, 0, 0).unwrap())).earliest().map(|d| d.timestamp_millis())
    };
    let until = |w: Weekday| match (w.num_days_from_monday() as i64 - n.weekday().num_days_from_monday() as i64).rem_euclid(7) { 0 => 7, d => d };
    let mut v = vec![(t!("In an hour"), Some(now + 3_600_000)), (t!("This evening"), at(0, 18)), (t!("Tomorrow morning"), at(1, 8))];
    // On Friday and Saturday "this weekend" is tomorrow or already here.
    if !matches!(n.weekday(), Weekday::Fri | Weekday::Sat | Weekday::Sun) { v.push((t!("This weekend"), at(until(Weekday::Sat), 9))); }
    v.push((t!("Next week"), at(until(Weekday::Mon), 8)));
    v.push((t!("In a month"), at(30, 8)));
    v.into_iter().filter_map(|(l, t)| t.filter(|t| *t > now + 60_000).map(|t| (l, t))).collect()
}

/// The parts between separators, except commas within quoted names, and whether a separator ends each.
fn split_people(s: &str) -> Vec<(&str, bool)> {
    let (mut out, mut from, mut quoted) = (vec![], 0, false);
    for (i, c) in s.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ',' | ';' | '\n' if !quoted => { out.push((&s[from..i], true)); from = i + 1 }
            _ => {}
        }
    }
    out.push((&s[from..], false));
    out
}
fn one_person(s: &str) -> Option<ugot_core::Address> {
    let (name, email) = match (s.rfind('<'), s.rfind('>')) { (Some(i), Some(j)) if i < j => (s[..i].trim().trim_matches(['"', '\'']).trim(), s[i + 1..j].trim()), _ => ("", s.trim()) };
    (!email.is_empty()).then(|| ugot_core::Address::new(if name.eq_ignore_ascii_case(email) { "" } else { name }, email))
}
/// What was typed or pasted as recipients.
pub fn people(s: &str) -> Vec<ugot_core::Address> { split_people(s).into_iter().filter_map(|(p, _)| one_person(p)).collect() }
/// The same as bare addresses.
pub fn addresses(s: &str) -> Vec<String> { people(s).into_iter().map(|a| a.email).collect() }
/// The recipients that are finished while typing, by a separator or a space after a whole address, and the rest.
pub fn complete(s: &str) -> (Vec<ugot_core::Address>, &str) {
    let mut parts = split_people(s);
    let rest = parts.pop().map_or("", |p| p.0);
    let mut done: Vec<_> = parts.into_iter().filter_map(|(p, _)| one_person(p)).collect();
    if rest.ends_with(' ') && !rest.contains('<') && ugot_core::actions::valid_email(rest.trim()) { done.extend(one_person(rest)); return (done, "") }
    // The space after a comma is not typed text.
    (done, if rest.len() == s.len() { rest } else { rest.trim_start() })
}

/// A name from a message, made safe to suggest in a save dialog.
pub fn safe_filename(s: &str) -> String {
    let clean: String = s.chars().map(|c| if c.is_control() || matches!(c, '/' | ':' | '\\' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}') || cfg!(windows) && matches!(c, '<' | '>' | '"' | '|' | '?' | '*') { '_' } else { c }).collect();
    let clean = clean.trim().trim_start_matches('.').trim_end_matches(['.', ' ']);
    if clean.is_empty() { return "attachment".into() }
    // Devices have these names on Windows, with any extension.
    let device = clean.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let device = cfg!(windows) && (["CON", "PRN", "AUX", "NUL"].contains(&device.as_str()) || device.len() == 4 && (device.starts_with("COM") || device.starts_with("LPT")));
    let clean = &if device { format!("_{clean}") } else { clean.to_string() };
    // macOS takes 255 bytes. The end stays, because it tells what the file is.
    if clean.len() <= 200 { return clean.into() }
    let (stem, ext) = clean.rsplit_once('.').filter(|(_, e)| e.len() <= 20).unwrap_or((clean.as_str(), ""));
    let mut cut = 170;
    while !stem.is_char_boundary(cut.min(stem.len())) { cut -= 1 }
    format!("{}{}{ext}", &stem[..cut.min(stem.len())], if ext.is_empty() { "" } else { "." })
}

pub fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.into() } else { s.chars().take(max - 1).chain(['…']).collect() }
}

pub fn prefixed(prefix: &str, subject: &str) -> String {
    let has = subject.get(..prefix.len()).is_some_and(|p| p.eq_ignore_ascii_case(prefix));
    if has { subject.into() } else { format!("{prefix} {subject}") }
}

fn percent_decode(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), vec![], 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        match hex { Some(c) => { out.push(c); i += 3 } None => { out.push(b[i]); i += 1 } }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What a mailto link fills in. A hidden Bcc or an attached file is not honoured, and the rest is only
/// ever shown in a new message.
#[derive(Debug, Default, PartialEq)]
pub struct Mailto { pub to: Vec<String>, pub cc: Vec<String>, pub subject: String, pub body: String }

pub fn mailto(url: &str) -> Mailto {
    let rest = url.split_once(':').map_or("", |r| r.1);
    let (to, query) = rest.split_once('?').unwrap_or((rest, ""));
    let field = |name: &str| query.split('&').filter_map(|p| p.split_once('=')).find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| percent_decode(v)).unwrap_or_default();
    let tidy = |s: String, max: usize| s.chars().filter(|c| !c.is_control() || *c == '\n' || *c == '\t').take(max).collect::<String>();
    let people = |s: String| addresses(&tidy(s, 5000)).into_iter().take(50).collect::<Vec<_>>();
    let mut to = people(percent_decode(to));
    to.extend(people(field("to")));
    Mailto { to, cc: people(field("cc")), subject: tidy(field("subject").replace(['\r', '\n'], " "), 500), body: tidy(field("body").replace("\r\n", "\n"), 50_000) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn t(y: i32, m: u32, d: u32, h: u32) -> i64 { Local.with_ymd_and_hms(y, m, d, h, 0, 0).unwrap().timestamp_millis() }

    #[test]
    fn dates() {
        let now = t(2026, 3, 18, 15);
        assert_eq!(short_date(t(2026, 3, 18, 9), now), "09:00");
        assert_eq!(short_date(t(2026, 3, 17, 23), now), "Tue");
        assert_eq!(short_date(t(2026, 1, 2, 9), now), "2 Jan");
        assert_eq!(short_date(t(2025, 12, 31, 9), now), "31 Dec 2025");
        assert_eq!(future_date(t(2026, 3, 19, 8), now), "tomorrow 08:00");
    }
    #[test]
    fn later_is_always_later() {
        for day in 1..=14 { for h in 0..24 {
            let now = t(2026, 3, day, h);
            let c = later_choices(now);
            assert!(c.iter().all(|(_, x)| *x > now) && c.len() >= 4, "{day} {h} {c:?}");
        } }
        assert!(!later_choices(t(2026, 3, 18, 20)).iter().any(|c| c.0 == "This evening"));
    }
    #[test]
    fn address_lists() {
        assert_eq!(addresses("a@x.com, \"Doe, Jane\" <jane@y.org>; ,b@z.io,"), ["a@x.com", "jane@y.org", "b@z.io"]);
        assert_eq!(addresses("  "), Vec::<String>::new());
        assert_eq!(addresses("\"open <a@b.co>"), ["a@b.co"]);
        let (done, rest) = complete("a@x.com, \"Doe, J\" <j@y.org>; ja");
        assert_eq!((done.len(), done[1].name.as_str(), rest), (2, "Doe, J", "ja"));
        assert_eq!((complete("a@x.com ").0.len(), complete("ana ").0.len(), complete("\"Doe, J").0.len(), complete("Ana <a@x.com").0.len()), (1, 0, 0, 0));
    }
    #[test]
    fn mailto_links() {
        let m = mailto("mailto:a%40x.com,b@y.io?subject=Stop%20it%0d%0aBcc:z&body=one%0D%0Atwo%&bcc=evil@z.io&cc=c@z.io&attach=/etc/passwd");
        assert_eq!((m.to, m.cc), (vec!["a@x.com".to_string(), "b@y.io".into()], vec!["c@z.io".to_string()]));
        assert_eq!((m.subject.as_str(), m.body.as_str()), ("Stop it  Bcc:z", "one\ntwo%"));
        assert_eq!(mailto("mailto:?to=x@y.io&body=a%1b%5bb").to, ["x@y.io"]);
        assert_eq!(mailto("mailto:"), Mailto::default());
    }
    #[test]
    fn filenames() {
        assert_eq!(safe_filename("../../.ssh/config"), "_.._.ssh_config");
        assert_eq!(safe_filename("invoice\u{202e}fdp.app"), "invoice_fdp.app");
        assert_eq!(safe_filename(" .. "), "attachment");
        let long = safe_filename(&format!("{}.pdf.app", "é".repeat(400)));
        assert!(long.len() < 200 && long.ends_with(".app"));
    }
    #[test]
    fn subjects() {
        assert_eq!(prefixed("Re:", "RE: hi"), "RE: hi");
        assert_eq!(prefixed("Re:", "é"), "Re: é");
        assert_eq!([size(12), size(1536), size(1 << 20), size(3 << 19), size((10 << 20) + 9)], ["12 B", "1 KB", "1 MB", "1.5 MB", "10 MB"]);
    }
}
