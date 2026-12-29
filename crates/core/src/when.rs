//! Times as people type them: "tomorrow 9", "in 3 hours", "fri", "24 dec 14:30",
//! and with a place: "tomorrow morning singapore time", "fri 9am PST".

mod dates;
mod words;
pub use dates::{set_region, Where};
use crate::format::local;
use crate::zones::{self, Zone};
use dates::Order;
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};

/// When a morning begins: for the user's own list, and for mail to someone at work.
pub const EARLY: u32 = 8;
pub const AT_WORK: u32 = 9;

/// A time that was understood.
#[derive(Clone, Debug, PartialEq)]
pub struct When { pub at: i64, /// Where the clock hangs, if a place was named.
    pub zone: Option<Zone>, /// Why there are several to choose from.
    pub ask: Option<String> }

/// All that was typed can mean; nothing when it is not understood. `theirs`: whose time "their time" is.
pub fn find(typed: &str, now: i64, theirs: Option<&Zone>, morning: u32) -> Vec<When> { let mut all = find_any(typed, now, theirs, morning); all.retain(|w| w.at > now); all }
/// Also a day that is over, if its year was said.
pub fn find_any(typed: &str, now: i64, theirs: Option<&Zone>, morning: u32) -> Vec<When> {
    let text = english(typed);
    let w: Vec<&str> = text.split(' ').filter(|w| !w.is_empty()).collect();
    if let Some(at) = at_home(&w, now, morning) { return vec![When { at, zone: None, ask: None }] }
    // The longest name first, so that "new york" is not "york".
    for len in (1..=w.len().min(6)).rev() {
        for start in (0..=w.len() - len).rev() {
            let name = w[start..start + len].join(" ");
            let found = match name.as_str() {
                "their time" | "theirs" | "for them" | "su hora" => zones::Found { zones: theirs.cloned().into_iter().collect(), ask: None },
                "my time" | "local time" | "for me" | "here" | "mi hora" => match at_home(&[&w[..start], &w[start + len..]].concat(), now, morning) { Some(at) => return vec![When { at, zone: None, ask: None }], None => continue },
                n => zones::find(n),
            };
            if found.zones.is_empty() { continue }
            let (mut before, mut after) = (w[..start].to_vec(), w[start + len..].to_vec());
            while before.last().is_some_and(|w| matches!(*w, "in" | "a" | "at" | "from" | "for" | "time" | "de" | "en" | "hora" | "hour" | "the")) { before.pop(); }
            while after.first().is_some_and(|w| matches!(*w, "time" | "timezone" | "tz" | "hours" | "hora")) { after.remove(0); }
            before.extend(after);
            // Only a place: the next morning there.
            if before.is_empty() { before.push("morning") }
            let out: Vec<When> = found.zones.into_iter().filter_map(|z| Some(When { at: parse_at(&before, now, z.clock(now), &|t| z.moment(t), morning)?, zone: Some(z), ask: found.ask.clone() })).collect();
            if !out.is_empty() { return out }
        }
    }
    vec![]
}
/// In the user's own time. Always ahead of `now`; `None` when it is not a time, or one that is over.
pub fn parse(typed: &str, now: i64) -> Option<i64> {
    let text = english(typed);
    at_home(&text.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>(), now, EARLY).filter(|t| *t > now)
}
/// The same with a morning of one's choice, and also a day that is over if its year was said.
pub fn parse_from(typed: &str, now: i64, morning: u32) -> Option<i64> { let text = english(typed); at_home(&text.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>(), now, morning) }
/// The day that is meant where only a day is asked for: "24 dec", "25.1.2027", "in 2 weeks". Nothing that names an hour, and nothing that
/// could be another day as well.
pub fn day(typed: &str, now: i64, at: Where) -> Option<NaiveDate> { let text = english(typed); day_from(&text.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>(), local(now).date_naive(), at, dates::order()) }
fn day_from(w: &[&str], today: NaiveDate, at: Where, order: Order) -> Option<NaiveDate> {
    let w = bare(w);
    if let Some((n, unit)) = counted(&w) {
        let days = match unit { "d" | "day" | "days" => 1, "w" | "week" | "weeks" => 7, "month" | "months" => 30, _ => 0 };
        if days > 0 { return today.checked_add_signed(Duration::days(n * days)) }
    }
    let s = sense(&w, today, false, EARLY, at, order)?;
    // "Fri" on a Friday is the next one.
    s.day.filter(|_| s.clock.is_none() || s.weekend).map(|d| if !s.fixed && d == today { d + Duration::days(7) } else { d })
}
/// These one or two words were meant as a day, even if there is none like that.
pub fn meant_as_day(words: &str) -> bool { let t = english(words); dates::meant(&t.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>()) }
/// When today began.
pub fn midnight(now: i64) -> i64 { let d = local(now).date_naive().and_time(NaiveTime::MIN); Local.from_local_datetime(&d).earliest().map_or(now, |t| t.timestamp_millis()) }
fn at_home(w: &[&str], now: i64, morning: u32) -> Option<i64> {
    // An hour that the change to summer time skips is taken as the next.
    let ms = |t: NaiveDateTime| Local.from_local_datetime(&t).earliest().or_else(|| Local.from_local_datetime(&(t + Duration::hours(1))).earliest()).map(|t| t.timestamp_millis());
    parse_at(w, now, local(now).naive_local(), &ms, morning)
}

/// Small letters without accents, one form for "9 a.m.", and the few Spanish words that times are made of.
pub fn english(typed: &str) -> String { english_from(typed, ugot_core::lang::now().code) }
fn english_from(typed: &str, code: &str) -> String {
    let mut t = format!(" {} ", zones::plain(&words::eastern(typed)));
    // What English says goes everywhere, but "am" is no morning in German, nor "mar" a March in Italian.
    if !code.starts_with("en") { t = words::european(&t, code) }
    for (from, to) in [(" a.m. ", " am "), (" p.m. ", " pm "), ("a.m. ", "am "), ("p.m. ", "pm "), (" de la manana ", " am "), (" de la tarde ", " pm "), (" de la noche ", " pm "), (" por la manana ", " morning "), (" por la tarde ", " afternoon "), (" por la noche ", " evening "),
        (" the day after tomorrow ", " overmorrow "), (" day after tomorrow ", " overmorrow "), (" pasado manana ", " overmorrow "), (" manana ", " tomorrow "), (" hoy ", " today "), (" esta tarde ", " today afternoon "), (" esta noche ", " tonight "), (" mediodia ", " noon "), (" dentro de ", " in "), (" en ", " in "), (" el fin de semana ", " weekend "), (" fin de semana ", " weekend "), (" a las ", " at "), (" a la una ", " at 1 "), (" hora de ", " in "),
        (" lunes ", " monday "), (" martes ", " tuesday "), (" miercoles ", " wednesday "), (" jueves ", " thursday "), (" viernes ", " friday "), (" sabado ", " saturday "), (" domingo ", " sunday "), (" el proximo ", " next "), (" proximo ", " next "), (" la proxima semana ", " next week "), (" proxima semana ", " next week "),
        (" enero ", " january "), (" febrero ", " february "), (" marzo ", " march "), (" abril ", " april "), (" mayo ", " may "), (" junio ", " june "), (" julio ", " july "), (" agosto ", " august "), (" septiembre ", " september "), (" octubre ", " october "), (" noviembre ", " november "), (" diciembre ", " december "),
        (" horas ", " hours "), (" hora ", " hour "), (" minutos ", " minutes "), (" dias ", " days "), (" semanas ", " weeks "), (" semana ", " week "), (" meses ", " months "), (" mes ", " month "), (" dia ", " day "), (" minuto ", " minute "), (" in un ", " in a "), (" in una ", " in a "), (" una hour ", " an hour "), (" utc +", " utc+"), (" utc -", " utc-"), (" gmt +", " gmt+"), (" gmt -", " gmt-"), ("+ ", "+")] { t = t.replace(from, to) }
    for d in ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday", "next"] { t = t.replace(&format!(" el {d} "), &format!(" {d} ")) }
    for m in ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"] { t = t.replace(&format!(" de {m} "), &format!(" {m} ")) }
    // Only right after a number, or "9 amsterdam" would be one too.
    let mut out: Vec<String> = vec![];
    for w in t.split_whitespace() {
        match out.last_mut() { Some(l) if matches!(w, "am" | "pm") && l.ends_with(|c: char| c.is_ascii_digit()) => l.push_str(w), _ => out.push(w.into()) }
    }
    out.join(" ")
}

fn time(w: &str, sure: bool, morning: u32) -> Option<NaiveTime> {
    let named = match w { "noon" | "midday" => Some(12), "morning" => Some(morning), "afternoon" => Some(14), "evening" => Some(18), "tonight" | "night" => Some(20), _ => None };
    if let Some(h) = named { return NaiveTime::from_hms_opt(h, 0, 0) }
    let (digits, half) = if let Some(d) = w.strip_suffix("am") { (d, Some(0)) } else if let Some(d) = w.strip_suffix("pm") { (d, Some(12)) } else { (w, None) };
    let (h, m) = digits.split_once([':', '.']).unwrap_or((digits, "0"));
    let (mut h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    match half {
        Some(add) => { if !(1..=12).contains(&h) { return None } h = h % 12 + add }
        None if !sure && digits == w && !w.contains([':', '.']) => return None,
        // Nobody means three at night by "fri 3".
        None if (1..=5).contains(&h) && !w.starts_with('0') && !w.contains([':', '.']) => h += 12,
        None => {}
    }
    NaiveTime::from_hms_opt(h, m, 0)
}
fn starts(w: &str, name: &str) -> bool { w.len() >= 3 && name.starts_with(w) }
fn weekday(w: &str) -> Option<i64> { ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"].iter().position(|d| starts(w, d)).map(|d| d as i64) }
fn month(w: &str) -> Option<u32> {
    ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"].iter().position(|d| starts(w, d)).map(|m| m as u32 + 1)
}

fn bare<'a>(w: &[&'a str]) -> Vec<&'a str> { w.iter().copied().filter(|w| !matches!(*w, "at" | "on" | "this" | "oclock" | "o'clock" | "the")).collect() }
struct Sense { day: Option<NaiveDate>, clock: Option<NaiveTime>, /// Not only the name of a weekday.
    fixed: bool, year: bool, weekend: bool }
/// What the words say, or nothing if one of them says nothing.
fn sense(w: &[&str], today: NaiveDate, at: bool, morning: u32, place: Where, order: Order) -> Option<Sense> {
    let (mut day, mut clock, mut fixed, mut year, mut dated, mut weekend, mut named, mut i) = (None::<NaiveDate>, None, false, false, false, false, None, 0);
    let ahead = |d: i64| (d - today.weekday().num_days_from_monday() as i64).rem_euclid(7);
    while i < w.len() {
        let next = w.get(i + 1).copied().unwrap_or("");
        let mut used = 1;
        if day.is_none() && w[i] == "today" { (day, fixed) = (Some(today), true) }
        else if day.is_none() && (matches!(w[i], "tmr" | "tmrw") || starts(w[i], "tomorrow")) { (day, fixed) = (Some(today + Duration::days(1)), true) }
        else if day.is_none() && w[i] == "overmorrow" { (day, fixed) = (Some(today + Duration::days(2)), true) }
        else if day.is_none() && w[i] == "next" && next == "week" { (day, fixed, used) = (Some(today + Duration::days(match ahead(0) { 0 => 7, d => d })), true, 2) }
        else if day.is_none() && w[i] == "next" && weekday(next).is_some() { let d = ahead(weekday(next)?); (day, fixed, used) = (Some(today + Duration::days(if d == 0 { 7 } else { d })), true, 2) }
        else if day.is_none() && w[i] == "weekend" { (day, fixed, weekend) = (Some(today + Duration::days(match ahead(5) { 0 => 7, d => d })), true, clock.is_none()); clock = clock.or(NaiveTime::from_hms_opt(9, 0, 0)) }
        // "Next mon in the morning".
        else if w[i] == "in" && next == "morning" { clock = Some(time("morning", true, morning)?); used = 2 }
        // "El 25 de enero"
        else if w[i] == "el" && next.starts_with(|c: char| c.is_ascii_digit()) && !fixed {}
        // Beside a date its weekday is only checked below.
        else if let (None, Some(d), true) = (named, weekday(w[i]), day.is_none() || year || fixed) { named = Some(d); if day.is_none() { day = Some(today + Duration::days(ahead(d))) } }
        else if let (false, Some(f)) = (fixed, dates::at_the_start(&w[i..], today, place, order)) { (day, fixed, used, year, dated) = (Some(f.day), true, f.used, f.year, true) }
        // "Tue 25 Jan 2028" where the weekday comes in between, as in Japan.
        else if let (Some(d), false, true, Some(y)) = (day, year, dated, dates::year(w[i])) { (day, year) = (Some(NaiveDate::from_ymd_opt(y, d.month(), d.day())?), true) }
        else if let (None, Some(t)) = (clock, time(w[i], day.is_some() || at, morning)) { clock = Some(t) }
        else if clock.is_none() && day.is_none() && w[i].chars().all(|c| c.is_ascii_digit()) && w.len() > i + 1 { clock = Some(time(w[i], true, morning)?) }
        else { return None }
        i += used;
    }
    if named.is_some_and(|n| day.is_some_and(|d| i64::from(d.weekday().num_days_from_monday()) != n)) { return None }
    Some(Sense { day, clock, fixed, year, weekend })
}

/// `n`: what the clock shows there now. `ms`: the moment at which it shows a time.
fn parse_at(w: &[&str], now: i64, n: NaiveDateTime, ms: &dyn Fn(NaiveDateTime) -> Option<i64>, morning: u32) -> Option<i64> {
    let at = w.contains(&"at");
    let w = bare(w);
    if w.is_empty() { return None }
    if let Some(t) = span(&w, now, n, ms, morning) { return (t > now).then_some(t) }
    let today = n.date();
    let Sense { day, clock, fixed, year, .. } = sense(&w, today, at, morning, Where::Event, dates::order())?;
    let ms = |d: NaiveDate| ms(d.and_time(clock.or(NaiveTime::from_hms_opt(morning, 0, 0))?));
    let t = match day {
        // Only a time: today, or tomorrow if that has passed.
        None => ms(today).filter(|t| *t > now).or_else(|| ms(today + Duration::days(1))),
        Some(d) if fixed => ms(d),
        // "Fri" on a Friday means the next one, unless a time later today was given.
        Some(d) => ms(d).filter(|t| *t > now && (d != today || clock.is_some())).or_else(|| ms(d + Duration::days(7))),
    }?;
    (year || t > now && t < now + 5 * 366 * 86_400_000).then_some(t)
}

/// "in 3 hours", "2d", "in a week": how many of what.
fn counted<'a>(w: &[&'a str]) -> Option<(i64, &'a str)> {
    let w = if *w.first()? == "in" { &w[1..] } else { w };
    let first = *w.first()?;
    let cut = first.find(|c: char| !c.is_ascii_digit()).unwrap_or(first.len());
    match (first, w.len()) {
        ("a" | "an" | "one", 2) => Some((1, w[1])),
        (_, 1) if cut > 0 && cut < first.len() => Some((first[..cut].parse().ok()?, &first[cut..])),
        (_, 2) if cut == first.len() => Some((first.parse().ok()?, w[1])),
        _ => None,
    }.filter(|c| (1..=2000).contains(&c.0))
}
fn span(w: &[&str], now: i64, n: NaiveDateTime, ms: &dyn Fn(NaiveDateTime) -> Option<i64>, early: u32) -> Option<i64> {
    let (count, unit) = counted(w)?;
    let morning = |days: i64| ms((n.date() + Duration::days(days)).and_hms_opt(early, 0, 0)?);
    match unit {
        "m" | "min" | "mins" | "minute" | "minutes" => Some(now + count * 60_000),
        "h" | "hr" | "hrs" | "hour" | "hours" => Some(now + count * 3_600_000),
        "d" | "day" | "days" => morning(count),
        "w" | "week" | "weeks" => morning(count * 7),
        "month" | "months" => morning(count * 30),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// What the app gives as examples has to work when it is typed.
    #[test]
    fn the_examples_of_every_language() {
        let now = Local.with_ymd_and_hms(2026, 12, 16, 10, 30, 0).unwrap().timestamp_millis();
        let hour = |code: &str, typed: &str, theirs| { let text = english_from(typed, code); let r = find(&text, now, theirs, EARLY); assert!(!r.is_empty(), "{code}: {typed:?} is {text:?}"); r[0].at };
        for (code, file) in [("es-419", include_str!("../../core/lang/es.json")), ("pt-BR", include_str!("../../core/lang/pt-BR.json")), ("fr", include_str!("../../core/lang/fr.json")), ("de", include_str!("../../core/lang/de.json")), ("it", include_str!("../../core/lang/it.json")),
            ("zh-Hans", include_str!("../../core/lang/zh-Hans.json")), ("zh-Hant", include_str!("../../core/lang/zh-Hant.json")), ("ja", include_str!("../../core/lang/ja.json")), ("ko", include_str!("../../core/lang/ko.json"))] {
            let all: serde_json::Value = serde_json::from_str(file).unwrap();
            let said = |k: &str| all[k].as_str().unwrap_or_else(|| panic!("{code} lacks {k:?}")).to_string();
            let split = |s: &str| s.trim_end_matches('…').split([',', '、', '，', '·']).map(|x| x.trim().to_string()).collect::<Vec<_>>();
            let typed = said("Or type a time: tomorrow 9, fri 14:00, in 3 hours…");
            // The first is after the colon, which is also in "14:00".
            let (_, list) = typed.split_once([':', '：']).unwrap();
            let same: Vec<i64> = split(list).iter().map(|t| hour(code, t, None)).collect();
            assert_eq!(same, ["tomorrow 9", "fri 14:00", "in 3 hours"].map(|t| hour("en", t, None)), "{code}: {typed}");
            for (k, english) in [("tomorrow morning Singapore time, fri 9am PST, in 2 hours…", ["tomorrow morning singapore time", "fri 9am pst", "in 2 hours"]), ("mon 8:30 madrid · 24 dec 14:00 · 9:00 UTC+5:30", ["mon 8:30 madrid", "24 dec 14:00", "9:00 utc+5:30"])] {
                assert_eq!(split(&said(k)).iter().map(|t| hour(code, t, None)).collect::<Vec<_>>(), english.map(|t| hour("en", t, None)), "{code}: {}", said(k));
            }
            // Also the presets that can have a key of their own.
            for k in ["in 1 hour", "in 3 hours", "tonight", "tomorrow", "tomorrow 14:00", "weekend", "monday", "next week", "in 1 month"] { assert_eq!(hour(code, &said(k), None), hour("en", k, None), "{code}: {}", said(k)) }
        }
    }
    #[test]
    fn times_as_typed() {
        // A Wednesday.
        let now = Local.with_ymd_and_hms(2026, 12, 16, 10, 30, 0).unwrap().timestamp_millis();
        let is = |typed: &str, want: &str| assert_eq!(parse(typed, now).map(|t| crate::format::local(t).format("%m-%d %H:%M").to_string()).as_deref(), Some(want), "{typed}");
        for (typed, want) in [
            ("tomorrow 9", "12-17 09:00"), ("tomorrow", "12-17 08:00"), ("tom 9:15", "12-17 09:15"), ("tomorrow at 9 pm", "12-17 21:00"), ("9 tomorrow", "12-17 09:00"), ("tomorrow evening", "12-17 18:00"),
            ("in 3 hours", "12-16 13:30"), ("3h", "12-16 13:30"), ("in 45 min", "12-16 11:15"), ("in an hour", "12-16 11:30"), ("2 days", "12-18 08:00"), ("in a week", "12-23 08:00"),
            ("fri", "12-18 08:00"), ("Friday 14:00", "12-18 14:00"), ("fri 3", "12-18 15:00"), ("wed", "12-23 08:00"), ("wed 16:00", "12-16 16:00"), ("wed 9:00", "12-23 09:00"), ("next mon", "12-21 08:00"), ("next week", "12-21 08:00"),
            ("weekend", "12-19 09:00"), ("tonight", "12-16 20:00"), ("18:00", "12-16 18:00"), ("at 9", "12-17 09:00"), ("noon", "12-16 12:00"),
            ("24 dec", "12-24 08:00"), ("dec 24 14:30", "12-24 14:30"), ("5 jan 9am", "01-05 09:00"), ("2027-01-05", "01-05 08:00"),
        ] { is(typed, want) }
        for no in ["", "9", "hello", "today 9", "25:00", "tomorrow banana", "32 dec", "in 0 hours", "13pm", "in", "next", "2020-01-01"] { assert_eq!(parse(no, now), None, "{no}") }
    }

    /// 2026-12-16 10:30 in Mexico City, which stays at UTC−6 all year.
    const NOW: i64 = 1_797_438_600_000;
    fn there(typed: &str, now: i64, theirs: Option<&Zone>) -> Vec<String> {
        find(typed, now, theirs, AT_WORK).iter().map(|w| match &w.zone { Some(z) => format!("{} {}", z.clock(w.at).format("%m-%d %H:%M"), z.name), None => "here".into() }).collect()
    }
    #[test]
    fn places_as_people_name_them() {
        for (typed, want) in [
            ("tomorrow morning singapore time", "12-18 09:00 Singapore"), ("fri 9am PST", "12-18 09:00 Los Angeles (US Pacific time)"), ("next monday 8:30 in madrid", "12-21 08:30 Madrid"), ("9am in new york", "12-17 09:00 New York"),
            ("tomorrow 9 am amsterdam", "12-17 09:00 Amsterdam"), ("tue 9:00 in singapore", "12-22 09:00 Singapore"), ("monday 14:00 tokyo", "12-21 14:00 Tokyo"), ("tomorrow at 3pm in san francisco", "12-17 15:00 San Francisco"),
            ("friday 10am london time", "12-18 10:00 London"), ("fri 10 cet", "12-18 10:00 Berlin (Central European time)"), ("9am spain", "12-17 09:00 Madrid (Spain)"), ("fri 16:00 japan", "12-18 16:00 Tokyo (Japan)"),
            ("9:30 utc+5:30", "12-17 09:30 UTC+5:30"), ("tomorrow 9am UTC +8", "12-18 09:00 UTC+8"), ("mon 9am gmt-3", "12-21 09:00 UTC−3"), ("12:00 utc", "12-17 12:00 UTC"), ("fri 9am +08:00", "12-18 09:00 UTC+8"),
            ("mañana 9am Ciudad de México", "12-17 09:00 Mexico City"), ("mañana por la mañana en Madrid", "12-17 09:00 Madrid"), ("el lunes a las 10 hora de Bogotá", "12-21 10:00 Bogota"), ("viernes 9 am en São Paulo", "12-18 09:00 Sao Paulo"), ("5 de enero 9:00 en Nueva York", "01-05 09:00 Nueva York"), ("pasado mañana 9:00 en París", "12-18 09:00 Paris"),
            ("guadalajara mexico fri 9am", "12-18 09:00 Guadalajara, Mexico"), ("fri 9am portland, maine", "12-18 09:00 Portland, Maine"), ("9am madrid spain", "12-17 09:00 Madrid"), ("fri 9am la", "12-18 09:00 LA"), ("singapore", "12-17 09:00 Singapore"), ("in 2 days in seoul", "12-19 09:00 Seoul"), ("fri 9 port-au-prince", "12-18 09:00 Port-au-Prince"),
            ("fri 9am las vegas", "12-18 09:00 Las Vegas"), ("fri noon kathmandu", "12-18 12:00 Kathmandu"), ("fri 9 in Zürich", "12-18 09:00 Zurich"), ("9am tomorrow EST", "12-17 09:00 New York (US Eastern time)"), ("24 dec 14:30 buenos aires", "12-24 14:30 Buenos Aires"), ("fri 9am nyc", "12-18 09:00 NYC"),
        ] { assert_eq!(there(typed, NOW, None), [want], "{typed}") }
        for typed in ["in 2 hours", "fri 9am", "tomorrow morning my time", "mañana a las 9", "9 de la mañana"] { assert_eq!(there(typed, NOW, None), ["here"], "{typed}") }
        for typed in ["fri 9am narnia", "fri 9am in", "tomorrow morning xst", "singapore madrid", "9am utc+25", "25:00 madrid", "fri 9am their time", "time", "fri 9am london ontario", "hello singapore"] { assert!(there(typed, NOW, None).is_empty(), "{typed}: {:?}", there(typed, NOW, None)) }
    }
    #[test]
    fn asks_when_it_can_be_several() {
        for (typed, n, first) in [("fri 9am CST", 3, "Chicago (US Central time)"), ("fri 9am IST", 3, "Kolkata (India time)"), ("fri 9am bst", 2, "London (British Summer Time)"), ("fri 9am usa", 7, "New York"), ("fri 9am mexico", 5, "Mexico City"), ("fri 9am in Brasil", 4, "Sao Paulo"), ("fri 9am australia time", 5, "Sydney"),
            ("fri 9am san jose", 2, "San José, California"), ("fri 9am georgia", 2, "Georgia, US"), ("fri 9am texas", 2, "Chicago (most of Texas)")] {
            let all = find(typed, NOW, None, AT_WORK);
            assert!(all.len() == n && all.iter().all(|w| w.ask.is_some()) && all[0].zone.as_ref().unwrap().name.starts_with(first), "{typed}: {:?}", all.iter().map(|w| &w.zone.as_ref().unwrap().name).collect::<Vec<_>>());
        }
        assert_eq!(find("fri 9am mexico", NOW, None, AT_WORK)[0].ask.as_deref(), Some("Mexico has several time zones"));
    }
    #[test]
    fn their_time_and_every_name_in_the_tables() {
        let z = Zone::fixed(480).unwrap();
        assert_eq!(there("tomorrow 9am their time", NOW, Some(&z)), ["12-18 09:00 UTC+8"]);
        zones::tests::every_line_works();
    }
    #[test]
    fn clocks_change_between_now_and_then() {
        // From winter to summer time, both ways, and across the date line.
        let utc = |typed: &str| { let w = find(typed, NOW, None, AT_WORK).remove(0); (chrono::DateTime::from_timestamp_millis(w.at).unwrap().format("%Y-%m-%d %H:%M").to_string(), w.zone.unwrap(), w.at) };
        assert_eq!(utc("5 jan 9am new york").0, "2027-01-05 14:00");
        assert_eq!(utc("5 jul 9am new york").0, "2027-07-05 13:00");
        assert_eq!(utc("5 jul 9am EST").0, "2027-07-05 13:00");
        assert_eq!(utc("5 jul 9am sydney").0, "2027-07-04 23:00");
        assert_eq!(utc("5 jan 9am sydney").0, "2027-01-04 22:00");
        // 2:30 does not exist in New York on that night; it is then 3:30.
        assert_eq!(utc("14 mar 2:30 new york").0, "2027-03-14 07:30");
        let (_, z, at) = utc("5 jul 9am new york");
        assert_eq!((z.offset(NOW), z.offset(at)), (-300, -240));
        let (a, b) = (utc("fri 9am auckland"), utc("fri 9am honolulu"));
        assert_eq!((b.2 - a.2) / 3_600_000, 23);
    }
}
