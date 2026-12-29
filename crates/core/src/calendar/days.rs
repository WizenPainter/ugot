//! Days, hours and what lies side by side, without any drawing. Every day on the grid has 24 hours by the clock on
//! the wall, also those with 23 or 25: an event stands where its clock says, and its length is only taken from the
//! real time where the clock goes back in between.

use crate::zones::Zone;
use chrono::{Datelike, Duration, NaiveDate, Timelike, Weekday};

pub const DAY: i32 = 1440;
pub const MS: i64 = 86_400_000;
/// What dragging keeps to, in minutes.
pub const SNAP: i32 = 15;

/// Days are counted, so that a week over New Year is nothing special.
pub fn date(day: i32) -> NaiveDate { NaiveDate::from_num_days_from_ce_opt(day).unwrap_or_default() }
/// 1 January 1970, from which `flights` count their days.
pub const EPOCH: i32 = 719_163;
pub fn number(d: NaiveDate) -> i32 { d.num_days_from_ce() }
/// Whole days are kept as midnights in UTC.
pub fn whole(day: i32) -> i64 { (i64::from(day) - i64::from(number(NaiveDate::default()))) * MS }
pub fn whole_day(at: i64) -> i32 { (at.div_euclid(MS)) as i32 + number(NaiveDate::default()) }

/// The day and the minute the clock shows there.
pub fn spot(z: &Zone, at: i64) -> (i32, i32) { let t = z.clock(at); (number(t.date()), (t.hour() * 60 + t.minute()) as i32) }
/// The moment the clock shows this. An hour that is skipped counts as the next one.
pub fn moment(z: &Zone, day: i32, minute: i32) -> i64 {
    let t = date(day + minute.div_euclid(DAY)).and_hms_opt(0, 0, 0).unwrap_or_default() + Duration::minutes(i64::from(minute.rem_euclid(DAY)));
    z.moment(t).unwrap_or_default()
}

/// What of an event is on one day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece { pub day: i32, pub from: i32, pub to: i32, /// Whether it begins and ends on this day.
    pub first: bool, pub last: bool }

pub fn pieces(z: &Zone, start: i64, end: i64) -> Vec<Piece> {
    let ((d, m), (mut e, mut n)) = (spot(z, start), spot(z, end.max(start)));
    if e == d && n <= m { n = m + ((end - start).max(0) / 60_000) as i32 }
    else if e > d && n == 0 { (e, n) = (e - 1, DAY) }
    (d..=e).map(|day| Piece { day, from: if day == d { m } else { 0 }, to: if day == e { n.min(DAY) } else { DAY }, first: day == d, last: day == e }).collect()
}

/// Where it lies in its day, as shares of the width. `over`: on top of an earlier one, whose title stays free.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Beside { pub left: f32, pub wide: f32, pub over: bool }

/// So much later, in minutes, an event may lie on another without hiding its title.
const APART: i32 = 30;
/// How far it is moved in then.
const IN: f32 = 0.14;

/// Events of one day, as minutes from and to. Those that begin together lie side by side, and one with room to its right takes it.
/// Those that begin later lie on top, a little to the right, so that all stay wide enough to be read. To be drawn in the order of their start.
pub fn beside(spans: &[(i32, i32)]) -> Vec<Beside> {
    let mut order: Vec<usize> = (0..spans.len()).collect();
    order.sort_by_key(|i| (spans[*i].0, -spans[*i].1, *i));
    let mut out = vec![Beside { left: 0., wide: 1., over: false }; spans.len()];
    let mut i = 0;
    while i < order.len() {
        let (begin, mut till, mut n) = (spans[order[i]].0, spans[order[i]].1, i + 1);
        while n < order.len() && spans[order[n]].0 < (spans[order[n - 1]].0 + APART).min(till) { till = till.max(spans[order[n]].1); n += 1 }
        let group = &order[i..n];
        let under: Vec<Beside> = order[..i].iter().filter(|j| spans[**j].0 < till && begin < spans[**j].1).map(|j| out[*j]).collect();
        let (on, free) = under.iter().fold((0f32, 0f32), |m, b| (m.0.max(b.left + IN), m.1.max(b.left + b.wide)));
        // Beside them where that is nearly as wide.
        let (base, over) = if under.is_empty() { (0., false) } else if 1. - free >= (1. - on) * 0.55 { (free, false) } else { (on.min(0.6), true) };
        let (mut ends, mut at): (Vec<i32>, Vec<usize>) = (vec![], vec![]);
        for &k in group {
            let c = ends.iter().position(|e| *e <= spans[k].0).unwrap_or_else(|| { ends.push(0); ends.len() - 1 });
            ends[c] = spans[k].1;
            at.push(c);
        }
        let one = (1. - base) / ends.len() as f32;
        for (x, &k) in group.iter().enumerate() {
            let free = (at[x] + 1..ends.len()).take_while(|c| !group.iter().zip(&at).any(|(&o, a)| a == c && spans[o].0 < spans[k].1 && spans[k].0 < spans[o].1)).count();
            out[k] = Beside { left: base + one * at[x] as f32, wide: one * (1 + free) as f32, over };
        }
        i = n;
    }
    out
}

/// How many minutes of each can be seen until another one lies on it or begins below it.
pub fn clear(spans: &[(i32, i32)], at: &[Beside]) -> Vec<i32> {
    (0..spans.len()).map(|i| {
        let (from, a) = (spans[i].0, at[i]);
        spans.iter().zip(at).filter(|(s, b)| s.0 > from && b.left < a.left + a.wide - 0.001 && a.left < b.left + b.wide - 0.001).map(|(s, _)| s.0 - from).min().unwrap_or(DAY)
    }).collect()
}

/// Bars over several days, each in the first row that is free: the first and last day of each, to its row.
pub fn rows(bars: &[(i32, i32)]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..bars.len()).collect();
    order.sort_by_key(|i| (bars[*i].0, -bars[*i].1, *i));
    let (mut out, mut ends): (Vec<usize>, Vec<i32>) = (vec![0; bars.len()], vec![]);
    for i in order {
        let r = ends.iter().position(|e| *e < bars[i].0).unwrap_or_else(|| { ends.push(0); ends.len() - 1 });
        (ends[r], out[i]) = (bars[i].1, r);
    }
    out
}

/// The day a week begins with, by the region of a language such as "en-US". As Unicode lists them.
pub fn week_start(locale: &str) -> Weekday {
    const SUNDAY: &str = "AG AS BD BR BS BT BW BZ CA CO DM DO ET GT GU HK HN ID IL IN JM JP KE KH KR LA MH MM MO MT MX MZ NI NP PA PE PH PK PR PT PY SA SG SV TH TT TW UM US VE VI WS YE ZA ZW";
    const SATURDAY: &str = "AF BH DJ DZ EG IQ IR JO KW LY OM QA SD SY";
    let region = locale.split(['-', '_', '.', '@']).skip(1).find(|p| p.len() == 2).map(str::to_uppercase);
    // Without a region: where most who speak it are.
    let region = region.unwrap_or_else(|| match locale { "en" => "US", "ja" => "JP", "ko" => "KR", _ => "" }.into());
    let has = |l: &str| l.split(' ').any(|r| r == region);
    if has(SUNDAY) { Weekday::Sun } else if has(SATURDAY) { Weekday::Sat } else if region == "MV" { Weekday::Fri } else { Weekday::Mon }
}
/// The first day of the week this day is in.
pub fn week_of(day: i32, start: Weekday) -> i32 { day - date(day).weekday().days_since(start) as i32 }

#[cfg(test)]
mod tests {
    use super::*;
    fn z(id: &str) -> Zone { Zone::by_id(id).unwrap() }
    fn day(y: i32, m: u32, d: u32) -> i32 { number(NaiveDate::from_ymd_opt(y, m, d).unwrap()) }
    fn b(left: f32, wide: f32) -> Beside { Beside { left, wide, over: false } }

    #[test]
    fn overlaps_lie_side_by_side() {
        assert_eq!(beside(&[]), []);
        // One after the other each has all the room.
        assert_eq!(beside(&[(540, 600), (600, 660)]), [b(0., 1.), b(0., 1.)]);
        // Beginning together they share it, and the third has the second's place when that is over.
        assert_eq!(beside(&[(540, 660), (550, 570), (575, 640)]), [b(0., 0.5), b(0.5, 0.5), b(0.5, 0.5)]);
        // Where a column is free, the one before it takes it.
        assert_eq!(beside(&[(540, 720), (540, 560), (540, 640), (565, 620)])[3].wide, beside(&[(540, 720), (540, 560), (540, 640)])[1].wide);
        // Half an hour later it lies on top, under the title.
        assert_eq!(beside(&[(540, 720), (600, 660)]), [b(0., 1.), Beside { left: 0.14, wide: 0.86, over: true }]);
        // Beside the one that is left when there is as much room.
        assert_eq!(beside(&[(540, 720), (540, 600), (630, 700)])[2], b(0.5, 0.5));
        // The order they come in does not matter, and no title is hidden.
        let many: Vec<(i32, i32)> = (0..60).map(|i| { let from = (i * 397) % 1300; (from, from + 22 + (i * 53) % 120) }).collect();
        let out = beside(&many);
        for i in 0..many.len() {
            assert!(out[i].left >= 0. && out[i].left + out[i].wide < 1.001 && out[i].wide > 0.05, "{:?}", out[i]);
            for j in 0..many.len() {
                if i == j || many[i].0 < many[j].0 || many[i].0 >= many[j].1 { continue }
                let (p, q) = (out[i], out[j]);
                assert!(p.left + 0.001 >= q.left + q.wide || q.left + 0.001 >= p.left + p.wide || many[i].0 >= many[j].0 + APART, "{:?} {:?}", many[i], many[j]);
            }
        }
    }
    #[test]
    fn whole_days_take_the_first_free_row() {
        assert_eq!(rows(&[(1, 3), (2, 2), (4, 5), (3, 3)]), [0, 1, 0, 1]);
        let d = day(2027, 3, 1);
        assert_eq!((whole_day(whole(d)), whole(day(1970, 1, 2))), (d, MS));
    }
    #[test]
    fn days_with_23_and_25_hours() {
        let madrid = z("Europe/Madrid");
        // The clocks go forward on 28 March 2027 at 2, and back on 31 October at 3.
        let (short, long) = (day(2027, 3, 28), day(2027, 10, 31));
        assert_eq!((moment(&madrid, short + 1, 0) - moment(&madrid, short, 0), moment(&madrid, long + 1, 0) - moment(&madrid, long, 0)), (23 * 3_600_000, 25 * 3_600_000));
        // Nine is nine on every day.
        for d in [short - 1, short, long, long + 1] { assert_eq!(spot(&madrid, moment(&madrid, d, 540)), (d, 540)) }
        assert_eq!(spot(&madrid, moment(&madrid, short, 150)), (short, 210), "the skipped hour is the next one");
        // An hour that begins before the clock goes back: 2:45 to 2:45. It still has the length of an hour.
        let at = moment(&madrid, long, 165);
        assert_eq!(pieces(&madrid, at, at + 3_600_000), [Piece { day: long, from: 165, to: 225, first: true, last: true }]);
        let at = moment(&madrid, short, 90);
        assert_eq!(pieces(&madrid, at, at + 3_600_000), [Piece { day: short, from: 90, to: 210, first: true, last: true }]);
    }
    #[test]
    fn over_midnight_there_are_two_pieces() {
        let utc = Zone::fixed(0).unwrap();
        let d = day(2027, 1, 1);
        let p = pieces(&utc, moment(&utc, d, 1380), moment(&utc, d + 1, 60));
        assert_eq!(p.iter().map(|p| (p.day, p.from, p.to, p.first, p.last)).collect::<Vec<_>>(), [(d, 1380, DAY, true, false), (d + 1, 0, 60, false, true)]);
        assert_eq!(pieces(&utc, moment(&utc, d, 1380), moment(&utc, d, DAY)), [Piece { day: d, from: 1380, to: DAY, first: true, last: true }]);
        assert_eq!(pieces(&utc, moment(&utc, d, 60), moment(&utc, d, 60)).len(), 1);
    }
    #[test]
    fn weeks_begin_where_people_say() {
        for (l, w) in [("en-US", Weekday::Sun), ("es-MX", Weekday::Sun), ("pt_BR.UTF-8", Weekday::Sun), ("de-DE", Weekday::Mon), ("en-GB", Weekday::Mon), ("fr", Weekday::Mon), ("ja", Weekday::Sun), ("zh-Hant-TW", Weekday::Sun), ("ar-EG", Weekday::Sat), ("", Weekday::Mon)] { assert_eq!(week_start(l), w, "{l}") }
        let friday = day(2027, 1, 1);
        assert_eq!([Weekday::Mon, Weekday::Sun, Weekday::Sat, Weekday::Fri].map(|w| friday - week_of(friday, w)), [4, 5, 6, 0]);
    }
}
