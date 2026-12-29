//! How an event repeats, as people put it together: every so many days, weeks, months or years, on which of them, and until when.
//! Between the rule that a calendar keeps ([`Rule`]) and the words and buttons on the screen.

use super::{days::{date, moment, number, week_of, whole_day}, repeats::{Freq, Rule, Series, Until}, words::own_day, EventDraft};
use crate::{format, lang::{mark, tr}, zones::Zone};
use chrono::{Datelike, Weekday};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit { Day, Week, Month, Year }
/// Where in its month it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place { Day(u32), LastDay, /// The first to fourth of a weekday, from Monday, 0, or the last one, −1.
    Nth(i32, u8) }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End { Never, /// The last day it may be on, in the event's own zone.
    On(i32), Times(u32) }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern { pub unit: Unit, pub every: u32, /// In weeks: the days, from Monday, 0.
    pub weekdays: Vec<u8>, /// In months and years.
    pub place: Place, pub end: End }

/// More makes no sense to anybody.
pub const MOST_EVERY: u32 = 999;
pub const MOST_TIMES: u32 = 9999;

const NTH: [[&str; 7]; 5] = [
    [mark("on the first Monday"), mark("on the first Tuesday"), mark("on the first Wednesday"), mark("on the first Thursday"), mark("on the first Friday"), mark("on the first Saturday"), mark("on the first Sunday")],
    [mark("on the second Monday"), mark("on the second Tuesday"), mark("on the second Wednesday"), mark("on the second Thursday"), mark("on the second Friday"), mark("on the second Saturday"), mark("on the second Sunday")],
    [mark("on the third Monday"), mark("on the third Tuesday"), mark("on the third Wednesday"), mark("on the third Thursday"), mark("on the third Friday"), mark("on the third Saturday"), mark("on the third Sunday")],
    [mark("on the fourth Monday"), mark("on the fourth Tuesday"), mark("on the fourth Wednesday"), mark("on the fourth Thursday"), mark("on the fourth Friday"), mark("on the fourth Saturday"), mark("on the fourth Sunday")],
    [mark("on the last Monday"), mark("on the last Tuesday"), mark("on the last Wednesday"), mark("on the last Thursday"), mark("on the last Friday"), mark("on the last Saturday"), mark("on the last Sunday")],
];

fn zone(d: &EventDraft) -> Zone { if d.all_day { Zone::fixed(0).unwrap_or_else(Zone::here) } else { Zone::by_id(&d.zone).unwrap_or_else(Zone::here) } }
fn weekday(day: i32) -> u8 { date(day).weekday().num_days_from_monday() as u8 }
fn month_long(day: i32) -> u32 { let d = date(day); super::zones::month_length(i64::from(d.year()), d.month()) }

impl Place {
    /// "on day 14", "on the second Tuesday", "on the last day".
    pub fn say(self) -> String {
        match self {
            Place::Day(n) => t!("on day {n}||of a month"),
            Place::LastDay => t!("on the last day||of a month").into(),
            Place::Nth(n, d) => tr(NTH[if n < 0 { 4 } else { (n - 1).clamp(0, 3) as usize }][usize::from(d.min(6))]).into(),
        }
    }
}
/// What a day can be in its month: its number, its weekday counted from the front and from the back, and the last one.
pub fn places(day: i32) -> Vec<Place> {
    let (n, long, w) = (date(day).day(), month_long(day), weekday(day));
    let mut all = vec![Place::Day(n)];
    if n <= 28 { all.push(Place::Nth((n as i32 - 1) / 7 + 1, w)) }
    if n + 7 > long { all.push(Place::Nth(-1, w)) }
    if n == long { all.push(Place::LastDay) }
    all
}

impl Pattern {
    /// The usual one of a unit, for an event on this day.
    pub fn usual(unit: Unit, day: i32) -> Self { Self { unit, every: 1, weekdays: vec![weekday(day)], place: Place::Day(date(day).day()), end: End::Never } }
    /// `None` for a rule that says more than this, which then has to stay as it is.
    pub fn read(rule: &str, d: &EventDraft) -> Option<Self> {
        let r = Rule::parse(rule)?;
        let day = own_day(d);
        let mut p = Self::usual(match r.freq { Freq::Daily => Unit::Day, Freq::Weekly => Unit::Week, Freq::Monthly => Unit::Month, Freq::Yearly => Unit::Year }, day);
        p.every = u32::try_from(r.interval).ok().filter(|n| *n <= MOST_EVERY)?;
        p.end = match (r.count, r.until) {
            (Some(n), None) => End::Times(u32::try_from(n).ok().filter(|n| *n <= MOST_TIMES)?),
            (None, Some(u)) => { let z = if d.all_day { super::zones::utc() } else { super::zones::zone(&d.zone).unwrap_or_else(super::zones::system) }; End::On(whole_day(u.last(d.start, &z) * 86_400_000)) }
            (None, None) => End::Never, _ => return None,
        };
        let plain = r.by_day.iter().all(|x| x.0 == 0);
        if r.by_month.len() > 1 || r.by_month.first().is_some_and(|m| r.freq != Freq::Yearly || *m != date(day).month()) { return None }
        if !matches!(r.freq, Freq::Monthly | Freq::Yearly) && !(r.by_month_day.is_empty() && r.by_set_pos.is_empty() && plain) { return None }
        match r.freq {
            // "Every day, Monday to Friday" is the same as every week on these.
            Freq::Daily if !r.by_day.is_empty() => { if p.every != 1 { return None } p.unit = Unit::Week }
            _ => {}
        }
        if p.unit == Unit::Week { if !r.by_day.is_empty() { p.weekdays = r.by_day.iter().map(|x| x.1).collect(); p.weekdays.sort_unstable(); p.weekdays.dedup() } return Some(p) }
        if p.unit == Unit::Day { return Some(p) }
        p.place = match (&r.by_month_day[..], &r.by_day[..], &r.by_set_pos[..]) {
            ([], [], []) => p.place, ([-1], [], []) => Place::LastDay,
            ([n], [], []) if *n > 0 && (r.freq == Freq::Monthly || *n as u32 == date(day).day()) => Place::Day(*n as u32),
            // Without its month a yearly one would be counted from January.
            ([], [(n, w)], []) if matches!(n, -1 | 1..=4) && (r.freq == Freq::Monthly || !r.by_month.is_empty()) => Place::Nth(*n, *w),
            // As Outlook writes it.
            ([], [(0, w)], [n]) if matches!(n, -1 | 1..=4) && (r.freq == Freq::Monthly || !r.by_month.is_empty()) => Place::Nth(*n, *w),
            _ => return None,
        };
        Some(p)
    }
    /// The rule for a calendar. `week_start`: the day weeks begin with, from Monday, 0, which counts for every second week.
    pub fn write(&self, d: &EventDraft, week_start: u8) -> String {
        let day = own_day(d);
        let mut r = Rule { freq: match self.unit { Unit::Day => Freq::Daily, Unit::Week => Freq::Weekly, Unit::Month => Freq::Monthly, Unit::Year => Freq::Yearly }, interval: i64::from(self.every.clamp(1, MOST_EVERY)),
            count: None, until: None, by_day: vec![], by_month_day: vec![], by_month: vec![], by_set_pos: vec![], week_start: 0 };
        match (self.unit, self.place) {
            (Unit::Day, _) => {}
            (Unit::Week, _) => {
                let mut on = self.weekdays.clone();
                if on.is_empty() { on.push(weekday(day)) }
                on.sort_unstable(); on.dedup();
                if r.interval > 1 && on.len() > 1 { r.week_start = week_start.min(6) }
                r.by_day = on.into_iter().map(|w| (0, w.min(6))).collect();
            }
            (Unit::Month, Place::Day(n)) => r.by_month_day = vec![n.clamp(1, 31) as i32],
            (Unit::Year, Place::Day(_)) => {}
            (_, p) => {
                if self.unit == Unit::Year { r.by_month = vec![date(day).month()] }
                match p { Place::Nth(n, w) => r.by_day = vec![(n, w.min(6))], _ => r.by_month_day = vec![-1] }
            }
        }
        match self.end {
            End::Never => {}
            End::Times(n) => r.count = Some(i64::from(n.clamp(1, MOST_TIMES))),
            // Through the whole of that day where the event is.
            End::On(last) => r.until = Some(if d.all_day { Until::Day(super::days::whole(last.max(day)) / 86_400_000) } else { Until::Moment(moment(&zone(d), last.max(day) + 1, 0) - 1000) }),
        }
        r.write()
    }
    /// "Every 2 weeks on Mon, Wed, until Friday 30 January 2027".
    pub fn say(&self, day: i32) -> String {
        let n = i64::from(self.every);
        let name = |w: &u8| format::write_there(date(week_of(day, Weekday::Mon) + i32::from(*w)).and_time(Default::default()), format::WEEKDAY);
        let said = match (self.unit, self.place) {
            (Unit::Day, _) => if n == 1 { t!("Every day").into() } else { n!(n, "Every {n} day", "Every {n} days") },
            (Unit::Week, _) if n == 1 && self.weekdays == [0, 1, 2, 3, 4] => t!("Every weekday").into(),
            (Unit::Week, _) if n == 1 && self.weekdays.len() == 7 => t!("Every day").into(),
            (Unit::Week, _) => { let on = self.weekdays.iter().map(name).collect::<Vec<_>>().join(", "); if n == 1 { t!("Every week on {on}") } else { n!(n, "Every {n} week on {on}", "Every {n} weeks on {on}") } }
            (Unit::Month, Place::Day(on)) => if n == 1 { t!("Every month on day {on}") } else { n!(n, "Every {n} month on day {on}", "Every {n} months on day {on}") },
            (Unit::Month, p) => { let on = p.say(); if n == 1 { t!("Every month {on}||on the second Tuesday") } else { n!(n, "Every {n} month {on}||on the second Tuesday", "Every {n} months {on}||on the second Tuesday") } }
            (Unit::Year, Place::Day(_)) => { let on = format::write_there(date(day).and_time(Default::default()), format::DAY); if n == 1 { t!("Every year on {on}||a date") } else { n!(n, "Every {n} year on {on}||a date", "Every {n} years on {on}||a date") } }
            (Unit::Year, p) => { let (on, month) = (p.say(), format::write_there(date(day).and_time(Default::default()), "%B")); if n == 1 { t!("Every year {on} in {month}||on the second Tuesday") } else { n!(n, "Every {n} year {on} in {month}||on the second Tuesday", "Every {n} years {on} in {month}||on the second Tuesday") } }
        };
        match self.end {
            End::Never => said,
            End::On(t) => t!("{said}, until {}||repeats, a date", format::write_there(date(t).and_time(Default::default()), format::LONG_DAY)),
            End::Times(n) => format!("{said}, {}", n!(i64::from(n), "{n} time", "{n} times")),
        }
    }
    /// What people do not expect: a month without that day is left out.
    pub fn note(&self, day: i32) -> Option<String> {
        match (self.unit, self.place) {
            (Unit::Month, Place::Day(n)) if n > 28 => Some(t!("Months without a day {n} are left out.")),
            (Unit::Year, Place::Day(29)) if date(day).month() == 2 => Some(t!("Only in years that have this day.").into()),
            _ => None,
        }
    }
}

/// How a rule repeats, in words. What says more than a [`Pattern`] is called a rule of its own.
pub fn say(rule: &str, d: &EventDraft) -> String {
    if rule.is_empty() { return t!("Does not repeat").into() }
    match Pattern::read(rule, d) { Some(p) => p.say(own_day(d)), None => t!("By a rule of its own").into() }
}
/// When it is on, from its first time, at most so many.
pub fn next(rule: &str, d: &EventDraft, most: usize) -> Vec<i64> {
    let rule = Rule::parse(rule);
    let z = super::zones::zone(&d.zone).unwrap_or_else(super::zones::system);
    Series { first: d.start, all_day: d.all_day, zone: &z, rule: rule.as_ref(), last: None, more: &[], without: &[] }.starts(d.start, i64::MAX / 4, most)
}
/// The first day, from the event's own, that the rule names. A new event moves there: its first time always counts, and nobody
/// who says "every Tuesday" wants a Monday as well.
pub fn begins(rule: &str, d: &EventDraft) -> i32 {
    let day = own_day(d);
    let Some(p) = Pattern::read(rule, d) else { return day };
    let fits = |x: i32| match (p.unit, p.place) {
        (Unit::Day, _) | (Unit::Year, Place::Day(_)) => true, (Unit::Week, _) => p.weekdays.contains(&weekday(x)),
        (Unit::Month, Place::Day(n)) => date(x).day() == n,
        (_, q) => (p.unit == Unit::Month || date(x).month() == date(day).month()) && places(x).contains(&q),
    };
    (day..day + 800).find(|x| fits(*x)).unwrap_or(day)
}
/// The rule of an event that is put on another day before it is kept: Mondays become Tuesdays.
pub fn moved(rule: &str, from: i32, to: i32) -> String { let n = |day: i32| super::days::whole(day) / 86_400_000; super::store::moved_rule(rule, n(from), n(to)) }
/// The usual ones, first not at all, with what it has now.
pub fn choices(d: &EventDraft) -> Vec<String> {
    let day = own_day(d);
    let with = |unit, f: &dyn Fn(&mut Pattern)| { let mut p = Pattern::usual(unit, day); f(&mut p); p.write(d, 0) };
    let mut all = vec![String::new(), with(Unit::Day, &|_| {}), with(Unit::Week, &|p| p.weekdays = vec![0, 1, 2, 3, 4]), with(Unit::Week, &|_| {}), with(Unit::Week, &|p| p.every = 2)];
    for q in places(day).into_iter().take(2) { all.push(with(Unit::Month, &|p| p.place = q)) }
    all.push(with(Unit::Year, &|_| {}));
    if !all.contains(&d.repeats) { all.insert(1, d.repeats.clone()) }
    all
}
/// The day of a date, for an end that was never chosen: some time ahead, as fits the unit.
pub fn later(unit: Unit, day: i32) -> i32 { let d = date(day); match unit { Unit::Day => day + 30, Unit::Week => day + 91, Unit::Month => number(d.with_year(d.year() + 1).unwrap_or(d)).max(day + 365), Unit::Year => number(d.with_year(d.year() + 5).unwrap_or(d)).max(day + 1825) } }

#[cfg(test)]
mod tests {
    use super::*;
    fn event(zone: &str, y: i32, m: u32, day: u32, minute: i32) -> EventDraft {
        let z = Zone::by_id(zone).unwrap();
        let start = moment(&z, number(chrono::NaiveDate::from_ymd_opt(y, m, day).unwrap()), minute);
        super::super::words::blank(1, start, start + 3_600_000, false, &z)
    }
    fn dates(rule: &str, d: &EventDraft, n: usize) -> Vec<String> { let z = zone(d); next(rule, d, n).into_iter().map(|t| z.clock(t).format("%Y-%m-%d %H:%M").to_string()).collect() }

    #[test]
    fn says_and_keeps_what_was_chosen() {
        // A Tuesday, the second of its month.
        let d = event("America/Mexico_City", 2027, 2, 9, 20 * 60);
        let day = own_day(&d);
        let usual = |unit| Pattern::usual(unit, day);
        for (p, rule, words, second) in [
            (Pattern { every: 3, ..usual(Unit::Day) }, "FREQ=DAILY;INTERVAL=3", "Every 3 days", "2027-02-12 20:00"),
            (Pattern { every: 2, weekdays: vec![1, 3], ..usual(Unit::Week) }, "FREQ=WEEKLY;INTERVAL=2;WKST=SU;BYDAY=TU,TH", "Every 2 weeks on Tue, Thu", "2027-02-11 20:00"),
            (Pattern { place: Place::Nth(2, 1), ..usual(Unit::Month) }, "FREQ=MONTHLY;BYDAY=2TU", "Every month on the second Tuesday", "2027-03-09 20:00"),
            (Pattern { place: Place::Nth(-1, 4), every: 2, ..usual(Unit::Month) }, "FREQ=MONTHLY;INTERVAL=2;BYDAY=-1FR", "Every 2 months on the last Friday", "2027-02-26 20:00"),
            (Pattern { place: Place::LastDay, ..usual(Unit::Month) }, "FREQ=MONTHLY;BYMONTHDAY=-1", "Every month on the last day", "2027-02-28 20:00"),
            (Pattern { place: Place::Nth(2, 1), ..usual(Unit::Year) }, "FREQ=YEARLY;BYMONTH=2;BYDAY=2TU", "Every year on the second Tuesday in February", "2028-02-08 20:00"),
            (usual(Unit::Year), "FREQ=YEARLY", "Every year on 9 Feb", "2028-02-09 20:00"),
        ] {
            assert_eq!(p.write(&d, 6), rule);
            assert_eq!(p.say(day), words);
            assert_eq!(dates(rule, &d, 2)[1], second, "{rule}");
            // Read again, it is the same, except that days do not remember weekdays that were not asked for.
            let back = Pattern::read(rule, &d).unwrap();
            assert_eq!((back.unit, back.every, back.place, back.say(day)), (p.unit, p.every, p.place, words.to_string()));
        }
    }
    /// Until a day means through all of it where the event is, though it is another day in London by then.
    #[test]
    fn ends_where_the_event_is() {
        let d = event("America/Mexico_City", 2027, 2, 9, 20 * 60);
        let last = own_day(&d) + 7;
        let p = Pattern { end: End::On(last), ..Pattern::usual(Unit::Week, own_day(&d)) };
        let rule = p.write(&d, 0);
        assert_eq!(rule, "FREQ=WEEKLY;BYDAY=TU;UNTIL=20270217T055959Z");
        assert_eq!(dates(&rule, &d, 9), ["2027-02-09 20:00", "2027-02-16 20:00"]);
        assert_eq!(Pattern::read(&rule, &d).unwrap(), p);
        assert_eq!(say(&rule, &d), "Every week on Tue, until Tuesday 16 February 2027");
        let whole = EventDraft { all_day: true, zone: String::new(), start: super::super::days::whole(own_day(&d)), end: super::super::days::whole(own_day(&d) + 1), ..d };
        let rule = p.write(&whole, 0);
        assert_eq!(rule, "FREQ=WEEKLY;BYDAY=TU;UNTIL=20270216");
        assert_eq!((next(&rule, &whole, 9).len(), Pattern::read(&rule, &whole).unwrap()), (2, p));
    }
    #[test]
    fn keeps_its_hour_and_counts_right() {
        let d = event("Europe/London", 2027, 3, 26, 9 * 60);
        assert_eq!(dates("FREQ=DAILY;COUNT=4", &d, 9), ["2027-03-26 09:00", "2027-03-27 09:00", "2027-03-28 09:00", "2027-03-29 09:00"]);
        let d = event("Asia/Tokyo", 2027, 1, 31, 600);
        assert_eq!(dates("FREQ=MONTHLY;BYMONTHDAY=31", &d, 3), ["2027-01-31 10:00", "2027-03-31 10:00", "2027-05-31 10:00"]);
        assert_eq!(Pattern::usual(Unit::Month, own_day(&d)).note(0).unwrap(), "Months without a day 31 are left out.");
        assert_eq!(places(own_day(&d)), [Place::Day(31), Place::Nth(-1, 6), Place::LastDay]);
    }
    #[test]
    fn a_new_one_begins_on_a_day_of_its_rule() {
        // A Monday.
        let d = event("Europe/London", 2027, 2, 8, 600);
        let day = own_day(&d);
        for (rule, later) in [("FREQ=DAILY", 0), ("FREQ=WEEKLY;BYDAY=TU,TH", 1), ("FREQ=WEEKLY;BYDAY=MO", 0), ("FREQ=MONTHLY;BYDAY=2TU", 1), ("FREQ=MONTHLY;BYDAY=1MO", 21), ("FREQ=MONTHLY;BYMONTHDAY=-1", 20), ("FREQ=MONTHLY;BYDAY=TU,WE;BYSETPOS=3", 0)] { assert_eq!(begins(rule, &d) - day, later, "{rule}") }
    }
    #[test]
    fn follows_its_day() {
        let day = own_day(&event("Europe/London", 2027, 2, 8, 600));
        for (rule, to, want) in [("FREQ=WEEKLY;BYDAY=MO", 1, "FREQ=WEEKLY;BYDAY=TU"), ("FREQ=MONTHLY;BYDAY=2MO", 7, "FREQ=MONTHLY;BYDAY=3MO"), ("FREQ=MONTHLY;BYMONTHDAY=8", 2, "FREQ=MONTHLY;BYMONTHDAY=10"), ("FREQ=DAILY", 3, "FREQ=DAILY"), ("", 3, "")] { assert_eq!(moved(rule, day, day + to), want) }
    }
    /// From a stranger's calendar, and more than the buttons can say.
    #[test]
    fn leaves_other_rules_alone() {
        let d = event("Europe/London", 2027, 2, 8, 600);
        for rule in ["FREQ=MONTHLY;BYDAY=MO,TU;BYSETPOS=1", "FREQ=YEARLY;BYMONTH=1,6", "FREQ=MONTHLY;BYMONTHDAY=1,15", "FREQ=YEARLY;BYDAY=20MO", "FREQ=WEEKLY;BYMONTH=2", "FREQ=MONTHLY;BYDAY=5MO", "nonsense"] {
            assert!(Pattern::read(rule, &d).is_none(), "{rule}");
            assert_eq!(say(rule, &d), "By a rule of its own");
        }
        assert_eq!(say("FREQ=MONTHLY;BYDAY=MO;BYSETPOS=2", &d), "Every month on the second Monday");
        assert_eq!(say("FREQ=DAILY;BYDAY=MO,TU,WE,TH,FR", &d), "Every weekday");
        assert_eq!(choices(&d).len(), 8);
    }
}
