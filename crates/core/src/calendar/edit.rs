//! When an event is, changed field by field as a form has them: a day and a time for each end, whole days, and a clock for each end.
//! Nothing here asks or keeps anything.

use super::{days::{moment, spot, whole, whole_day, SNAP}, pattern, typed::usual, words::own_day, EventDraft, Origin};
use crate::{colors, format, zones::Zone};

const MINUTE: i64 = 60_000;
const DAY: i32 = 1440;

/// What the service of a calendar can keep about an event beside the usual.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keeps { /// A clock of its own for the end, as of a flight.
    pub end_zone: bool, pub private: bool, /// A color that is not the calendar's.
    pub color: bool, /// More than one alert.
    pub alerts: bool, /// Alerts after the start: at nine on the day itself.
    pub late: bool }
pub fn keeps(o: Origin) -> Keeps {
    match o {
        Origin::Ugot | Origin::CalDav | Origin::Link => Keeps { end_zone: true, private: true, color: true, alerts: true, late: true },
        Origin::Google => Keeps { end_zone: true, private: true, color: true, alerts: true, late: false },
        Origin::Microsoft => Keeps { end_zone: true, private: true, color: false, alerts: false, late: false },
        Origin::System => Keeps { end_zone: false, private: false, color: false, alerts: true, late: true },
    }
}
/// The colors to choose from for one event.
pub fn palette(o: Origin) -> &'static [(&'static str, u32)] { if o == Origin::Google { &colors::GOOGLE } else { &colors::COLORS } }
/// Without what the service of its calendar would drop. That it is private stays, so that the user can be asked first: see [`super::changes::question`].
pub fn fit(d: &mut EventDraft, o: Origin) {
    let k = keeps(o);
    if !k.end_zone || d.all_day || d.end_zone == d.zone { d.end_zone.clear() }
    d.color = d.color.filter(|_| k.color).map(|c| if o == Origin::Ugot { c } else { let all = palette(o); all[colors::nearest(all, c)].1 });
}

/// Greenwich is where computers put what has no place. Nobody chose it, so the clock looked at counts.
fn nowhere(id: &str) -> bool { matches!(id, "" | "UTC" | "Etc/UTC" | "Etc/GMT" | "GMT" | "Etc/UCT" | "Zulu") }
/// The clocks that both ends are written by. `was` is the event as it is kept: what the user chose there since then is meant.
pub fn clocks(d: &EventDraft, was: &EventDraft, here: &Zone) -> (Zone, Zone) {
    let a = if nowhere(&d.zone) && d.zone == was.zone { here.clone() } else { Zone::by_id(&d.zone).unwrap_or_else(|| here.clone()) };
    let b = if d.end_zone.is_empty() { a.clone() } else { Zone::by_id(&d.end_zone).unwrap_or_else(|| a.clone()) };
    (a, b)
}
/// The day and minute it starts, and those it ends. A whole day has no minutes, and its last day is the one that counts.
pub fn from(d: &EventDraft, a: &Zone) -> (i32, i32) { if d.all_day { (whole_day(d.start), 0) } else { spot(a, d.start) } }
pub fn to(d: &EventDraft, b: &Zone) -> (i32, i32) { if d.all_day { (whole_day(d.end) - 1, 0) } else { spot(b, d.end) } }

/// Another start. The event stays as long as it was.
pub fn start(d: &mut EventDraft, a: &Zone, day: i32, minute: i32) {
    let at = if d.all_day { whole(day) } else { moment(a, day, minute) };
    (d.end, d.start) = (d.end + at - d.start, at);
}
/// Another last day.
pub fn end_day(d: &mut EventDraft, b: &Zone, day: i32) { d.end = if d.all_day { whole(day + 1) } else { moment(b, day, to(d, b).1) } }
/// Another time to end. One before the start, as from ten at night until one, is on the next day.
pub fn end_time(d: &mut EventDraft, b: &Zone, minute: i32) {
    let day = to(d, b).0;
    let at = moment(b, day, minute);
    d.end = if at < d.start { let next = moment(b, day + 1, minute); if next >= d.start { next } else { at } } else { at };
}
/// It would end before it starts.
pub fn wrong(d: &EventDraft) -> bool { d.end < d.start || d.all_day && d.end == d.start }

/// The hours of an event that became one of whole days, for the way back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hours { from: i32, to: i32, /// How many days after the last whole day the clock at the end showed: one for an end at midnight, and one less for who lands before they left.
    after: i32, zone: String, end_zone: String, alerts: Vec<i32> }
/// Whole days, or hours again: those it had, or nine in the morning.
pub fn all_day(d: &mut EventDraft, on: bool, (a, b): (&Zone, &Zone), hours: &mut Option<Hours>, alerts: Vec<i32>) {
    if d.all_day == on { return }
    if on {
        let ((first, from), (last, to)) = (spot(a, d.start), spot(b, d.end));
        // Until midnight means the day before.
        let day = if to == 0 && last > first { last - 1 } else { last }.max(first);
        *hours = Some(Hours { from, to, after: last - day, zone: std::mem::take(&mut d.zone), end_zone: std::mem::take(&mut d.end_zone), alerts: std::mem::replace(&mut d.alerts, alerts) });
        (d.start, d.end, d.all_day) = (whole(first), whole(day + 1), true);
    } else {
        let (first, last) = (whole_day(d.start), whole_day(d.end) - 1);
        let h = hours.take().unwrap_or_else(|| Hours { from: 540, to: 540 + usual(), after: 0, zone: a.id.clone(), end_zone: String::new(), alerts });
        (d.zone, d.end_zone, d.alerts, d.all_day) = (h.zone, h.end_zone, h.alerts, false);
        d.start = moment(a, first, h.from);
        d.end = moment(b, last + h.after, h.to);
        // The days were changed meanwhile.
        if d.end < d.start { d.end = moment(b, last + 1, h.to) }
    }
}
/// Another place for the start, or for the end alone. What the clocks show stays.
pub fn zone(d: &mut EventDraft, (a, b): (&Zone, &Zone), new: &Zone, end: bool) {
    let ((day, m), (last, n)) = (from(d, a), to(d, b));
    if d.all_day { return }
    if end { d.end_zone = new.id.clone(); d.end = moment(new, last, n) }
    else {
        (d.zone, d.start) = (new.id.clone(), moment(new, day, m));
        if d.end_zone.is_empty() { d.end = moment(new, last, n) }
    }
    if d.end_zone == d.zone { d.end_zone.clear() }
}
/// The rule goes with the day, where the user did not say on which days.
pub fn follow(d: &mut EventDraft, before: i32) { if !d.repeats.is_empty() { d.repeats = pattern::moved(&d.repeats, before, own_day(d)) } }

/// The times to start at, by the quarter hour.
pub fn starts() -> impl Iterator<Item = i32> { (0..DAY).step_by(SNAP as usize) }
/// The times to end at: through one day from the start, or all of the last day if that is further away.
pub fn ends(d: &EventDraft, b: &Zone) -> Vec<i64> {
    let long = d.end - d.start;
    if (0..i64::from(DAY) * MINUTE).contains(&long) || to(d, b).0 <= spot(b, d.start).0 { return (1..=DAY / SNAP).map(|i| d.start + i64::from(i * SNAP) * MINUTE).collect() }
    let day = to(d, b).0;
    starts().map(|m| moment(b, day, m)).filter(|t| *t > d.start).collect()
}
/// "45 min", "1 h 30 min", "2 days 3 h".
pub fn length(ms: i64) -> String {
    let m = ms.max(0) / MINUTE;
    let (days, h, m) = (m / 1440, m / 60 % 24, m % 60);
    let mut v = vec![];
    if days > 0 { v.push(n!(days, "{n} day", "{n} days")) }
    if h > 0 { v.push(t!("{h} h||hours, a length")) }
    if m > 0 || v.is_empty() { v.push(t!("{m} min||a length")) }
    v.join(" ")
}

/// A time alone: "14:10", "2pm", "2.30 p. m.", "1410", "9". `near` decides between morning and afternoon for the end of something.
pub fn time(text: &str) -> Option<i32> {
    let t: String = text.trim().to_lowercase().replace(['\u{a0}', '\u{202f}', ' '], "");
    // Written before the time in Asia.
    let half = |s: &str| ["am", "a.m.", "a", "午前", "오전", "上午"].contains(&s).then_some(false).or(["pm", "p.m.", "p", "午後", "오후", "下午"].contains(&s).then_some(true));
    let first = t.find(|c: char| c.is_ascii_digit())?;
    let (front, rest) = t.split_at(first);
    let end = rest.find(|c: char| !(c.is_ascii_digit() || matches!(c, ':' | '.' | 'h' | '：' | '時' | '시' | '点' | '點'))).unwrap_or(rest.len());
    let (clock, back) = rest.split_at(end);
    let half = match (front, back) { ("", "") => None, ("", b) => Some(half(b)?), (f, "") => Some(half(f)?), _ => return None };
    let clock = clock.trim_end_matches(['.', ':', 'h', '時', '시', '点', '點']);
    let (h, m) = match clock.split_once([':', '.', 'h', '：', '時', '시', '点', '點']) {
        Some((h, m)) if m.len() == 2 => (h.parse().ok()?, m.parse().ok()?),
        Some(_) => return None,
        None if clock.len() > 2 => { let (h, m) = clock.split_at(clock.len() - 2); (h.parse().ok()?, m.parse().ok()?) }
        None => (clock.parse().ok()?, 0),
    };
    let h: i32 = match half { None => h, Some(_) if !(1..=12).contains(&h) => return None, Some(false) => h % 12, Some(true) => h % 12 + 12 };
    ((0..24).contains(&h) && (0..60).contains(&m) || (h, m) == (24, 0)).then_some((h * 60 + m) % DAY)
}
/// How long before it an alert is, in minutes: "25 min", or "2 days 18:00" for whole days, which without a clock is 9:00.
pub fn before(text: &str, all_day: bool) -> Option<i32> {
    use super::typed::minutes;
    let text = text.trim();
    if !all_day { return minutes(text).filter(|m| *m <= 28 * DAY) }
    let (days, clock) = match minutes(text) { Some(m) => (m, 540), None => text.char_indices().filter(|c| c.1 == ' ').find_map(|(i, _)| Some((minutes(&text[..i])?, time(&text[i..])?))).or_else(|| Some((0, time(text)?)))? };
    (days % DAY == 0 && days <= 28 * DAY).then_some(days - clock)
}
/// What a clock shows, as it is written in a field.
pub fn written(minute: i32) -> String { format::hour(super::days::date(1).and_time(Default::default()) + chrono::Duration::minutes(i64::from(minute))) }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::typed::USUAL;
    use crate::calendar::{days::number, words::blank};
    fn day(m: u32, d: u32) -> i32 { number(chrono::NaiveDate::from_ymd_opt(2027, m, d).unwrap()) }
    fn at(z: &str) -> Zone { Zone::by_id(z).unwrap() }
    fn event(z: &Zone, first: (i32, i32), last: (i32, i32)) -> EventDraft { blank(1, moment(z, first.0, first.1), moment(z, last.0, last.1), false, z) }

    #[test]
    fn alerts_can_be_typed() {
        for (t, m) in [("25 min", 25), ("3 hours", 180), ("2 days", 2880), ("1 week", 10_080), ("2 Tage", 2880), ("3日", 4320), ("90m", 90)] { assert_eq!(before(t, false), Some(m), "{t}") }
        for (t, m) in [("2 days 18:00", 1800), ("1 week", 10_080 - 540), ("8:30", -510), ("1 day 6pm", 360)] { assert_eq!(before(t, true), Some(m), "{t}") }
        // What the fields give as examples, in every language.
        for f in [include_str!("../../lang/es.json"), include_str!("../../lang/pt-BR.json"), include_str!("../../lang/fr.json"), include_str!("../../lang/de.json"), include_str!("../../lang/it.json"), include_str!("../../lang/ja.json"), include_str!("../../lang/ko.json"), include_str!("../../lang/zh-Hans.json"), include_str!("../../lang/zh-Hant.json")] {
            let words: std::collections::BTreeMap<String, serde_json::Value> = serde_json::from_str(f).unwrap();
            for (key, whole, want) in [("25 min, 3 hours, 2 days…", false, vec![25, 180, 2880]), ("2 days 18:00, 1 week 9:00…", true, vec![1800, 9540])] {
                let said = words[key].as_str().unwrap();
                assert_eq!(said.trim_end_matches('…').split([',', '、', '，']).map(|t| before(t, whole).unwrap_or(-1)).collect::<Vec<_>>(), want, "{said}")
            }
        }
        for t in ["", "soon", "ana", "500 days"] { assert_eq!((before(t, false), before(t, true)), (None, None), "{t}") }
    }
    #[test]
    fn the_start_takes_the_end_along() {
        let z = at("Europe/Madrid");
        let mut d = event(&z, (day(2, 8), 900), (day(2, 10), 660));
        start(&mut d, &z, day(2, 15), 600);
        assert_eq!((from(&d, &z), to(&d, &z)), ((day(2, 15), 600), (day(2, 17), 360)));
        end_day(&mut d, &z, day(2, 15));
        assert!(wrong(&d), "15 Feb 10:00 to 06:00 is not kept unnoticed");
        end_day(&mut d, &z, day(2, 16));
        assert!(!wrong(&d));
        // The clocks go forward that night: it is as long as before.
        let mut d = event(&z, (day(3, 27), 1380), (day(3, 28), 240));
        assert_eq!(length(d.end - d.start), "4 h");
        start(&mut d, &z, day(3, 26), 1380);
        assert_eq!((to(&d, &z), length(d.end - d.start)), ((day(3, 27), 180), "4 h".into()));
    }
    #[test]
    fn an_end_before_the_start_is_the_next_day() {
        let z = at("America/Mexico_City");
        let mut d = event(&z, (day(2, 8), 1320), (day(2, 8), 1380));
        end_time(&mut d, &z, 60);
        assert_eq!(to(&d, &z), (day(2, 9), 60));
        end_time(&mut d, &z, 120);
        assert_eq!(to(&d, &z), (day(2, 9), 120), "the day that is seen stays");
        assert!(ends(&d, &z).len() == 96 && ends(&d, &z)[0] == d.start + i64::from(SNAP) * MINUTE);
        end_day(&mut d, &z, day(2, 11));
        let all = ends(&d, &z);
        assert!(all.len() == 96 && spot(&z, all[0]) == (day(2, 11), 0));
        assert_eq!([length(0), length(45 * MINUTE), length(90 * MINUTE), length(27 * 60 * MINUTE), length(d.end - d.start)], ["0 min", "45 min", "1 h 30 min", "1 day 3 h", "2 days 4 h"]);
    }
    #[test]
    fn whole_days_and_back() {
        let z = at("America/Mexico_City");
        let was = EventDraft { alerts: vec![10], ..event(&z, (day(2, 8), 900), (day(2, 10), 660)) };
        let (mut d, mut h) = (was.clone(), None);
        all_day(&mut d, true, (&z, &z), &mut h, vec![900]);
        assert_eq!((whole_day(d.start), whole_day(d.end), d.all_day, d.zone.as_str(), &d.alerts[..]), (day(2, 8), day(2, 11), true, "", &[900][..]));
        // Two days later meanwhile.
        start(&mut d, &z, day(2, 10), 0);
        all_day(&mut d, false, (&z, &z), &mut h, vec![]);
        assert_eq!((from(&d, &z), to(&d, &z), &d.zone, &d.alerts), ((day(2, 10), 900), (day(2, 12), 660), &was.zone, &was.alerts));
        // Until midnight is not the day after, and comes back as midnight.
        let mut d = event(&z, (day(2, 8), 1200), (day(2, 9), 0));
        let kept = d.clone();
        all_day(&mut d, true, (&z, &z), &mut h, vec![]);
        assert_eq!(to(&d, &z).0, day(2, 8));
        all_day(&mut d, false, (&z, &z), &mut h, vec![]);
        assert_eq!(d, kept);
        // One that never had hours.
        let mut d = EventDraft { all_day: true, zone: String::new(), start: whole(day(2, 8)), end: whole(day(2, 9)), ..d };
        all_day(&mut d, false, (&z, &z), &mut None, vec![15]);
        assert_eq!((from(&d, &z), to(&d, &z), &d.alerts[..]), ((day(2, 8), 540), (day(2, 8), 540 + USUAL), &[15][..]));
    }
    #[test]
    fn a_flight_has_two_clocks() {
        let (mx, md, tk) = (at("America/Mexico_City"), at("Europe/Madrid"), at("Asia/Tokyo"));
        let mut d = event(&mx, (day(2, 8), 1200), (day(2, 9), 840));
        let was = d.clone();
        zone(&mut d, (&mx, &mx), &md, true);
        let c = clocks(&d, &was, &mx);
        assert_eq!((d.end_zone.as_str(), from(&d, &c.0), to(&d, &c.1), length(d.end - d.start)), ("Europe/Madrid", (day(2, 8), 1200), (day(2, 9), 840), "11 h".into()));
        // The start alone is somewhere else then.
        zone(&mut d, (&c.0, &c.1), &tk, false);
        let c = clocks(&d, &was, &mx);
        assert_eq!((from(&d, &c.0), to(&d, &c.1)), ((day(2, 8), 1200), (day(2, 9), 840)));
        zone(&mut d, (&c.0, &c.1), &tk, true);
        assert!(d.end_zone.is_empty());
        for (o, end) in [(Origin::System, ""), (Origin::Google, "Europe/Madrid")] { let mut x = EventDraft { end_zone: "Europe/Madrid".into(), private: true, color: Some(1), ..was.clone() }; fit(&mut x, o); assert_eq!((x.end_zone.as_str(), x.private, x.color.is_some()), (end, true, !end.is_empty())) }
        // What a server wrote down by Greenwich is shown by the clock looked at, until somebody chooses Greenwich.
        let utc = EventDraft { zone: "UTC".into(), ..was.clone() };
        assert_eq!((clocks(&utc, &utc, &mx).0.id, clocks(&utc, &was, &mx).0.id), (mx.id.clone(), "UTC".into()));
    }
    #[test]
    fn reads_a_time() {
        for (t, m) in [("14:10", 850), ("2pm", 840), ("2:15 p.m.", 855), ("2.30 p. m.", 870), ("1410", 850), ("910", 550), ("9", 540), ("9h30", 570), ("9h", 540), ("12am", 0), ("12 pm", 720), ("24:00", 0), ("午後3:05", 905), ("오전 9:00", 540), ("15時", 900)] { assert_eq!(time(t), Some(m), "{t}") }
        for t in ["", "noon", "25", "9:7", "9:75", "13pm", "tomorrow 9", "9 to 10", "-3", "99999999999999"] { assert_eq!(time(t), None, "{t}") }
        assert_eq!(starts().filter(|m| time(&written(*m)) == Some(*m)).count(), 96);
    }
}
