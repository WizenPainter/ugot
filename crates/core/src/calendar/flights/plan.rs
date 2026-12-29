//! When to be at the airport, when to leave for it, and when one is outside again. Every minute has a reason that the user can read.
//!
//! The minutes are rules of thumb and are called that. Where the user, the airline or a source said something, that counts instead.

use super::{airports::{border, distance}, Busy, Flight, Live, Stop};
use crate::zones::Zone;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Luggage { Checked, HandOnly, #[default] NotSaid }

/// What the user chose for a flight, or usually chooses. Nothing here has to be said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choices {
    pub luggage: Luggage,
    /// Checked in online already, or always. `None`: not said.
    pub online: Option<bool>,
    /// A fast lane at security, or a programme such as TSA PreCheck.
    pub fast: bool,
    /// Minutes on top, for whatever happens.
    pub margin: i32,
    /// Minutes to the airport. Without it there is no event for the way there.
    pub travel: Option<i32>,
    /// Minutes before departure at which the airline closes check-in and luggage, if the user looked it up.
    pub closes: Option<i32>,
    /// Minutes before departure at which the user wants to be there, instead of what is recommended.
    pub there: Option<i32>,
    /// Minutes after landing at which the user thinks to be outside.
    pub outside: Option<i32>,
    /// Which events there are beside the flight.
    pub go: bool, pub be: bool, pub out: bool,
}
impl Default for Choices { fn default() -> Self { Self { luggage: Luggage::NotSaid, online: None, fast: false, margin: 15, travel: None, closes: None, there: None, outside: None, go: true, be: true, out: true } } }
impl Choices {
    pub(super) fn checked(&self) -> Self {
        let fit = |m: Option<i32>, most| m.map(|m| m.clamp(0, most));
        Self { margin: self.margin.clamp(0, 600), travel: fit(self.travel, 1440).filter(|m| *m > 0), closes: fit(self.closes, 600), there: fit(self.there, 1440), outside: fit(self.outside, 1440), ..self.clone() }
    }
    /// What is only about one flight is no usual choice.
    pub(super) fn usual(&self) -> Self { Self { closes: None, there: None, outside: None, ..self.checked() } }
}

/// What a click on a reason sets, in [`Choices`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask { Luggage, Online, Fast, Margin, Closes }
/// So many minutes, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reason { pub minutes: i32, pub text: String, pub ask: Option<Ask> }

/// All moments are times to put into the calendar. The recommendation is never a promise, and the window has to call it "recommended".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// When to be at the airport.
    pub recommended: i64,
    /// Together the minutes between that and the departure.
    pub reasons: Vec<Reason>,
    /// What the user chose, or the recommendation.
    pub there: i64,
    /// When check-in and luggage close, and whether the user looked it up. If not, it is what is usual and has to be called that.
    pub closes: Option<(i64, bool)>,
    /// The chosen time is after that, or after boarding begins.
    pub late: bool,
    /// When to leave, if the way is known.
    pub leave: Option<i64>,
    /// When one is outside, and why.
    pub outside: i64, pub after: Vec<Reason>,
}

const MIN: i64 = 60_000;
/// Further than that it is a big plane, and everything around it takes longer.
const FAR: f64 = 3500.;
/// How old a measured queue may be, and how long before the departure it says something.
const FRESH: i64 = 2 * 60 * MIN;
const SOON: i64 = 6 * 60 * MIN;

/// `live` moves the landing, but never the time at the airport: a delay can be taken back, and the gate closes as planned then.
pub fn plan(f: &Flight, c: &Choices, live: Option<&Live>, busy: Option<&Busy>) -> Plan {
    let c = c.checked();
    let (from, to) = (f.from.airport(), f.to.airport());
    let far = from.zip(to).is_none_or(|(a, b)| distance(a, b) > FAR);
    let passport = from.zip(to).is_none_or(|(a, b)| border(a, b));
    let bags = c.luggage != Luggage::HandOnly;
    let reason = |minutes: i32, text: String, ask| Reason { minutes, text, ask };
    let mut before = vec![];
    // How one gets through before boarding begins.
    match f.boards.filter(|b| *b <= f.departs) {
        Some(b) => before.push(reason(((f.departs - b) / MIN) as i32, t!("Boarding starts, as the airline says").into(), None)),
        None => before.push(reason(if far { 50 } else { 35 }, t!("Boarding starts, as a rule of thumb").into(), None)),
    }
    before.push(reason(if far { 20 } else { 15 }, t!("Way to the gate").into(), None));
    if passport { before.push(reason(if far { 20 } else { 15 }, t!("Passport control").into(), None)) }
    let measured = busy.filter(|b| b.airport == f.from.code && f.departs >= b.at && f.departs - b.at <= SOON).and_then(|b| Some((b.minutes(&f.from.terminal, c.fast)?, b)));
    match (measured, c.fast) {
        // It can change until one is there.
        (Some((m, b)), _) => before.push(reason(m.max(10), t!("Security: {} measured {m} min at {}", b.source, crate::format::hour(clock(b.at, &f.from))), None)),
        (None, true) => before.push(reason(15, t!("Security with a fast lane, as a rule of thumb").into(), Some(Ask::Fast))),
        (None, false) => before.push(reason(30, t!("Security, as a rule of thumb").into(), Some(Ask::Fast))),
    }
    let desk = if far { 35 } else { 20 };
    match (c.luggage, c.online) {
        (Luggage::Checked, _) => before.push(reason(desk, t!("Handing in your luggage").into(), Some(Ask::Luggage))),
        (Luggage::NotSaid, _) => before.push(reason(desk, t!("Counted with checked luggage, because you have not said").into(), Some(Ask::Luggage))),
        (Luggage::HandOnly, Some(true)) => {}
        (Luggage::HandOnly, Some(false)) => before.push(reason(desk, t!("Check-in at the airport").into(), Some(Ask::Online))),
        (Luggage::HandOnly, None) => before.push(reason(desk, t!("Counted with check-in at the airport, because you have not said").into(), Some(Ask::Online))),
    }
    let margin = reason(c.margin, t!("Your margin").into(), Some(Ask::Margin));
    before.push(margin.clone());
    let sum = |r: &[Reason]| r.iter().map(|r| r.minutes).sum::<i32>();
    // Or how one gets to the desk before it closes, if that is earlier.
    let needs_desk = bags || c.online != Some(true);
    let close = c.closes.unwrap_or(60);
    if needs_desk {
        let first = if c.closes.is_some() { t!("Check-in and luggage close, as you entered it") } else { t!("Check-in and luggage usually close about then. Your airline says when exactly") };
        let other = vec![reason(close, first.into(), Some(Ask::Closes)), reason(desk, t!("Queue at the desk").into(), Some(if bags { Ask::Luggage } else { Ask::Online })), margin];
        if sum(&other) > sum(&before) { before = other }
    }
    let recommended = down(f.departs - i64::from(sum(&before)) * MIN);
    // What rounding added belongs to the reasons too, so that they can be added up.
    let more = ((f.departs - recommended) / MIN) as i32 - sum(&before);
    if more > 0 { if let Some(m) = before.last_mut() { m.minutes += more; if m.ask == Some(Ask::Margin) { m.text = t!("Your margin, rounded").into() } } }
    let there = c.there.map_or(recommended, |m| f.departs - i64::from(m) * MIN);
    let closes = needs_desk.then_some((f.departs - i64::from(close) * MIN, c.closes.is_some()));
    let late = closes.is_some_and(|x| there > x.0) || there > f.departs - i64::from(before.first().map_or(0, |r| r.minutes).min(60)) * MIN;

    let lands = live.and_then(|l| l.seen.arrives).filter(|_| live.is_some_and(|l| !l.seen.status.over() || l.seen.status == super::Status::Arrived)).unwrap_or(f.arrives);
    let after = match c.outside {
        Some(m) => vec![reason(m, t!("As you entered it").into(), None)],
        None => {
            let mut a = vec![reason(if far { 20 } else { 15 }, t!("Leaving the plane and walking, as a rule of thumb").into(), None)];
            if passport { a.push(reason(if far { 25 } else { 15 }, t!("Passport control, as a rule of thumb").into(), None)) }
            match c.luggage {
                Luggage::Checked => a.push(reason(20, t!("Waiting for your luggage, as a rule of thumb").into(), Some(Ask::Luggage))),
                Luggage::NotSaid => a.push(reason(20, t!("Waiting for checked luggage, because you have not said").into(), Some(Ask::Luggage))),
                Luggage::HandOnly => {}
            }
            a
        }
    };
    Plan { recommended, reasons: before, there, closes, late, leave: c.travel.map(|m| there - i64::from(m) * MIN), outside: lands + i64::from(sum(&after)) * MIN, after }
}
/// To five minutes before.
fn down(ms: i64) -> i64 { ms.div_euclid(5 * MIN) * 5 * MIN }
pub(super) fn clock(ms: i64, at: &Stop) -> chrono::NaiveDateTime { at.airport().and_then(|a| Zone::by_id(a.zone)).unwrap_or_else(Zone::here).clock(ms) }
/// Whether a measured queue is still worth showing.
pub(super) fn fresh(b: &Busy, now: i64) -> bool { (0..=FRESH).contains(&(now - b.at)) }

/// From one flight to the next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    /// Between landing and departure. Negative when the second leaves before the first is there.
    pub minutes: i32,
    /// So many are usually needed. `short`: there are fewer.
    pub needs: i32, pub short: bool,
    /// It goes on from another airport, so far away in kilometres.
    pub other_airport: Option<i32>,
    pub reasons: Vec<Reason>,
    /// Both have the same reservation code.
    pub together: bool,
}
/// Longer than that is a stay and not a connection.
pub(super) const STAY: i64 = 12 * 60 * MIN;
/// The same city, more or less: from Heathrow to Stansted it is 68 kilometres.
const NEAR: f64 = 120.;

/// `None` when the two have nothing to do with each other. Times are those that `live` gave, where it did.
pub fn connection(a: (&Flight, &Choices, Option<&Live>), b: (&Flight, &Choices, Option<&Live>)) -> Option<Connection> {
    let (x, y) = (a.0.to.airport()?, b.0.from.airport()?);
    let km = distance(x, y);
    let lands = a.2.and_then(|l| l.seen.arrives).unwrap_or(a.0.arrives);
    // A delay of the second helps, but nobody should count on it.
    let gap = b.0.departs - lands;
    if km > NEAR || b.0.departs <= a.0.departs || b.0.departs - a.0.arrives > STAY || a.0.arrives - b.0.departs > STAY { return None }
    let r = |minutes: i32, text: &str| Reason { minutes, text: text.into(), ask: None };
    let mut reasons = vec![];
    let other_airport = (x.code != y.code).then_some(km.round() as i32);
    if let Some(km) = other_airport {
        let after = plan(a.0, &Choices { outside: None, ..a.1.clone() }, None, None).after;
        reasons.push(r(after.iter().map(|r| r.minutes).sum(), t!("Until you are outside")));
        reasons.push(r(30 + km * 3 / 2, t!("Way to the other airport, roughly")));
        let p = plan(b.0, &Choices { there: None, ..b.1.clone() }, None, None);
        reasons.push(r(((b.0.departs - p.recommended) / MIN) as i32, t!("Recommended time at the other airport")));
    } else {
        reasons.push(r(15, t!("Leaving the plane")));
        reasons.push(r(15, t!("Way to the next gate")));
        let boards = b.0.boards.map_or(20, |t| ((b.0.departs - t) / MIN).clamp(0, 60) as i32);
        reasons.push(r(boards.max(20), t!("The gate closes before the departure")));
        let ends = |f: &Flight| f.from.airport().zip(f.to.airport()).is_none_or(|(a, b)| border(a, b));
        if ends(a.0) || ends(b.0) { reasons.push(r(30, t!("Passport control and security"))) }
        let (one, two) = (!a.0.code.is_empty() && a.0.code == b.0.code, a.1.luggage == Luggage::HandOnly && b.1.luggage == Luggage::HandOnly);
        if !one && !two { reasons.push(r(75, t!("Two bookings: your luggage may have to be fetched and handed in again"))) }
        else if y.country == "US" && ends(a.0) && !two { reasons.push(r(30, t!("On arrival in the USA luggage is fetched and handed in again"))) }
    }
    let (minutes, needs) = (gap.div_euclid(MIN) as i32, reasons.iter().map(|r| r.minutes).sum());
    Some(Connection { minutes, needs, short: minutes < needs, other_airport, reasons, together: !a.0.code.is_empty() && a.0.code == b.0.code })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::flights::{Queue, Seen, Sketch, Status};
    fn flight(from: &str, to: &str, leaves: i32, lands: i32) -> Flight { Sketch { number: "LH506".into(), from: Stop::new(from), to: Stop::new(to), day: Some(20_832), leaves: Some(leaves), lands: Some(lands), ..Sketch::default() }.flight().unwrap() }
    fn before(f: &Flight, c: &Choices) -> i64 { let p = plan(f, c, None, None); assert_eq!(p.reasons.iter().map(|r| i64::from(r.minutes)).sum::<i64>(), (f.departs - p.recommended) / MIN); (f.departs - p.recommended) / MIN }
    fn with(luggage: Luggage, online: Option<bool>) -> Choices { Choices { luggage, online, ..Choices::default() } }

    #[test]
    fn recommended_times_are_careful_and_add_up() {
        let (home, near, far) = (flight("FRA", "BER", 600, 670), flight("FRA", "LHR", 600, 640), flight("FRA", "GRU", 1325, 345));
        let c = Choices::default();
        assert_eq!([before(&home, &c), before(&near, &c), before(&far, &c)], [115, 130, 170]);
        let hand = with(Luggage::HandOnly, Some(true));
        assert_eq!([before(&home, &hand), before(&near, &hand), before(&far, &hand)], [95, 110, 135]);
        assert_eq!(before(&home, &Choices { fast: true, margin: 0, ..hand.clone() }), 65);
        // Not said is as with luggage, and says so where one click changes it.
        assert_eq!(before(&near, &with(Luggage::Checked, None)), before(&near, &c));
        let r = plan(&near, &c, None, None).reasons.into_iter().find(|r| r.ask == Some(Ask::Luggage)).unwrap();
        assert_eq!(r.text, "Counted with checked luggage, because you have not said");
        assert_eq!(plan(&near, &with(Luggage::HandOnly, None), None, None).reasons.iter().filter(|r| r.ask == Some(Ask::Online)).count(), 1);
    }
    #[test]
    fn the_airline_and_the_user_have_the_last_word() {
        let f = flight("FRA", "BER", 600, 670);
        let c = Choices { closes: Some(120), ..Choices::default() };
        assert_eq!(before(&f, &c), 155);
        let p = plan(&f, &Choices { there: Some(100), travel: Some(40), ..c }, None, None);
        assert!(p.late && p.closes == Some((f.departs - 120 * MIN, true)) && p.leave == Some(f.departs - 140 * MIN) && p.recommended == f.departs - 155 * MIN);
        assert!(plan(&f, &Choices::default(), None, None).leave.is_none());
        let hand = plan(&f, &with(Luggage::HandOnly, Some(true)), None, None);
        assert!(hand.closes.is_none() && !hand.late);
        assert_eq!(before(&Flight { boards: Some(f.departs - 60 * MIN), ..f.clone() }, &Choices::default()), 140);
        let wild = Choices { margin: i32::MAX, travel: Some(i32::MAX), closes: Some(-5), there: Some(i32::MIN), outside: Some(i32::MAX), ..Choices::default() };
        plan(&f, &wild, None, None);
    }
    #[test]
    fn after_landing() {
        let f = flight("FRA", "LHR", 600, 640);
        let out = |c: &Choices| (plan(&f, c, None, None).outside - f.arrives) / MIN;
        assert_eq!([out(&Choices::default()), out(&with(Luggage::HandOnly, None)), out(&Choices { outside: Some(5), ..Choices::default() })], [50, 30, 5]);
        // A delay moves the landing and not the time at the airport.
        let live = Live { seen: Seen { flight: f.clone(), status: Status::Delayed, departs: Some(f.departs + 60 * MIN), arrives: Some(f.arrives + 45 * MIN) }, source: "x".into(), at: 0 };
        let p = plan(&f, &Choices::default(), Some(&live), None);
        assert_eq!((p.outside - f.arrives, p.recommended), (95 * MIN, plan(&f, &Choices::default(), None, None).recommended));
    }
    #[test]
    fn a_measured_queue_counts_only_shortly_before() {
        let f = flight("ARN", "FRA", 600, 720);
        let b = |at, m| Busy { airport: "ARN".into(), source: "Swedavia".into(), at, queues: vec![Queue { minutes: m, terminal: "5".into(), ..Queue::default() }, Queue { minutes: 2, fast: true, ..Queue::default() }], notes: vec![] };
        let c = with(Luggage::HandOnly, Some(true));
        let at = |b: &Busy| (f.departs - plan(&f, &c, None, Some(b)).recommended) / MIN;
        assert_eq!([at(&b(f.departs - 3 * 60 * MIN, 55)), at(&b(f.departs - 3 * 60 * MIN, 1)), at(&b(f.departs - 9 * 60 * MIN, 55)), at(&Busy { airport: "GOT".into(), ..b(f.departs - 3 * 60 * MIN, 55) })], [120, 75, 95, 95]);
        assert_eq!((b(0, 7).minutes("T5", false), b(0, 7).minutes("2", false), b(0, 7).minutes("", true)), (Some(7), None, Some(2)));
    }
    #[test]
    fn from_one_flight_to_the_next() {
        let one = |code: &str, f: Flight| Flight { code: code.into(), ..f };
        let c = Choices::default();
        let see = |a: &Flight, b: &Flight| connection((a, &c, None), (b, &c, None));
        let (a, b) = (one("AAAAAA", flight("MUC", "FRA", 600, 660)), one("AAAAAA", flight("FRA", "BER", 720, 790)));
        let k = see(&a, &b).unwrap();
        assert_eq!((k.minutes, k.needs, k.short, k.other_airport), (60, 50, false, None));
        assert!(see(&a, &one("BBBBBB", b.clone())).unwrap().short, "two bookings");
        assert!(see(&b, &a).is_none() && see(&a, &flight("LHR", "JFK", 720, 900)).is_none());
        let k = see(&flight("FRA", "LHR", 600, 640), &flight("LGW", "BCN", 900, 1100)).unwrap();
        assert!(k.short && k.other_airport.is_some_and(|km| (30..60).contains(&km)), "{k:?}");
        let k = see(&one("AAAAAA", flight("MUC", "FRA", 600, 730)), &b).unwrap();
        assert!(k.minutes == -10 && k.short);
    }
}
