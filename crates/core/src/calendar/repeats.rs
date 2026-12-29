//! When a repeating event happens (RFC 5545). Rules come from strangers, so the work is bounded: a week is reached directly,
//! however long ago the event began, and nothing counts further than [`FAR`].

use super::zones::{date, days, local, moment, month_length, weekday, DAY};
use jiff::tz::TimeZone;

/// So many days, weeks, months or years are gone through for one rule.
const FAR: i64 = 10_000;
/// What counting out the rules of one file may cost, and one rule of it, in steps of about ten nanoseconds.
pub const WORK: i64 = 4_000_000;
const ONE: i64 = WORK / 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freq { Daily, Weekly, Monthly, Yearly }
/// The last moment, or the last whole day in the event's own zone, or what the clocks there show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Until { Moment(i64), Day(i64), Local(i64) }
impl Until {
    /// The last day, by these clocks, on which a series that began at `start` can still be on: where the end lies before its hour, that is the
    /// day before. Microsoft and people count in days, and the whole day is in it.
    pub fn last(self, start: i64, z: &TimeZone) -> i64 {
        let begin = local(start, z);
        let time = begin.rem_euclid(DAY);
        let day = match self {
            Until::Day(d) => d,
            Until::Local(s) => (s - time).div_euclid(DAY),
            Until::Moment(ms) => { let d = local(ms, z).div_euclid(DAY); if moment(d * DAY + time, z).is_some_and(|t| t > ms) { d - 1 } else { d } }
        };
        day.max(begin.div_euclid(DAY))
    }
    /// All of that day is in it, whatever the hour.
    pub fn through(day: i64, all_day: bool, z: &TimeZone) -> Self { if all_day { Until::Day(day) } else { moment((day + 1) * DAY, z).map_or(Until::Day(day), |t| Until::Moment(t - 1000)) } }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub freq: Freq, pub interval: i64, pub count: Option<i64>, pub until: Option<Until>,
    /// Which one in the month or year, 0 for all, and the weekday from Monday, 0.
    pub by_day: Vec<(i32, u8)>, pub by_month_day: Vec<i32>, pub by_month: Vec<u32>, pub by_set_pos: Vec<i32>, pub week_start: u8,
}

/// Whether the two do not end alike, however they are written.
pub(crate) fn ends_elsewhere(a: &str, b: &str) -> bool { let end = |r: &str| Rule::parse(r).map(|r| (r.count, r.until)); end(a) != end(b) }

const DAYS: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];

/// `20260318`, `20260318T093000` or the same with a Z: the day, the second of the day, and whether it is UTC.
pub fn stamp(s: &str) -> Option<(i64, Option<i64>, bool)> {
    let s = s.trim();
    let (s, utc) = match s.strip_suffix(['Z', 'z']) { Some(s) => (s, true), None => (s, false) };
    let n = |a: usize, b: usize| s.get(a..b).filter(|x| x.bytes().all(|c| c.is_ascii_digit())).and_then(|x| x.parse::<i64>().ok());
    let (y, m, d) = (n(0, 4)?, n(4, 6)? as u32, n(6, 8)? as u32);
    if !(1..=12).contains(&m) || d == 0 || d > month_length(y, m) { return None }
    let time = match s.len() {
        8 => None,
        15 | 13 if s.as_bytes()[8].eq_ignore_ascii_case(&b'T') => {
            let (h, min, sec) = (n(9, 11)?, n(11, 13)?, if s.len() == 15 { n(13, 15)? } else { 0 });
            if h > 23 || min > 59 || sec > 60 { return None }
            Some(h * 3600 + min * 60 + sec.min(59))
        }
        _ => return None,
    };
    Some((days(y, m, d), time, utc))
}
pub fn write_day(day: i64) -> String { let (y, m, d) = date(day); format!("{y:04}{m:02}{d:02}") }
/// Of seconds since 1970, without saying where.
pub fn write_time(s: i64) -> String { let t = s.rem_euclid(DAY); format!("{}T{:02}{:02}{:02}", write_day(s.div_euclid(DAY)), t / 3600, t / 60 % 60, t % 60) }

impl Rule {
    /// `None` for what is no rule, and for the few that no calendar app lets anybody make, such as every minute.
    pub fn parse(s: &str) -> Option<Rule> {
        let s = s.trim();
        let s = if s.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("RRULE:")) { &s[6..] } else { s };
        if s.is_empty() || s.len() > 2000 { return None }
        let mut r = Rule { freq: Freq::Daily, interval: 1, count: None, until: None, by_day: vec![], by_month_day: vec![], by_month: vec![], by_set_pos: vec![], week_start: 0 };
        let mut freq = None;
        for part in s.split(';').filter(|p| !p.trim().is_empty()) {
            let (k, v) = part.split_once('=')?;
            let v = v.trim().to_ascii_uppercase();
            let numbers = |most: i32, negative: bool| -> Option<Vec<i32>> {
                let all: Option<Vec<i32>> = v.split(',').map(|x| x.trim().parse::<i32>().ok().filter(|n| *n != 0 && n.abs() <= most && (negative || *n > 0))).collect();
                all.filter(|a| a.len() <= 400).map(|mut a| { a.sort_unstable(); a.dedup(); a })
            };
            let day = |x: &str| DAYS.iter().position(|d| *d == x).map(|i| i as u8);
            match k.trim().to_ascii_uppercase().as_str() {
                "FREQ" => freq = Some(match v.as_str() { "DAILY" => Freq::Daily, "WEEKLY" => Freq::Weekly, "MONTHLY" => Freq::Monthly, "YEARLY" => Freq::Yearly, _ => return None }),
                "INTERVAL" => r.interval = v.parse::<i64>().ok().filter(|n| *n > 0)?.min(100_000),
                "COUNT" => r.count = Some(v.parse::<i64>().ok().filter(|n| *n > 0)?),
                "UNTIL" => { let (d, t, utc) = stamp(&v)?; r.until = Some(match t { None => Until::Day(d), Some(t) if utc => Until::Moment((d * DAY + t) * 1000), Some(t) => Until::Local(d * DAY + t) }) }
                "BYDAY" => for x in v.split(',').take(400) {
                    let x = x.trim();
                    let at = x.len().checked_sub(2).filter(|i| x.is_char_boundary(*i))?;
                    let n = if at == 0 { 0 } else { x[..at].parse::<i32>().ok().filter(|n| *n != 0 && n.abs() <= 53)? };
                    let d = (n, day(&x[at..])?);
                    if !r.by_day.contains(&d) { r.by_day.push(d) }
                },
                "BYMONTHDAY" => r.by_month_day = numbers(31, true)?,
                "BYMONTH" => r.by_month = numbers(12, false)?.into_iter().map(|n| n as u32).collect(),
                "BYSETPOS" => r.by_set_pos = numbers(366, true)?,
                "WKST" => r.week_start = day(&v)?,
                // One time of the day is the one the event begins at.
                "BYHOUR" | "BYMINUTE" | "BYSECOND" if v.parse::<u8>().is_ok() => {}
                k if k.starts_with("X-") => {}
                _ => return None,
            }
        }
        r.freq = freq?;
        Some(r)
    }

    pub fn write(&self) -> String {
        let mut s = format!("FREQ={}", match self.freq { Freq::Daily => "DAILY", Freq::Weekly => "WEEKLY", Freq::Monthly => "MONTHLY", Freq::Yearly => "YEARLY" });
        let join = |v: &[i32]| v.iter().map(i32::to_string).collect::<Vec<_>>().join(",");
        if self.interval != 1 { s += &format!(";INTERVAL={}", self.interval) }
        if self.week_start != 0 { s += &format!(";WKST={}", DAYS[self.week_start as usize]) }
        if !self.by_month.is_empty() { s += &format!(";BYMONTH={}", self.by_month.iter().map(u32::to_string).collect::<Vec<_>>().join(",")) }
        if !self.by_month_day.is_empty() { s += &format!(";BYMONTHDAY={}", join(&self.by_month_day)) }
        if !self.by_day.is_empty() { s += &format!(";BYDAY={}", self.by_day.iter().map(|(n, d)| if *n == 0 { DAYS[*d as usize].to_string() } else { format!("{n}{}", DAYS[*d as usize]) }).collect::<Vec<_>>().join(",")) }
        if !self.by_set_pos.is_empty() { s += &format!(";BYSETPOS={}", join(&self.by_set_pos)) }
        if let Some(n) = self.count { s += &format!(";COUNT={n}") }
        match self.until {
            Some(Until::Day(d)) => s += &format!(";UNTIL={}", write_day(d)),
            Some(Until::Local(t)) => s += &format!(";UNTIL={}", write_time(t)),
            Some(Until::Moment(ms)) => s += &format!(";UNTIL={}Z", write_time(ms.div_euclid(1000))),
            None => {}
        }
        s
    }

    /// The day, week, month or year that holds this day, counted from some fixed one.
    fn period(&self, day: i64) -> i64 {
        match self.freq {
            Freq::Daily => day,
            Freq::Weekly => (day + 3 - i64::from(self.week_start)).div_euclid(7),
            Freq::Monthly => { let (y, m, _) = date(day); y * 12 + i64::from(m) - 1 }
            Freq::Yearly => date(day).0,
        }
    }
    /// The days of one period on which it happens, in order. `first` fills in what the rule leaves open.
    fn days_in(&self, period: i64, first: i64, out: &mut Vec<i64>) {
        out.clear();
        let (_, fm, fd) = date(first);
        let month_ok = |m: u32| self.by_month.is_empty() || self.by_month.contains(&m);
        let in_month = |y: i64, m: u32, out: &mut Vec<i64>| {
            let (len, base) = (month_length(y, m), days(y, m, 1));
            if !self.by_month_day.is_empty() {
                for d in 1..=len as i32 {
                    let day = base + i64::from(d) - 1;
                    if self.by_month_day.iter().any(|n| *n == d || *n < 0 && len as i32 + 1 + n == d) && (self.by_day.is_empty() || self.by_day.iter().any(|x| x.1 == weekday(day))) { out.push(day) }
                }
            } else if !self.by_day.is_empty() { nth(&self.by_day, base, i64::from(len), out) }
            else if fd <= len { out.push(base + i64::from(fd) - 1) }
        };
        match self.freq {
            Freq::Daily => {
                let (y, m, d) = date(period);
                let len = month_length(y, m) as i32;
                let fits = month_ok(m) && (self.by_day.is_empty() || self.by_day.iter().any(|x| x.1 == weekday(period))) && (self.by_month_day.is_empty() || self.by_month_day.iter().any(|n| *n == d as i32 || *n < 0 && len + 1 + n == d as i32));
                if fits { out.push(period) }
            }
            Freq::Weekly => {
                let start = period * 7 - 3 + i64::from(self.week_start);
                let own = [(0, weekday(first))];
                let on = if self.by_day.is_empty() { &own[..] } else { &self.by_day };
                for day in start..start + 7 { if on.iter().any(|x| x.1 == weekday(day)) && (self.by_month.is_empty() || month_ok(date(day).1)) { out.push(day) } }
            }
            Freq::Monthly => { let (y, m) = (period.div_euclid(12), period.rem_euclid(12) as u32 + 1); if month_ok(m) { in_month(y, m, out) } }
            Freq::Yearly => {
                let every = self.by_month.is_empty();
                if every && self.by_month_day.is_empty() && !self.by_day.is_empty() { let base = days(period, 1, 1); nth(&self.by_day, base, days(period + 1, 1, 1) - base, out) }
                else if every && self.by_month_day.is_empty() { in_month(period, fm, out) }
                else { for m in 1..=12 { if month_ok(m) { in_month(period, m, out) } } }
            }
        }
        if !self.by_set_pos.is_empty() {
            let n = out.len() as i32;
            let mut keep: Vec<i64> = self.by_set_pos.iter().filter_map(|p| { let i = if *p > 0 { p - 1 } else { n + p }; (0..n).contains(&i).then(|| out[i as usize]) }).collect();
            keep.sort_unstable();
            keep.dedup();
            *out = keep;
        }
    }
}
/// Weekdays among `len` days from `base`: all of them, or the second, or the last.
fn nth(by: &[(i32, u8)], base: i64, len: i64, out: &mut Vec<i64>) {
    // Which ones of each weekday, one bit for each.
    let (mut front, mut back) = ([0u64; 7], [0u64; 7]);
    for (n, d) in by { let d = *d as usize; if *n == 0 { front[d] = u64::MAX } else if *n > 0 { front[d] |= 1 << n } else { back[d] |= 1 << -n } }
    let mut day = weekday(base) as usize;
    for i in 0..len {
        if front[day] >> (i / 7 + 1) & 1 == 1 || back[day] >> ((len - 1 - i) / 7 + 1) & 1 == 1 { out.push(base + i) }
        day = if day == 6 { 0 } else { day + 1 };
    }
}

/// A repeating event, as far as time goes.
pub struct Series<'a> { pub first: i64, pub all_day: bool, pub zone: &'a TimeZone, pub rule: Option<&'a Rule>, /// The last start, where it was counted out before.
    pub last: Option<i64>, pub more: &'a [i64], pub without: &'a [i64] }

impl Series<'_> {
    fn zone(&self) -> &TimeZone { static UTC: TimeZone = TimeZone::UTC; if self.all_day { &UTC } else { self.zone } }
    /// Every start in `from..to`, in order, at most `most`. The first one always counts, whether the rule names it or not.
    pub fn starts(&self, from: i64, to: i64, most: usize) -> Vec<i64> {
        let mut out = vec![];
        let last = self.last.or_else(|| self.rule.is_some_and(|r| r.count.is_some()).then(|| self.of_rule()).flatten());
        self.walk(last, from, to, &mut i64::MAX.clone(), |t| { if t >= from && t < to { out.push(t) } out.len() < most });
        for t in self.more { if (from..to).contains(t) { out.push(*t) } }
        if !self.more.is_empty() { out.sort_unstable(); out.dedup(); }
        if !self.without.is_empty() { out.retain(|t| !self.without.contains(t)) }
        out.truncate(most);
        out
    }
    /// Goes through what the rule gives until `f` has enough. May begin a little before `from`. False when it gave up before the end.
    fn walk(&self, last: Option<i64>, from: i64, to: i64, work: &mut i64, mut f: impl FnMut(i64) -> bool) -> bool {
        if self.first >= to || !f(self.first) { return true }
        let last = last.unwrap_or(i64::MAX);
        let Some(r) = self.rule else { return true };
        let z = self.zone();
        let begin = local(self.first, z);
        let (day, time) = (begin.div_euclid(DAY), begin.rem_euclid(DAY));
        let ends = |t: i64, l: i64| t > last || match r.until { Some(Until::Moment(u)) => t > u, Some(Until::Day(d)) => l.div_euclid(DAY) > d, Some(Until::Local(u)) => l > u, None => false };
        let p0 = r.period(day);
        // A day of leeway for the zone.
        let near = r.period(local(from, z).div_euclid(DAY) - 1);
        let mut k = if from <= self.first { 0 } else { ((near - p0).div_euclid(r.interval) - 1).max(0) };
        let mut found = Vec::with_capacity(31);
        let cost = (r.by_day.len() + r.by_month_day.len() + r.by_set_pos.len()) as i64 + match r.freq { Freq::Daily | Freq::Weekly => 10, Freq::Monthly => 30, Freq::Yearly => 200 };
        for _ in 0..FAR {
            let period = p0 + k * r.interval;
            // Beyond any year that a clock shows.
            if period > r.period(2_900_000) { return true }
            r.days_in(period, day, &mut found);
            *work -= cost + 10 * found.len() as i64;
            if *work < 0 { return false }
            for d in &found {
                let l = d * DAY + time;
                if l <= begin { continue }
                let Some(t) = moment(l, z) else { return true };
                if t >= to || ends(t, l) || !f(t) { return true }
            }
            k += 1;
            // Nothing in this period, but it may already be past the end.
            if found.is_empty() { let l = r.period_start(p0 + k * r.interval) * DAY; if moment(l, z).is_none_or(|t| t >= to || ends(t, l)) { return true } }
        }
        false
    }
    /// The last start, counted out once when the event is stored. `None` when it goes on for ever.
    pub fn end(&self) -> Option<i64> { Some(self.more.iter().copied().fold(self.of_rule()?, i64::max)) }
    fn of_rule(&self) -> Option<i64> {
        Some(match self.rule {
            None => self.first,
            Some(r) => match (r.count, r.until) {
                (None, None) => return None,
                (Some(n), _) => self.counted(r, n, &mut ONE.clone()).0,
                // Where that lies is known to the day without going there.
                (None, Some(Until::Moment(t))) => t.max(self.first),
                (None, Some(Until::Day(d))) => ((d + 2) * DAY * 1000).max(self.first),
                (None, Some(Until::Local(l))) => ((l + DAY) * 1000).max(self.first),
            },
        })
    }
    /// Counts a rule out that has a COUNT, for no more than `work`. When that is not enough it gives the last start that is certain: what
    /// the rule becomes when it ends there.
    pub fn cut(&self, work: &mut i64) -> Option<Rule> {
        let r = self.rule?;
        let mut mine = ONE.min(*work);
        let had = mine;
        let (last, whole) = self.counted(r, r.count?, &mut mine);
        *work -= had - mine.max(0);
        (!whole).then(|| Rule { count: None, until: Some(if self.all_day { Until::Day(last.div_euclid(DAY * 1000)) } else { Until::Moment(last) }), ..r.clone() })
    }
    fn counted(&self, r: &Rule, n: i64, work: &mut i64) -> (i64, bool) {
        if matches!(r.freq, Freq::Daily | Freq::Weekly) && r.by_month.is_empty() && r.by_month_day.is_empty() && r.by_set_pos.is_empty() && (r.freq == Freq::Weekly || r.by_day.is_empty()) { return (self.reckoned(r, n), true) }
        let (mut left, mut end) = (n, self.first);
        let whole = self.walk(None, self.first, i64::MAX, work, |t| { left -= 1; end = t; left > 0 });
        (end, whole)
    }
    /// Where every period is like the others nothing has to be counted.
    fn reckoned(&self, r: &Rule, n: i64) -> i64 {
        let z = self.zone();
        let begin = local(self.first, z);
        let (day, time) = (begin.div_euclid(DAY), begin.rem_euclid(DAY));
        let (p0, mut on) = (r.period(day), vec![]);
        r.days_in(p0, day, &mut on);
        on.retain(|d| *d > day);
        if n < 2 { return self.first }
        let left = n - 2;
        let at = if left < on.len() as i64 { on[left as usize] } else {
            let left = left - on.len() as i64;
            r.days_in(p0 + r.interval, day, &mut on);
            let each = on.len() as i64;
            let Some(p) = (left / each).checked_mul(r.interval).and_then(|p| p.checked_add(p0 + r.interval)).filter(|p| *p <= r.period(2_900_000)) else { return i64::MAX };
            r.days_in(p, day, &mut on);
            on[(left % each) as usize]
        };
        moment(at * DAY + time, z).unwrap_or(i64::MAX)
    }
    /// Whether this is one of its starts.
    pub fn has(&self, t: i64) -> bool { self.starts(t, t + 1, 1).first() == Some(&t) }
}
impl Rule {
    fn period_start(&self, period: i64) -> i64 {
        match self.freq { Freq::Daily => period, Freq::Weekly => period * 7 - 3 + i64::from(self.week_start), Freq::Monthly => days(period.div_euclid(12), period.rem_euclid(12) as u32 + 1, 1), Freq::Yearly => days(period, 1, 1) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::zones::zone;

    fn at(s: &str, z: &TimeZone) -> i64 { let (d, t, _) = stamp(s).unwrap(); moment(d * DAY + t.unwrap_or(0), z).unwrap() }
    /// The starts as the clocks there show them.
    fn list(rule: &str, first: &str, zone_name: &str, from: &str, to: &str) -> Vec<String> {
        let (z, r) = (zone(zone_name).unwrap(), Rule::parse(rule).unwrap_or_else(|| panic!("{rule}")));
        let s = Series { first: at(first, &z), all_day: false, zone: &z, rule: Some(&r), last: None, more: &[], without: &[] };
        s.starts(at(from, &z), at(to, &z), 1000).into_iter().map(|t| write_time(local(t, &z))).collect()
    }

    /// What python-dateutil 2.8.2 says about 400 rules, among them all kinds from the RFC. See the head of the file.
    #[test]
    fn agrees_with_another_program() {
        let mut n = 0;
        for l in include_str!("../../tests/fixture/repeats.txt").lines().filter(|l| !l.starts_with('#')) {
            let [rule, first, zone, from, to, want] = l.split('|').collect::<Vec<_>>()[..] else { panic!("{l}") };
            assert_eq!(list(rule, first, zone, from, to).join(","), want, "{rule} from {first} in {zone}, {from} to {to}");
            // Written and read again it is the same rule.
            let r = Rule::parse(rule).unwrap();
            assert_eq!(Rule::parse(&r.write()), Some(r), "{rule}");
            n += 1;
        }
        assert!(n >= 400);
    }
    #[test]
    fn nine_o_clock_stays_nine_o_clock() {
        let z = zone("America/New_York").unwrap();
        let r = Rule::parse("FREQ=WEEKLY;BYDAY=MO").unwrap();
        let s = Series { first: at("20260302T090000", &z), all_day: false, zone: &z, rule: Some(&r), last: None, more: &[], without: &[] };
        let v = s.starts(0, i64::MAX, 3);
        // The clocks change on 8 March, so one week is an hour shorter.
        assert_eq!((v[1] - v[0], v[2] - v[1]), (7 * 86_400_000 - 3_600_000, 7 * 86_400_000));
        // A whole day knows no zone.
        let s = Series { first: days(2026, 3, 2) * DAY * 1000, all_day: true, zone: &z, rule: Some(&r), last: None, more: &[], without: &[] };
        assert!(s.starts(0, i64::MAX, 50).iter().all(|t| t % 86_400_000 == 0));
    }
    /// Reckoned and counted, the end is the same.
    #[test]
    fn the_end_is_reckoned_right() {
        let z = zone("America/New_York").unwrap();
        for rule in ["FREQ=DAILY", "FREQ=DAILY;INTERVAL=3", "FREQ=WEEKLY", "FREQ=WEEKLY;BYDAY=MO,WE,SU", "FREQ=WEEKLY;INTERVAL=2;WKST=SU;BYDAY=SA,SU,TU", "FREQ=WEEKLY;BYDAY=TU"] {
            for first in ["20260302T023000", "20260304T090000", "20261101T013000"] { for n in 1..40 {
                let r = Rule::parse(&format!("{rule};COUNT={n}")).unwrap();
                let s = Series { first: at(first, &z), all_day: false, zone: &z, rule: Some(&r), last: None, more: &[], without: &[] };
                let mut all = vec![];
                s.walk(None, s.first, i64::MAX, &mut i64::MAX.clone(), |t| { all.push(t); (all.len() as i64) < n });
                assert_eq!((s.end(), s.cut(&mut 0)), (all.last().copied(), None), "{rule} {first} {n}");
            } }
        }
    }
    #[test]
    fn what_cannot_be_counted_ends_where_it_is_certain() {
        let z = TimeZone::UTC;
        let r = Rule::parse("FREQ=MONTHLY;COUNT=99999999").unwrap();
        let s = Series { first: at("20260302T090000", &z), all_day: false, zone: &z, rule: Some(&r), last: None, more: &[], without: &[] };
        assert_eq!(s.cut(&mut 0).unwrap().write(), "FREQ=MONTHLY;UNTIL=20260302T090000Z");
        let (mut work, mut n) = (WORK, 0);
        while work > 0 { let cut = s.cut(&mut work).unwrap(); assert!(cut.count.is_none() && cut.until.is_some()); n += 1 }
        assert!(n <= 12);
    }
    #[test]
    fn extra_and_missing_times() {
        let z = TimeZone::UTC;
        let r = Rule::parse("FREQ=DAILY;COUNT=5").unwrap();
        let t = |d: i64| d * 86_400_000;
        let s = Series { first: t(10), all_day: false, zone: &z, rule: Some(&r), last: None, more: &[t(12), t(30)], without: &[t(11)] };
        assert_eq!(s.starts(0, i64::MAX, 100), [t(10), t(12), t(13), t(14), t(30)]);
        assert_eq!((s.end(), s.has(t(11)), s.has(t(13)), s.has(t(13) + 1)), (Some(t(30)), false, true, false));
        // Known from when it was stored, the end is not counted again.
        assert_eq!(Series { last: Some(t(14)), more: &[], ..s }.starts(t(13), t(99), 100), [t(13), t(14)]);
    }
    #[test]
    fn strange_rules_are_no_rules() {
        for s in ["", "FREQ=", "FREQ=SECONDLY", "FREQ=HOURLY", "BYDAY=MO", "FREQ=DAILY;INTERVAL=0", "FREQ=DAILY;INTERVAL=-1", "FREQ=DAILY;COUNT=0", "FREQ=WEEKLY;BYDAY=XX", "FREQ=WEEKLY;BYDAY=é", "FREQ=MONTHLY;BYDAY=99MO", "FREQ=MONTHLY;BYMONTHDAY=32", "FREQ=YEARLY;BYMONTH=13",
            "FREQ=DAILY;UNTIL=x", "FREQ=DAILY;UNTIL=20260231", "FREQ=YEARLY;BYWEEKNO=3", "FREQ=DAILY;NONSENSE=1", "FREQ", ";;;", "FREQ=WEEKLY;BYDAY=0MO"] { assert_eq!(Rule::parse(s), None, "{s}") }
        assert!(Rule::parse("rrule:freq=daily;byhour=9;x-more=1").is_some());
    }
    #[test]
    fn hostile_rules_cost_little() {
        let z = zone("Europe/Berlin").unwrap();
        let begun = std::time::Instant::now();
        for rule in ["FREQ=DAILY;COUNT=999999999999", "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30", "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30;COUNT=9", "FREQ=DAILY;INTERVAL=99999999999", "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR,SA,SU;BYSETPOS=-366", "FREQ=DAILY;UNTIL=99991231T235959Z", "FREQ=YEARLY;INTERVAL=1000;BYDAY=MO"] {
            let r = Rule::parse(rule).unwrap();
            for first in ["00010101T000000", "19700101T000000", "20260301T000000", "99991231T000000"] {
                let Some(first) = stamp(first).and_then(|(d, _, _)| moment(d * DAY, &z)) else { continue };
                let s = Series { first, all_day: false, zone: &z, rule: Some(&r), last: None, more: &[], without: &[] };
                let _ = (s.end(), s.starts(1_772_000_000_000, 1_772_600_000_000, 100), s.starts(i64::MIN, i64::MAX, 5), s.has(5));
            }
        }
        assert!(begun.elapsed().as_secs() < 5, "{:?}", begun.elapsed());
    }
}
