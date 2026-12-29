//! Which airports of the USA have delays or are closed, from the FAA. No key. These are not waiting times at security: nobody
//! publishes those for programs any more. It sends the list of the whole country, so it is not even told the airport.

use super::{AirportData, Ask, Info};
use ugot_core::{calendar::flights::{airports::Airport, Busy}, lang};

pub(super) struct Faa;
static INFO: Info = Info { id: "faa", name: "FAA", seller: "", base: "https://nasstatus.faa.gov/api/airport-status-information", key: "", site: "https://nasstatus.faa.gov", about: lang::mark("Delays and closures at airports of the USA, but no waiting times at security. It is told nothing about you or your flight.") };

impl AirportData for Faa {
    fn info(&self) -> &'static Info { &INFO }
    fn covers(&self, a: &Airport) -> bool { a.country == "US" }
    fn ask(&self, base: &str, _: &str, _: &str) -> Ask { Ask { url: base.into(), heads: vec![] } }
    fn read(&self, body: &str, airport: &str, now: i64) -> Option<Busy> {
        // It names a DTD but has none in it, and none is ever fetched.
        let doc = roxmltree::Document::parse_with_options(body, roxmltree::ParsingOptions { nodes_limit: 50_000, ..Default::default() }).ok()?;
        if !doc.root_element().has_tag_name("AIRPORT_STATUS_INFORMATION") { return None }
        let mut notes = vec![];
        for n in doc.descendants().filter(|n| n.has_tag_name("ARPT") && n.text().map(str::trim) == Some(airport)) {
            let Some(about) = n.parent() else { continue };
            let get = |tag: &str| about.descendants().find(|c| c.has_tag_name(tag)).and_then(|c| c.text()).map(|t| t.trim().chars().take(200).collect::<String>()).unwrap_or_default();
            let (why, most) = (get("Reason"), get("Max"));
            let text = match about.tag_name().name() {
                "Ground_Delay" => t!("Departures to this airport wait, up to {most} ({why})"),
                "Program" => t!("Departures to this airport are stopped until {} ({why})", get("End_Time")),
                "Delay" => match about.children().find(|c| c.has_tag_name("Arrival_Departure")).and_then(|c| c.attribute("Type")) { Some("Departure") => t!("Departures are late, up to {most} ({why})"), _ => t!("Arrivals are late, up to {most} ({why})") },
                // Most of these are only for small or military aircraft: "CLSD TO NON SKED TRANSIENT GA ACFT".
                "Airport" if !why.contains("CLSD TO ") => t!("The airport is closed. It opens again: {}", get("Reopen")),
                _ => continue,
            };
            if notes.len() < 5 { notes.push(text) }
        }
        Some(Busy { airport: airport.into(), source: INFO.name.into(), at: now, queues: vec![], notes })
    }
}
