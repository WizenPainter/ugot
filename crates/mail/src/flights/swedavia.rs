//! Queues at security in Stockholm Arlanda, Stockholm Bromma and Gothenburg, with a free key. https://apideveloper.swedavia.se

use super::{AirportData, Ask, Info};
use serde_json::Value;
use ugot_core::{calendar::{flights::{airports::Airport, Busy, Queue}, zones}, lang};

pub(super) struct Swedavia;
static INFO: Info = Info { id: "swedavia", name: "Swedavia", seller: "", base: "https://api.swedavia.se/waittimepublic/v2/airports", key: "https://apideveloper.swedavia.se", site: "https://www.swedavia.com", about: lang::mark("Waiting times at security in Stockholm Arlanda, Stockholm Bromma and Gothenburg. It is told the airport, and your key.") };

impl AirportData for Swedavia {
    fn info(&self) -> &'static Info { &INFO }
    fn covers(&self, a: &Airport) -> bool { ["ARN", "BMA", "GOT"].contains(&a.code) }
    fn ask(&self, base: &str, key: &str, airport: &str) -> Ask { Ask { url: format!("{base}/{airport}"), heads: vec![("Ocp-Apim-Subscription-Key", key.into()), ("Accept", "application/json".into())] } }
    fn read(&self, body: &str, airport: &str, now: i64) -> Option<Busy> {
        let v: Value = serde_json::from_str(body).ok()?;
        let mut at = now;
        let queues = v.as_array()?.iter().take(100).filter_map(|q| {
            // The description of the service writes the names both ways.
            let get = |k: &str| q.as_object().and_then(|o| o.iter().find(|x| x.0.eq_ignore_ascii_case(k))).map(|x| x.1);
            let text = |k: &str| get(k).and_then(Value::as_str).unwrap_or_default().chars().take(60).collect::<String>();
            // Then the time says nothing, and it is not to be shown.
            if get("Overflow").and_then(Value::as_bool) == Some(true) { return None }
            let minutes = i32::try_from(get("CurrentProjectedWaitTime")?.as_i64()?).ok().filter(|m| (0..600).contains(m))?;
            if let Some(t) = zones::rfc3339(&{ let t = text("CurrentTime"); if t.ends_with('Z') || t.contains('+') { t } else { format!("{t}Z") } }) { at = at.min(t) }
            Some(Queue { name: text("QueueName"), terminal: text("Terminal"), minutes, fast: get("IsFastTrack").and_then(Value::as_bool) == Some(true) })
        }).collect();
        Some(Busy { airport: airport.into(), source: INFO.name.into(), at, queues, notes: vec![] })
    }
}
