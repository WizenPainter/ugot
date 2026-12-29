//! Flights: found in mail or typed, with what belongs to them as events of their own: the way to the airport, being there, and the time
//! until one is outside again. Nothing here reaches the network. What a data service says comes in through [`Store::seen_flight`].
//!
//! Every time that is worked out here is a recommendation with its reasons, never a promise.

pub mod airports;
pub mod badge;
pub mod find;
pub mod live;
pub mod mail;
pub mod pass;
pub mod plan;
mod store;
pub mod typed;

use super::zones;
use crate::{Error, Result};
use airports::{airport, distance, Airport};
use serde::{Deserialize, Serialize};

pub use badge::Logo;
pub use find::{Finding, Known, Whence};
pub use live::{Busy, Live, Queue, Seen, Status};
pub use mail::{Hint, Said};
pub use plan::{connection, plan, Ask, Choices, Connection, Luggage, Plan, Reason};
pub(crate) use store::{follow, keep, restore, Saved};
pub use store::{Offer, OfferState, Part, Trip, Wish};

/* What the window needs, beside the types above. All of it is in `Store` unless it says otherwise:

   Adding
    flights::typed::read(text, now) -> Option<Sketch>     "LH 506 14 jan FRA-GRU 22:05 5:50"; None when it is no flight
    Sketch::missing() -> Vec<Missing>                           the fields that the user still has to fill in
    Sketch::flight() -> Result<Flight>                          with the times in the zones of the airports
    flights::airports::search(text, most)                       for the two fields where an airport is typed
    flight_choices(&Flight, &others) -> Result<Choices>         what to begin with: a connecting flight has no way to the airport
    flight_plan(&Flight, &Choices) -> Result<Plan>              for the question about the airport, again after each click; changes nothing
    add_flight(calendar_id, &Flight, &Choices, mail) -> Result<(i64, EventUndo)>

    find_flight(&said, but, now) -> Result<Finding>               "Fill this in": from mail and the calendar, reads much, asks nobody
    Sketch::under(&said), Sketch::on(day)                       what was typed counts more; a proposal for another day

   In mail
    flights_in(message_id) -> Result<Vec<Offer>>                above an open mail, like an invitation; changes nothing
    take_flight(message_id, n, calendar_id, &Choices) -> Result<EventUndo>      the user said yes: adds, changes or takes out
    decline_flights(message_id) -> Result<()>                   not offered again in flight_offers
    flight_offers(now) -> Result<Vec<Offer>>                    all mail with flights to come that nobody has answered
    look_for_flights(since) -> Result<usize>                    reads mail from before Ugot knew flights. Slow: only when asked, and in Lane::Back

   A flight in the calendar
    trip(id), trip_of(event_id) -> Result<Option<Trip>>         the card, also from the event of the way there
    trips(from, to) -> Result<Vec<Trip>>
    connections(from, to) -> Result<Vec<(i64, i64, Connection)>>        between which trips, by id
    change_flight(id, &Flight, &Choices) -> Result<EventUndo>   also for one click on a reason, such as "hand luggage only"
    remove_flight(id) -> Result<EventUndo>                      with all that belongs to it; remove_event takes a single part
    take_news(id) -> Result<EventUndo>                          moves the events to what the data service said
    usual_choices(), set_usual_choices(&Choices)                the settings
   What the user presses goes through calendar::changes as Change::Flight(id, Wish), which asks where there are guests, and before a deletion.
   change_event, remove_event and undo_event work on these events as on others: the rest follows, and undo brings all of it back.

   pass::read(file, now) -> Option<Sketch>, pass::onto(&Sketch, &Flight) -> Sketch: a boarding pass (.pkpass) that the user
   chose to read, and the flight in the calendar with what the pass knows more of.

   Data services are in the mail engine: flight_services, set_flight_service, look_up_flight, refresh_flight, airport_busy. */

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stop { /// Three letters.
    pub code: String, pub terminal: String, pub gate: String }
impl Stop {
    pub fn new(code: &str) -> Self { Self { code: code.to_ascii_uppercase(), ..Self::default() } }
    pub fn airport(&self) -> Option<&'static Airport> { airport(&self.code) }
    /// "Frankfurt"
    pub fn city(&self) -> &str { self.airport().map_or(&self.code, |a| a.city) }
    fn zone(&self) -> jiff::tz::TimeZone { self.airport().and_then(|a| zones::zone(a.zone)).unwrap_or_else(zones::utc) }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flight {
    /// "LH506", see [`airports::shown`].
    pub number: String,
    pub from: Stop, pub to: Stop,
    /// As planned, at the gate.
    pub departs: i64, pub arrives: i64,
    /// When boarding begins, if the airline said so.
    #[serde(default)] pub boards: Option<i64>,
    /// The reservation code. Only here and never in the event: whoever has it and the name can change the booking.
    #[serde(default)] pub code: String,
    #[serde(default)] pub travellers: Vec<String>,
    #[serde(default)] pub seat: String,
    /// Where to check in, and where the luggage comes.
    #[serde(default)] pub desk: String, #[serde(default)] pub belt: String,
    /// The picture on the boarding pass, for [`badge`].
    #[serde(default, skip_serializing_if = "Logo::is_empty")] pub logo: Logo,
}
impl Flight {
    pub fn airline(&self) -> Option<&'static str> { self.number.get(..2).and_then(airports::airline) }
    /// "LH 506 Frankfurt am Main → São Paulo"
    pub fn title(&self) -> String { format!("{} {} → {}", airports::shown(&self.number), self.from.city(), self.to.city()) }
    pub fn minutes(&self) -> i64 { (self.arrives - self.departs) / 60_000 }
    /// Day and minute, by the clocks of the airport it leaves from.
    pub fn leaves_at(&self) -> (i64, i32) { clock(self.departs, &self.from) }
    /// The same where it lands.
    pub fn lands_at(&self) -> (i64, i32) { clock(self.arrives, &self.to) }
    /// To change it in the same fields in which one is made.
    pub fn sketch(&self) -> Sketch {
        let ((day, leaves), (lands_on, lands)) = (self.leaves_at(), self.lands_at());
        Sketch { number: self.number.clone(), from: self.from.clone(), to: self.to.clone(), day: Some(day), leaves: Some(leaves), lands: Some(lands), lands_on: Some(lands_on), boards: self.boards, code: self.code.clone(), travellers: self.travellers.clone(), seat: self.seat.clone(), unsure: false, logo: self.logo.clone(), unread: String::new() }
    }
    fn checked(&self) -> Result<Self> {
        let mut f = self.clone();
        f.number = airports::number(&f.number, "").ok_or_else(|| Error::Invalid(t!("A flight number is two letters or digits of the airline and up to four digits, such as LH 506").into()))?;
        if f.from.airport().is_none() || f.to.airport().is_none() { return Err(Error::Invalid(t!("Choose the airports of this flight").into())) }
        if f.from.code == f.to.code { return Err(Error::Invalid(t!("The flight has to end at another airport than it begins").into())) }
        if !(1..=LONGEST).contains(&f.minutes()) { return Err(Error::Invalid(t!("These times cannot be right: the flight would take less than a minute or more than a day").into())) }
        Ok(f)
    }
}
/// In minutes. The longest there are take 19 hours.
const LONGEST: i64 = 24 * 60;
/// Days since 1970 and the minute of the day.
fn clock(ms: i64, at: &Stop) -> (i64, i32) { let l = zones::local(ms, &at.zone()); (l.div_euclid(zones::DAY), (l.rem_euclid(zones::DAY) / 60) as i32) }

/// A flight of which something may be missing. Days are counted from 1970, times are minutes of the day by the clocks of the airport.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sketch { pub number: String, pub from: Stop, pub to: Stop, pub day: Option<i64>, pub leaves: Option<i32>, pub lands: Option<i32>,
    /// Without it, it is the first day on which that can be.
    pub lands_on: Option<i64>, pub boards: Option<i64>, pub code: String, pub travellers: Vec<String>, pub seat: String,
    /// The mail gives a time in another time zone than that of the airport. The user should compare it with the booking.
    pub unsure: bool,
    #[serde(skip_serializing_if = "Logo::is_empty")] pub logo: Logo,
    /// Typed as the day, it seems, and not understood. Then the user has to say the day before anything is done with it.
    #[serde(skip)] pub unread: String }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing { Number, From, To, Day, Leaves, Lands }
impl Sketch {
    pub fn missing(&self) -> Vec<Missing> {
        [(self.number.is_empty(), Missing::Number), (self.from.airport().is_none(), Missing::From), (self.to.airport().is_none(), Missing::To), (self.day.is_none(), Missing::Day), (self.leaves.is_none(), Missing::Leaves), (self.lands.is_none(), Missing::Lands)].into_iter().filter(|m| m.0).map(|m| m.1).collect()
    }
    pub fn flight(&self) -> Result<Flight> {
        let (Some(day), Some(leaves), Some(lands), Some(a), Some(b)) = (self.day, self.leaves, self.lands, self.from.airport(), self.to.airport()) else { return Err(Error::Invalid(t!("Something is still missing: both airports, the day and both times").into())) };
        let bad = || Error::Invalid(t!("There is no such time").into());
        if !(0..1440).contains(&leaves) || !(0..1440).contains(&lands) || !(-100_000..1_000_000).contains(&day) || self.lands_on.is_some_and(|d| (d - day).abs() > 3) { return Err(bad()) }
        let moment = |d: i64, m: i32, s: &Stop| zones::moment(d * zones::DAY + i64::from(m) * 60, &s.zone());
        let departs = moment(day, leaves, &self.from).ok_or_else(bad)?;
        // No airliner is faster than that, so an arrival that would need it is on the next day.
        let least = (distance(a, b) / 1150. * 60.) as i64;
        let arrives = match self.lands_on { Some(d) => moment(d, lands, &self.to), None => (day - 1..=day + 2).filter_map(|d| moment(d, lands, &self.to)).find(|t| (t - departs) / 60_000 >= least.max(1)) }.ok_or_else(bad)?;
        Flight { number: self.number.clone(), from: self.from.clone(), to: self.to.clone(), departs, arrives, boards: self.boards.filter(|b| (0..=6 * 3_600_000).contains(&(departs - b))), code: self.code.clone(), travellers: self.travellers.clone(), seat: self.seat.clone(), desk: String::new(), belt: String::new(), logo: self.logo.clone() }.checked()
    }
}

/// Text from outside, on one line and not too long.
fn line(s: &str, most: usize) -> String { s.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ").chars().take(most).collect() }

#[cfg(test)]
mod tests {
    use super::*;
    fn sketch(from: &str, to: &str, leaves: i32, lands: i32) -> Sketch { Sketch { number: "LH506".into(), from: Stop::new(from), to: Stop::new(to), day: Some(zones::days(2027, 1, 14)), leaves: Some(leaves), lands: Some(lands), ..Sketch::default() } }
    #[test]
    fn times_in_two_zones() {
        // Hours of flight, and by how many days the calendar has moved on where it lands.
        for (from, to, leaves, lands, minutes, days) in [("FRA", "GRU", 22 * 60, 5 * 60 + 45, 705, 1), ("FRA", "MUC", 600, 655, 55, 0), ("SYD", "LAX", 11 * 60, 5 * 60 + 40, 820, 0), ("AKL", "HNL", 23 * 60, 9 * 60, 540, 0), ("LAX", "SYD", 22 * 60, 8 * 60, 900, 2), ("LHR", "JFK", 600, 780, 480, 0)] {
            let f = sketch(from, to, leaves, lands).flight().unwrap();
            assert_eq!((f.minutes(), f.lands_at().0 - f.leaves_at().0), (minutes, days), "{from}-{to}");
            assert_eq!(f.sketch().flight().unwrap(), f);
        }
    }
    #[test]
    fn what_cannot_be_is_said() {
        let mut s = sketch("FRA", "", 600, 700);
        s.day = None;
        assert_eq!(s.missing(), [Missing::To, Missing::Day]);
        assert!(s.flight().is_err() && sketch("FRA", "FRA", 600, 700).flight().is_err() && sketch("FRA", "MUC", 1440, 700).flight().is_err());
        for on in [-9, 3, i64::MAX / 9_000_000] { assert!(Sketch { lands_on: Some(zones::days(2027, 1, 14).saturating_add(on)), ..sketch("FRA", "MUC", 600, 500) }.flight().is_err()) }
        assert!(Sketch { day: Some(i64::MAX), ..sketch("FRA", "MUC", 600, 700) }.flight().is_err());
    }
}
