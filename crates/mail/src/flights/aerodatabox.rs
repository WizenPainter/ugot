//! AeroDataBox, with a key of the user's own from one of the three places that sell it. https://doc.aerodatabox.com
//!
//! Its terms let a user keep a record of a flight of their own, but not whole answers: only what a card shows is read.

use super::{Ask, FlightData, Info};
use serde_json::Value;
use ugot_core::{calendar::{flights::{Flight, Seen, Status, Stop}, zones}, lang};

pub(super) struct AeroDataBox { info: Info, /// How the key is sent.
    head: &'static str, host: Option<&'static str> }
const ABOUT: &str = lang::mark("Times, delays, terminal, gate and luggage belt of a flight. It is told the flight number and the day, and your key.");
const SITE: &str = "https://aerodatabox.com";
pub(super) const RAPID: AeroDataBox = AeroDataBox { info: Info { id: "aerodatabox-rapidapi", name: "AeroDataBox", seller: "RapidAPI", base: "https://aerodatabox.p.rapidapi.com", key: "https://rapidapi.com/aedbx-aedbx/api/aerodatabox", site: SITE, about: ABOUT }, head: "X-RapidAPI-Key", host: Some("aerodatabox.p.rapidapi.com") };
pub(super) const MARKET: AeroDataBox = AeroDataBox { info: Info { id: "aerodatabox-market", name: "AeroDataBox", seller: "API.Market", base: "https://prod.api.market/api/v1/aedbx/aerodatabox", key: "https://api.market/store/aedbx/aerodatabox", site: SITE, about: ABOUT }, head: "x-api-market-key", host: None };
pub(super) const DIRECT: AeroDataBox = AeroDataBox { info: Info { id: "aerodatabox", name: "AeroDataBox", seller: "AeroDataBox", base: "https://api.aerodatabox.com", key: "https://aerodatabox.com/pricing/", site: SITE, about: ABOUT }, head: "X-Api-Key", host: None };

fn text(v: &Value, k: &str) -> String { v[k].as_str().unwrap_or_default().split(char::is_control).collect::<String>().chars().take(40).collect() }
/// {"utc": "2027-01-14 21:05Z", "local": "2027-01-14 22:05+01:00"}
fn time(v: &Value) -> Option<i64> { let t = v["utc"].as_str()?; zones::rfc3339(&format!("{}T{}:00Z", t.get(..10)?, t.get(11..16)?)) }
fn stop(v: &Value) -> Option<Stop> { let s = Stop { terminal: text(v, "terminal"), gate: text(v, "gate"), ..Stop::new(v["airport"]["iata"].as_str()?) }; s.airport().is_some().then_some(s) }
fn seen(v: &Value, number: &str) -> Option<Seen> {
    let (a, b) = (&v["departure"], &v["arrival"]);
    let flight = Flight { number: number.into(), from: stop(a)?, to: stop(b)?, departs: time(&a["scheduledTime"])?, arrives: time(&b["scheduledTime"])?, boards: None, code: String::new(), travellers: vec![], seat: String::new(), desk: text(a, "checkInDesk"), belt: text(b, "baggageBelt"), logo: Default::default() };
    if !(1..=24 * 60).contains(&flight.minutes()) { return None }
    use Status::*;
    let status = match v["status"].as_str().unwrap_or_default() { "Expected" => Expected, "CheckIn" => CheckIn, "Boarding" => Boarding, "GateClosed" => GateClosed, "Departed" | "EnRoute" | "Approaching" => Departed, "Arrived" => Arrived, "Delayed" => Delayed, "Canceled" => Cancelled, "Diverted" => Diverted, _ => Unknown };
    Some(Seen { departs: time(&a["revisedTime"]), arrives: time(&b["revisedTime"]).or_else(|| time(&b["predictedTime"])), status, flight })
}
impl FlightData for AeroDataBox {
    fn info(&self) -> &'static Info { match self.info.id { "aerodatabox-rapidapi" => &RAPID.info, "aerodatabox-market" => &MARKET.info, _ => &DIRECT.info } }
    fn ask(&self, base: &str, key: &str, number: &str, day: &str) -> Ask {
        let mut heads = vec![(self.head, key.to_string())];
        if let Some(h) = self.host { heads.push(("X-RapidAPI-Host", h.into())) }
        Ask { url: format!("{base}/flights/number/{number}/{day}?dateLocalRole=Departure&withAircraftImage=false&withLocation=false&withFlightPlan=false"), heads }
    }
    fn read(&self, body: &str, number: &str) -> Option<Vec<Seen>> { Some(serde_json::from_str::<Value>(body).ok()?.as_array()?.iter().take(50).filter_map(|v| seen(v, number)).collect()) }
}
