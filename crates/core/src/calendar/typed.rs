//! An event in one line: "Lunch with Ana tomorrow 1pm 45m", "Call Ken fri 9am singapore time for 30 min". The time
//! may stand anywhere in it. `when` reads that, so it works in every language of the app, and the rest is the title.

use crate::calendar::days::{moment, spot, whole, DAY};
use crate::when::{self, AT_WORK};
use crate::zones::{self, plain, Zone};
use chrono::{Datelike, Weekday};
use crate::now_ms;

#[derive(Clone, Debug, PartialEq)]
pub struct Typed { pub title: String, pub start: i64, pub end: i64, pub all_day: bool, /// Where the clock hangs, if a place was named.
    pub zone: Option<Zone>, /// Why there are several to choose from.
    pub ask: Option<String>, pub repeats: String, /// No time was named, so this is the one that was offered.
    pub offered: bool, /// A length was named.
    pub sized: bool, /// What was meant as the day, it seems, and is none or could be two. The user has to choose one before this is kept.
    pub unread: String }

/// Without a length, in minutes.
pub const USUAL: i32 = 60;
/// The same as the user wants it.
pub fn usual() -> i32 { super::habits::now().length }
const MINUTES: &[&str] = &["m", "min", "mins", "min.", "minute", "minutes", "minuten", "minuti", "minutos", "minuto", "分", "分钟", "分鐘", "분"];
const HOURS: &[&str] = &["h", "hr", "hrs", "hour", "hours", "std", "std.", "stunde", "stunden", "heure", "heures", "hora", "horas", "ora", "ore", "小时", "小時", "時間", "시간"];
const FOR: &[&str] = &["for", "fur", "pendant", "durante", "por", "per", "for a"];
const EVERY: &[&str] = &["every", "each", "jeden", "jede", "jedes", "chaque", "cada", "toda", "todo", "todos", "tous", "ogni", "tutti"];
/// What follows such a word, besides the names of the days.
const EACH: [(&str, &[&str]); 5] = [("FREQ=DAILY", &["day", "tag", "jour", "dia", "giorno", "os dias", "los dias", "les jours", "i giorni"]), ("FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR", &["weekday", "workday", "werktag", "wochentag", "arbeitstag", "jour ouvre", "jour ouvrable", "jour de semaine", "dia laborable", "dia habil", "dia util", "giorno feriale", "giorno lavorativo"]),
    ("FREQ=WEEKLY", &["week", "woche", "semaine", "semana", "settimana"]), ("FREQ=MONTHLY", &["month", "monat", "mois", "mes", "mese"]), ("FREQ=YEARLY", &["year", "jahr", "an", "annee", "ano", "anno"])];
/// The same where no spaces are written.
const EASTERN: [(&str, &str); 22] = [("每个工作日", WORK), ("每個工作日", WORK), ("平日", WORK), ("평일", WORK), ("毎日", "FREQ=DAILY"), ("每天", "FREQ=DAILY"), ("매일", "FREQ=DAILY"), ("毎週", "FREQ=WEEKLY"), ("每週", "FREQ=WEEKLY"), ("每周", "FREQ=WEEKLY"), ("每个星期", "FREQ=WEEKLY"), ("每個星期", "FREQ=WEEKLY"), ("每星期", "FREQ=WEEKLY"), ("매주", "FREQ=WEEKLY"),
    ("毎月", "FREQ=MONTHLY"), ("每个月", "FREQ=MONTHLY"), ("每個月", "FREQ=MONTHLY"), ("每月", "FREQ=MONTHLY"), ("매월", "FREQ=MONTHLY"), ("매달", "FREQ=MONTHLY"), ("毎年", "FREQ=YEARLY"), ("每年", "FREQ=YEARLY")];
const WORK: &str = "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR";
const TO: &[&str] = &["to", "-", "–", "—", "until", "till", "bis", "a", "à", "ate", "alle", "hasta"];

fn eastern(c: char) -> bool { c >= '\u{2e80}' }
/// Words as places in the text. Where nobody writes spaces, each letter is one.
fn words(s: &str) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = vec![];
    let mut last = ' ';
    for (i, c) in s.char_indices() {
        if !c.is_whitespace() { if last.is_whitespace() || eastern(c) || eastern(last) { out.push((i, i + c.len_utf8())) } else if let Some(l) = out.last_mut() { l.1 = i + c.len_utf8() } }
        last = c;
    }
    out
}
fn cut(s: &str, from: usize, to: usize) -> String { [s[..from].trim(), s[to..].trim()].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ") }

/// "45m", "1h30", "1.5h", "2 hours", "half an hour": how many words it takes, the minutes, and whether it may be a clock elsewhere.
fn length(s: &str, w: &[(usize, usize)]) -> Option<(usize, i32, bool)> {
    let word = |i: usize| w.get(i).map(|r| plain(&s[r.0..r.1])).unwrap_or_default();
    let unit = |u: &str| if MINUTES.contains(&u) { Some(1.) } else if HOURS.contains(&u) { Some(60.) } else { None };
    let first = word(0);
    match (first.as_str(), word(1).as_str(), word(2).as_str()) { ("half", "an", "hour") => return Some((3, 30, false)), ("an" | "one", "hour", _) => return Some((2, 60, false)), _ => {} }
    let digits = first.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(first.len());
    let n: f32 = first[..digits].parse().ok().filter(|n| *n > 0. && *n < 1000.)?;
    let rest = &first[digits..];
    if rest.is_empty() {
        // The unit may be several letters of a script without spaces.
        for k in (1..=3).rev() { if let Some(u) = (w.len() > k).then(|| (1..=k).map(word).collect::<String>()).and_then(|u| unit(&u)) { return Some((1 + k, (n * u) as i32, false)) } }
        return None
    }
    if let Some(u) = unit(rest) { return Some((1, (n * u) as i32, u > 1. && digits == rest.len() || rest == "h")) }
    let (_, m) = rest.split_once('h')?;
    let m: i32 = m.trim_end_matches("min").trim_end_matches('m').parse().ok().filter(|m| *m < 60)?;
    Some((1, n as i32 * 60 + m, true))
}

const DAYS: &[&str] = &["d", "day", "days", "tag", "tage", "tagen", "jour", "jours", "dia", "dias", "giorno", "giorni", "日", "天", "일"];
const WEEKS: &[&str] = &["w", "week", "weeks", "woche", "wochen", "semaine", "semaines", "semana", "semanas", "settimana", "settimane", "週間", "週", "周", "주"];
/// A length alone, from minutes to weeks: "25 min", "3 hours", "2 days".
pub fn minutes(text: &str) -> Option<i32> {
    let w = words(text);
    if let Some((_, m, _)) = length(text, &w).filter(|l| l.0 == w.len()) { return Some(m) }
    let t = plain(text).replace(' ', "");
    let (n, unit) = t.split_at(t.find(|c: char| !c.is_ascii_digit())?);
    let n: i32 = n.parse().ok().filter(|n| *n < 100)?;
    Some(n * if DAYS.contains(&unit) { DAY } else if WEEKS.contains(&unit) { 7 * DAY } else { return None })
}

/// Hours and minutes, and whether am or pm was said.
fn clock(w: &str) -> Option<(i32, i32, Option<bool>)> {
    let w = w.to_lowercase();
    let (d, half) = if let Some(d) = w.strip_suffix("am") { (d, Some(false)) } else if let Some(d) = w.strip_suffix("pm") { (d, Some(true)) } else { (w.as_str(), None) };
    let (h, m) = d.split_once([':', '.']).unwrap_or((d, "0"));
    let (h, m): (i32, i32) = (h.parse().ok()?, m.parse().ok()?);
    (m < 60 && if half.is_some() { (1..=12).contains(&h) } else { (0..=24).contains(&h) }).then_some((h, m, half))
}
/// "1-2:30pm" and "13:00 to 14:30": the text with only the first clock, and the minutes in between.
fn range(s: &str) -> Option<(String, i32)> {
    let w = words(s);
    let minutes = |a: (i32, i32, Option<bool>), b: (i32, i32, Option<bool>)| {
        if ![a, b].iter().any(|c| c.2.is_some()) && !s.contains(':') { return None }
        let at = |c: (i32, i32, Option<bool>), pm: Option<bool>| (if let Some(p) = pm { c.0 % 12 + if p { 12 } else { 0 } } else { c.0 }) * 60 + c.1;
        let end = at(b, b.2);
        // "11-1pm" begins in the morning.
        let start = if a.2.is_none() && b.2.is_some() { let same = at(a, b.2); if same < end { same } else { at(a, b.2.map(|p| !p)) } } else { at(a, a.2) };
        Some((start, (end - start).rem_euclid(DAY))).filter(|x| x.1 > 0)
    };
    let put = |from: usize, to: usize, (start, long): (i32, i32)| (format!("{}{:02}:{:02}{}", &s[..from], start / 60, start % 60, &s[to..]), long);
    for (i, r) in w.iter().enumerate() {
        let t = &s[r.0..r.1];
        if let Some((a, b)) = t.split_once(['-', '–', '—']).and_then(|(a, b)| Some((clock(a)?, clock(b)?))) { if let Some(m) = minutes(a, b) { return Some(put(r.0, r.1, m)) } }
        if let (Some(a), Some(to), Some(b)) = (clock(t), w.get(i + 1), w.get(i + 2)) {
            if TO.contains(&plain(&s[to.0..to.1]).as_str()) || TO.contains(&&s[to.0..to.1]) { if let Some(m) = clock(&s[b.0..b.1]).and_then(|b| minutes(a, b)) { return Some(put(r.0, w[i + 2].1, m)) } }
        }
    }
    None
}

/// "every monday": the text without that, and how it repeats. The day itself stays, because it says when to begin.
fn every(s: &str) -> Option<(String, &'static str)> {
    if let Some((at, word, rule)) = EASTERN.iter().find_map(|(t, r)| Some((s.find(t)?, *t, *r))) {
        // "每周一" is every "周一".
        let rest = &s[at + word.len()..];
        let keep = if rule == "FREQ=WEEKLY" && rest.starts_with(['一', '二', '三', '四', '五', '六', '日', '天']) && !word.starts_with('毎') { if word.ends_with("星期") { "星期" } else { "周" } } else { "" };
        return Some((format!("{} {keep}{}", s[..at].trim(), rest.trim_start()).trim().to_string(), rule))
    }
    let w = words(s);
    let i = w.windows(2).position(|p| EVERY.contains(&plain(&s[p[0].0..p[0].1]).as_str()))?;
    for n in (1..=3.min(w.len() - i - 1)).rev() {
        let said = plain(&s[w[i + 1].0..w[i + n].1]);
        if let Some((rule, _)) = EACH.iter().find(|e| e.1.contains(&said.as_str())) { return Some((cut(s, w[i].0, w[i + n].1), rule)) }
    }
    let what = when::english(&s[w[i + 1].0..w[i + 1].1]);
    ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"].iter().any(|d| what.len() > 2 && d.starts_with(&what)).then(|| (cut(s, w[i].0, w[i].1), "FREQ=WEEKLY"))
}

struct Time { from: usize, to: usize, all_day: bool, found: Vec<when::When> }
/// The longest run of words that is a time, and the place named next to it.
fn time(s: &str, now: i64, theirs: Option<&Zone>) -> Option<Time> {
    let w = words(s);
    let most = if s.chars().any(eastern) { 14 } else { 7 };
    // What is over today can be written down as well.
    let today = when::midnight(now);
    let read = |a: usize, b: usize, morning: u32| when::parse_from(&s[w[a].0..w[b].1], now, morning).or_else(|| when::parse_from(&s[w[a].0..w[b].1], today, morning));
    let (a, b) = (1..=w.len().min(most)).rev().find_map(|n| (0..=w.len() - n).rev().map(|a| (a, a + n - 1)).find(|(a, b)| read(*a, *b, AT_WORK).is_some()))?;
    let place = |a: usize, b: usize| {
        let mut n: Vec<String> = when::english(&s[w[a].0..w[b].1]).split(' ').map(String::from).collect();
        while n.first().is_some_and(|x| matches!(x.as_str(), "in" | "at" | "from" | "time" | "hour" | "de")) { n.remove(0); }
        while n.last().is_some_and(|x| matches!(x.as_str(), "time" | "timezone" | "tz" | "hour" | "at" | "zeit" | "uhr" | "在" | "に" | "で")) { n.pop(); }
        let n = n.join(" ");
        matches!(n.as_str(), "their" | "theirs" | "my" | "local" | "su") && b > a || !zones::find(&n).zones.is_empty()
    };
    let (mut from, mut to) = (a, b);
    // "シンガポール" is six of them.
    let long = if most > 7 { 10 } else { 5 };
    if let Some(k) = (1..=long.min(w.len() - 1 - b)).rev().find(|k| place(b + 1, b + k)) { to = b + k }
    else if let Some(k) = (1..=long.min(a)).rev().find(|k| place(a - k, a - 1)) { from = a - k }
    let text = &s[w[from].0..w[to].1];
    let look = |morning| { let f = when::find_any(text, now, theirs, morning); if f.is_empty() { when::find_any(text, today, theirs, morning) } else { f } };
    let (mut found, mut span) = (look(AT_WORK), (from, to));
    // The place was only part of the title after all.
    if found.is_empty() || from == 0 && to + 1 == w.len() && from < a { (span, found) = ((a, b), vec![when::When { at: read(a, b, AT_WORK)?, zone: None, ask: None }]) }
    // With no hour named, another morning is another time.
    let all_day = read(a, b, AT_WORK) != read(a, b, AT_WORK + 1) && !when::english(&s[w[a].0..w[b].1]).split(' ').any(|w| w == "morning");
    Some(Time { from: w[span.0].0, to: w[span.1].1, all_day, found })
}

/// All that a line can mean. `slot` is the time to take when none is named; `here` is the user's own zone.
pub fn read(text: &str, now: i64, slot: i64, theirs: Option<&Zone>, here: &Zone) -> Vec<Typed> {
    let mut all = read_as_it_is(text, now, slot, theirs, here);
    let Some(odd) = all.first().and_then(|t| meant(&t.title)) else { return all };
    // Where a day was understood as well, this one belongs to the title.
    let said = |t: &Typed| !t.offered && (from_now(text) || read_as_it_is(text, now + 3 * 86_400_000, slot, theirs, here).first().is_some_and(|b| spot(here, b.start).0 - spot(here, t.start).0 != 3));
    if !said(&all[0]) { for t in &mut all { t.unread = odd.clone() } }
    all
}
/// Words that count from today.
fn from_now(text: &str) -> bool { when::english(text).split(' ').any(|w| matches!(w, "today" | "tonight" | "tomorrow" | "in" | "now")) }
fn meant(title: &str) -> Option<String> {
    let w = words(title);
    (0..w.len()).flat_map(|i| [(i, i + 1), (i, i)]).filter(|(_, b)| *b < w.len()).map(|(a, b)| &title[w[a].0..w[b].1]).find(|x| when::meant_as_day(x)).map(|x| x.chars().take(60).collect())
}
fn read_as_it_is(text: &str, now: i64, slot: i64, theirs: Option<&Zone>, here: &Zone) -> Vec<Typed> {
    let (mut s, mut long, mut rule) = (text.trim().to_string(), None, "");
    if s.is_empty() { return vec![] }
    if let Some((t, r)) = every(&s) { (s, rule) = (t, r) }
    if let Some((t, l)) = range(&s) { (s, long) = (t, Some(l)) }
    let mut t = time(&s, now, theirs);
    if long.is_none() {
        let w = words(&s);
        for i in (0..w.len()).rev() {
            let Some((n, l, doubtful)) = length(&s, &w[i..]) else { continue };
            let before = i.checked_sub(1).map(|b| plain(&s[w[b].0..w[b].1])).unwrap_or_default();
            let said = FOR.contains(&before.as_str());
            // The word before says how much of an hour.
            if before == "half" { continue }
            if !said && when::english(&before) == "in" || when::english(&before) == "at" { continue }
            let rest = cut(&s, w[if said { i - 1 } else { i }].0, w[i + n - 1].1);
            let left = time(&rest, now, theirs);
            // "13h" is a clock in French, unless there is another. "2h" is no one's hour to meet.
            if doubtful && !said && l >= 7 * 60 && when::english("13h") != "13h" && left.as_ref().is_none_or(|t| t.all_day) { continue }
            // "In 2 hours" is no length: without it there would be no time.
            if left.is_none() && t.as_ref().is_some_and(|t| when::english(&s[t.from..t.to]).starts_with("in ")) { continue }
            (s, t, long) = (rest, left, Some(l));
            break
        }
    }
    let minutes = i64::from(long.unwrap_or_else(usual)) * 60_000;
    let Some(t) = t else { return vec![Typed { title: s, start: slot, end: slot + minutes, all_day: false, zone: None, ask: None, repeats: rule.into(), offered: true, sized: long.is_some(), unread: String::new() }] };
    let title = cut(&s, t.from, t.to);
    let title = title.trim_matches([',', ';', ' ', '，', '、']).to_string();
    t.found.into_iter().map(|f| {
        let z = f.zone.as_ref().unwrap_or(here);
        let (mut day, minute) = spot(z, f.at);
        if rule.contains("BYDAY") { while matches!(crate::calendar::days::date(day).weekday(), Weekday::Sat | Weekday::Sun) { day += 1 } }
        // A day alone is a whole day, and with a length it begins as work does.
        let all_day = t.all_day && long.is_none();
        let start = if all_day { whole(day) } else { moment(z, day, minute) };
        Typed { title: title.clone(), start, end: if all_day { whole(day + 1) } else { start + minutes }, all_day, zone: f.zone.filter(|_| !all_day), ask: f.ask, repeats: rule.into(), offered: false, sized: long.is_some(), unread: String::new() }
    }).collect()
}
/// The same for one who looks at a certain day: what names no day is on that one, and what names no hour either begins as work does.
pub fn on(text: &str, now: i64, day: i32, here: &Zone) -> Vec<Typed> {
    let from_now = from_now(text);
    let slot = moment(here, day, 540);
    let at = |d: i32| read(text, moment(here, d, 0), slot, None, here);
    let (a, b) = (at(day), at(day - 3));
    // It moves along with the day it is asked on, so no day was named.
    if !from_now && a.first().zip(b.first()).is_some_and(|(a, b)| spot(here, a.start).0 - spot(here, b.start).0 == 3) { a } else { read(text, now, slot, None, here) }
}
/// Another time for an event that begins at `start`: an hour alone is on its day, a weekday in its week. Without a length it keeps its own.
pub fn change(text: &str, now: i64, start: i64, end: i64, here: &Zone, week: Weekday) -> Vec<Typed> {
    let from_now = from_now(text);
    let (day, _) = spot(here, start);
    let at = |d: i32| read(text, moment(here, d, 0), start, None, here);
    let all = if from_now { read(text, now, start, None, here) } else {
        let (a, b) = (at(day), at(day - 3));
        // It moves along with the day it is asked on, so no day was named; a weekday stays or jumps by a week. On a Monday, Monday is the next one.
        if a.first().zip(b.first()).is_some_and(|(a, b)| spot(here, a.start).0 - spot(here, b.start).0 == 3) { a } else { at(crate::calendar::days::week_of(day, week) - 1) }
    };
    all.into_iter().map(|t| if t.sized || t.all_day { t } else { Typed { end: t.start + (end - start), ..t } }).collect()
}
/// The next half hour.
pub fn next_slot(now: i64) -> i64 { (now / 1_800_000 + 1) * 1_800_000 }
/// The day that is meant where only a day is asked for, see [`when::day`].
pub fn day(text: &str) -> Option<i32> { when::day(text, now_ms(), when::Where::Field).map(crate::calendar::days::number) }

#[cfg(test)]
mod tests {
    use super::*;
    /// 2026-12-16 10:30, a Wednesday, wherever this runs.
    fn then() -> i64 { let d = chrono::NaiveDate::from_ymd_opt(2026, 12, 16).unwrap(); moment(&Zone::here(), d.num_days_from_ce(), 630) }
    fn say(text: &str) -> Vec<String> {
        let (now, z) = (then(), Zone::here());
        shown(read(text, now, next_slot(now), None, &z))
    }
    fn shown(all: Vec<Typed>) -> Vec<String> {
        let z = Zone::here();
        all.into_iter().map(|t| {
            let w = t.zone.clone().unwrap_or(z.clone());
            let when = if t.all_day { crate::calendar::days::date(crate::calendar::days::whole_day(t.start)).format("%m-%d all day").to_string() } else { format!("{} +{}", w.clock(t.start).format("%m-%d %H:%M"), (t.end - t.start) / 60_000) };
            format!("{}|{when}{}{}{}", t.title, t.zone.map_or(String::new(), |z| format!(" {}", z.name)), if t.repeats.is_empty() { String::new() } else { format!(" {}", t.repeats) }, if t.offered { " offered" } else { "" })
        }).collect()
    }
    #[test]
    fn events_as_people_type_them() {
        for (typed, want) in [
            ("Lunch with Ana tomorrow 1pm 45m", "Lunch with Ana|12-17 13:00 +45"), ("Call Ken fri 9am singapore time for 30 min", "Call Ken|12-18 09:00 +30 Singapore"), ("tomorrow 1pm Lunch", "Lunch|12-17 13:00 +60"),
            ("Standup at 9", "Standup|12-17 09:00 +60"), ("Focus 2h", "Focus|12-16 11:00 +120 offered"), ("Lunch", "Lunch|12-16 11:00 +60 offered"), ("Call in 2 hours", "Call|12-16 12:30 +60"), ("Call in 2 hours for 15 min", "Call|12-16 12:30 +15"),
            ("Trade fair 24 dec", "Trade fair|12-24 all day"), ("Focus tomorrow 2h", "Focus|12-17 09:00 +120"), ("Swim tomorrow morning", "Swim|12-17 09:00 +60"), ("Review fri 1-2:30pm", "Review|12-18 13:00 +90"), ("Review fri 11-1pm", "Review|12-18 11:00 +120"),
            ("Workshop fri 13:00 to 17:30", "Workshop|12-18 13:00 +270"), ("Workshop 13:00–14:15 fri", "Workshop|12-18 13:00 +75"), ("Late 22:00-1:00 fri", "Late|12-18 22:00 +180"), ("Standup every weekday 9:15 15m", "Standup|12-17 09:15 +15 FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR"), ("Plan every monday 10:00", "Plan|12-21 10:00 +60 FREQ=WEEKLY"),
            ("Paris trip planning mon 3pm", "Paris trip planning|12-21 15:00 +60"), ("Dinner in Madrid fri 8pm", "Dinner|12-18 20:00 +60 Madrid"), ("Paris mon 3pm", "Paris|12-21 15:00 +60"), ("Call half an hour tomorrow 4pm", "Call|12-17 16:00 +30"), ("Breakfast today 9am", "Breakfast|12-16 09:00 +60"),
        ] { assert_eq!(say(typed), [want], "{typed}") }
        // With a year, also one that is over. Not understood is left where one can see it.
        for (typed, want) in [("Lunch 25 Jan 2028 1pm", "Lunch|2028-01-25 13:00"), ("Lunch Jan 25, 2028 1pm", "Lunch|2028-01-25 13:00"), ("Lunch 2028-01-25", "Lunch|2028-01-25 all day"), ("25.1.2028 14:00 Lunch", "Lunch|2028-01-25 14:00"), ("Review 2026-12-01", "Review|2026-12-01 all day"), ("Lunch 1/2/2027", "Lunch 1/2/2027|offered"), ("Lunch 30 feb 2027", "Lunch 30 feb 2027|offered"), ("Buy 1/2 kg", "Buy 1/2 kg|offered"), ("Lunch tue 25 jan 2028 13:00", "Lunch|2028-01-25 13:00")] {
            let z = Zone::here();
            let t = read(typed, then(), next_slot(then()), None, &z).remove(0);
            let got = format!("{}|{}", t.title, if t.offered { "offered".into() } else if t.all_day { crate::calendar::days::date(crate::calendar::days::whole_day(t.start)).format("%Y-%m-%d all day").to_string() } else { z.clock(t.start).format("%Y-%m-%d %H:%M").to_string() });
            assert_eq!(got, want, "{typed}");
        }
        for (typed, odd) in [("Lunch 30.2.2027", "30.2.2027"), ("Lunch 30.2.2027 13:00", "30.2.2027"), ("Lunch 30 feb 1pm", "30 feb"), ("Lunch 1/2/2027 1pm", "1/2/2027"), ("Release 10.4.2 1pm", ""), ("Buy 1/2 kg", ""), ("Invoice of 30.2.2027 fri", ""), ("Invoice of 30.2.2027 tomorrow 9:00", ""), ("Lunch 25 Jan 2028", ""), ("May 5 people come fri", ""), ("Lunch tomorrow", "")] { assert_eq!(read(typed, then(), next_slot(then()), None, &Zone::here())[0].unread, odd, "{typed}") }
        assert_eq!(say("Call fri 9am CST").len(), 3);
        assert!(say("").is_empty());
    }
    #[test]
    fn repeating_in_other_languages() {
        for (typed, want, rule) in [("Team jeden Werktag 9:15", "Team 9:15", WORK), ("Point chaque jour ouvré 9:15", "Point 9:15", WORK), ("Reunión cada día hábil 9:15", "Reunión 9:15", WORK), ("Sport jede Woche", "Sport", "FREQ=WEEKLY"), ("Yoga ogni giorno 8:00", "Yoga 8:00", "FREQ=DAILY"), ("Reunião todo dia útil 9:15", "Reunião 9:15", WORK), ("Yoga todos los días 8:00", "Yoga 8:00", "FREQ=DAILY"), ("Yoga tous les jours 8:00", "Yoga 8:00", "FREQ=DAILY"),
            ("朝会 平日 9:15 15分", "朝会 9:15 15分", WORK), ("例会 每周一 10:00", "例会 周一 10:00", "FREQ=WEEKLY"), ("例會 每週一 10:00", "例會 周一 10:00", "FREQ=WEEKLY"), ("会議 毎週月曜日 10:00", "会議 月曜日 10:00", "FREQ=WEEKLY"), ("회의 매주 월요일 10:00", "회의 월요일 10:00", "FREQ=WEEKLY")] { assert_eq!(every(typed), Some((want.into(), rule)), "{typed}") }
        assert_eq!(every("Lunch with everybody"), None);
    }
    /// What "13h" means depends on the language, which all tests share: so only what holds in each.
    #[test]
    fn a_short_length_is_no_clock() { for typed in ["Focus 2h", "Focus 1h30"] { assert!(shown(read(typed, then(), then(), None, &Zone::here()))[0].ends_with(if typed.ends_with('0') { "+90 offered" } else { "+120 offered" }), "{typed}") } }
    #[test]
    fn far_names() {
        let shown = shown(read("ケンに電話 金曜日 9:00 シンガポール 30分", then(), then(), None, &Zone::here()));
        assert!(shown.len() == 1 && shown[0].starts_with("ケンに電話|") && shown[0].contains("シンガポール"), "{shown:?}");
    }
    #[test]
    fn another_time_for_an_event() {
        let z = Zone::here();
        // Tuesday the 22nd from 10:00 to 10:45, seen from the Wednesday before.
        let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 22).unwrap().num_days_from_ce();
        let (start, end) = (moment(&z, day, 600), moment(&z, day, 645));
        for (typed, want) in [("3pm", "|12-22 15:00 +45"), ("fri 9:30", "|12-25 09:30 +45"), ("mon 9:30", "|12-21 09:30 +45"), ("15:00 for 2h", "|12-22 15:00 +120"), ("tomorrow 11:00", "|12-17 11:00 +45"), ("30 dec 14:00–15:30", "|12-30 14:00 +90"), ("30m", "|12-22 10:00 +30 offered"), ("24 dec", "|12-24 all day")] {
            assert_eq!(shown(change(typed, then(), start, end, &z, Weekday::Mon)), [want], "{typed}")
        }
    }
}
