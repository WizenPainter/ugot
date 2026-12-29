//! "Fill this in": what is known on this computer about a flight of which the user has said the number, and perhaps more. A mail about
//! that very day is a fact, the same number on another day only a proposal, and what the user has typed always counts more.

use super::{mail::{self, Hint}, store::{letter, note, trip, Letter, DAY}, Sketch, Stop};
use crate::{Result, Store};
use rusqlite::params;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Whence { /// `hint`: what it says about luggage.
    Mail { message: i64, from: String, date: i64, hint: Option<Hint> }, Pass { message: i64 }, Calendar }
/// Something that is known. `flight.day` is the day it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known { pub flight: Sketch, pub whence: Whence }
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    /// About that very day. Several where the number has more than one part, or where no day was said and there are several to come.
    Sure(Vec<Known>),
    /// That number on another day. [`Sketch::on`] makes a proposal of it, which the user has to see as one.
    Like(Known),
    /// Known, but not on which day the user flies.
    NoDay,
    /// It is in the calendar on that day.
    Here,
    /// The newest mail about it says that it is called off.
    Off(Known),
    /// Only between other airports than the user typed.
    Elsewhere(Known),
    /// The newest mail that names it, and that Ugot cannot read as a flight: who sent it, and when.
    Named { from: String, date: i64 },
    Nothing,
}

impl Sketch {
    /// It can be the flight of which the user said this much.
    pub fn fits(&self, said: &Sketch) -> bool {
        let same = |a: &Stop, b: &Stop| a.code.is_empty() || b.code.is_empty() || a.code == b.code;
        self.number == said.number && same(&self.from, &said.from) && same(&self.to, &said.to) && (said.day.is_none() || self.day.is_none() || self.day == said.day)
    }
    /// What the user said, and the rest from here.
    pub fn under(&self, said: &Sketch) -> Sketch {
        let stop = |s: &Stop, k: &Stop| if s.code.is_empty() || s.code == k.code { k.clone() } else { s.clone() };
        let text = |s: &String, k: &String| if s.is_empty() { k.clone() } else { s.clone() };
        // A landing is so many days after the departure.
        let later = self.lands_on.zip(self.day).map(|(a, b)| a - b);
        let day = said.day.or(self.day);
        let own = said.leaves.is_some_and(|m| Some(m) != self.leaves);
        Sketch { number: text(&said.number, &self.number), from: stop(&said.from, &self.from), to: stop(&said.to, &self.to), day, leaves: said.leaves.or(self.leaves), lands: said.lands.or(self.lands),
            lands_on: if said.lands.is_some() { said.lands_on } else if own { None } else { day.zip(later).map(|(d, n)| d + n) },
            boards: said.boards.or(self.boards.filter(|_| !own)), code: text(&said.code, &self.code), travellers: if said.travellers.is_empty() { self.travellers.clone() } else { said.travellers.clone() }, seat: text(&said.seat, &self.seat), unsure: self.unsure, logo: if said.logo.is_empty() { self.logo.clone() } else { said.logo.clone() }, unread: String::new() }
    }
    /// The same route and hours on another day. What belongs to one day only, such as the gate, the seat and the booking, stays behind.
    pub fn on(&self, day: i64) -> Sketch {
        let later = self.lands_on.zip(self.day).map(|(a, b)| a - b);
        Sketch { number: self.number.clone(), from: Stop::new(&self.from.code), to: Stop::new(&self.to.code), day: Some(day), leaves: self.leaves, lands: self.lands, lands_on: later.map(|n| day + n), unsure: self.unsure, ..Sketch::default() }
    }
}

/// How the number can stand in the text of a mail: "LH506", "LH 506", "LH 0506".
fn written(number: &str) -> Option<String> {
    let (air, n) = number.split_at_checked(2)?;
    let digits = n.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    if !number.bytes().all(|b| b.is_ascii_alphanumeric()) || digits.is_empty() { return None }
    let long = format!("{}{}", "0".repeat(4usize.saturating_sub(digits.len())), n);
    let mut all = vec![format!("\"{air}{n}\""), format!("\"{air}{long}\"")];
    // "at 10" and "or 12" are no flights.
    if digits.len() > 2 { all.extend([format!("\"{air} {n}\""), format!("\"{air} {long}\"")]) }
    Some(all.join(" OR "))
}

impl Store {
    /// `said`: what the user typed, with the number and, if one was chosen, the day. `but`: the trip that is being changed. Reads mail
    /// that names the number and that Ugot has not read for flights yet, so it is not for every frame. Asks nobody.
    pub fn find_flight(&self, said: &Sketch, but: Option<i64>, now: i64) -> Result<Finding> {
        let named = self.read_named(&said.number)?;
        let c = self.read();
        let number = format!("\"number\":{}", serde_json::to_string(&said.number)?);
        let trips: Vec<Sketch> = c.prepare_cached("SELECT t.id FROM trips t JOIN trip_events x ON x.trip_id = t.id AND x.part = 'fly' JOIN events e ON e.id = x.event_id AND e.gone = 0 WHERE instr(t.json, ?) ORDER BY t.departs DESC LIMIT 400")?
            .query_map([&number], |r| r.get::<_, i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().filter(|id| Some(*id) != but)
            .filter_map(|id| trip(&c, id).transpose()).collect::<Result<Vec<_>>>()?.into_iter().map(|t| t.sketch()).filter(|s| s.number == said.number).collect();
        let route = |s: &Sketch| s.fits(&Sketch { day: None, ..said.clone() });
        if said.day.is_some() && trips.iter().any(|s| s.day == said.day && route(s)) { return Ok(Finding::Here) }

        let ids: Vec<i64> = c.prepare_cached("SELECT f.message_id FROM flight_mails f JOIN messages m ON m.id = f.message_id WHERE instr(f.json, ?) AND m.role NOT IN ('gone', 'spam', 'trash') ORDER BY m.date DESC, m.id DESC LIMIT 200")?.query_map([&number], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        let (mut mails, mut off, mut seen) = (Vec::<Known>::new(), vec![], vec![]);
        for id in ids {
            let Some(Letter { date, from, text, all, .. }) = letter(&c, id)? else { continue };
            let hint = mail::luggage(&text);
            for s in all.into_iter().filter(|s| s.flight.number == said.number) {
                // The newest mail about a flight counts.
                let key = (s.flight.day, s.flight.from.code.clone());
                if seen.contains(&key) { continue }
                seen.push(key);
                let k = Known { flight: s.flight, whence: Whence::Mail { message: id, from: from.clone(), date, hint: hint.clone() } };
                if s.cancelled { off.push(k) } else { mails.push(k) }
            }
        }
        // By now those that are over do not say when the user flies.
        let to_come = |k: &&Known| k.flight.day.is_some_and(|d| d * DAY >= now - DAY);
        let that = |k: &&Known| route(&k.flight) && match said.day { Some(d) => k.flight.day == Some(d), None => to_come(k) && !trips.iter().any(|t| (t.day, &t.from.code) == (k.flight.day, &k.flight.from.code)) };
        let mut sure: Vec<Known> = mails.iter().filter(that).cloned().collect();
        if !sure.is_empty() { sure.sort_by_key(|k| (k.flight.day, k.flight.leaves)); sure.truncate(6); return Ok(Finding::Sure(sure)) }
        if let Some(k) = off.iter().find(|k| said.day.is_some() && that(k)) { return Ok(Finding::Off(k.clone())) }

        let mut like: Vec<Known> = mails.iter().cloned().chain(trips.into_iter().map(|flight| Known { flight, whence: Whence::Calendar })).filter(|k| k.flight.day.is_some() && !k.flight.from.code.is_empty() && !k.flight.to.code.is_empty()).collect();
        let any = like.first().cloned();
        like.retain(|k| route(&k.flight));
        if let Some(day) = said.day { like.sort_by_key(|k| (k.flight.day.map(|d| (d - day).abs()), k.whence != Whence::Calendar)) }
        Ok(match (like.into_iter().next(), said.day, any, named) {
            (Some(_), None, ..) => Finding::NoDay,
            (Some(k), ..) => Finding::Like(k),
            (None, _, Some(k), _) => Finding::Elsewhere(k),
            (.., Some((from, date))) => Finding::Named { from, date },
            _ => Finding::Nothing,
        })
    }
    /// Reads what names this number and came before Ugot knew flights. Gives the newest that is no booking it can read.
    fn read_named(&self, number: &str) -> Result<Option<(String, i64)>> {
        let Some(words) = written(number) else { return Ok(None) };
        let all: Vec<(i64, String, String, i64)> = self.read().prepare_cached("SELECT m.id, b.html, CASE WHEN m.from_name = '' THEN m.from_email ELSE m.from_name END, m.date FROM messages m JOIN bodies b ON b.message_id = m.id
            WHERE m.id IN (SELECT rowid FROM fts WHERE fts MATCH ?) AND m.role NOT IN ('gone', 'spam', 'trash') AND NOT EXISTS (SELECT 1 FROM flight_mails f WHERE f.message_id = m.id) ORDER BY m.date DESC LIMIT 60")?
            .query_map([words], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?;
        let mut newest = None;
        for (id, html, from, date) in all {
            let flights = mail::read(&html);
            if flights.is_empty() { newest = newest.or(Some((from, date))) } else { self.transact(|c| note(c, id, &flights))? }
        }
        Ok(newest)
    }
    /// The newest mails with a boarding pass in them, as message and part.
    pub fn passes_in_mail(&self, since: i64, most: usize) -> Result<Vec<(i64, String)>> {
        let c = self.read();
        let rows = c.prepare_cached("SELECT id, attachments FROM messages WHERE date >= ? AND instr(lower(attachments), 'pkpass') AND role NOT IN ('gone', 'spam', 'trash') ORDER BY date DESC, id DESC LIMIT ?")?
            .query_map(params![since, most as i64], |r| Ok((r.get::<_, i64>(0)?, crate::store::json::<Vec<crate::Attachment>>(r, "attachments")?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().flat_map(|(id, all)| all.into_iter().filter(|a| super::pass::is_one(a)).map(move |a| (id, a.part))).take(most).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_number_as_it_stands_in_mail() {
        assert_eq!(written("LH506").unwrap(), r#""LH506" OR "LH0506" OR "LH 506" OR "LH 0506""#);
        assert_eq!(written("AT10").unwrap(), r#""AT10" OR "AT0010""#, "\"at 10\" is a time");
        assert!(written("L").is_none() && written("LH\"6").is_none() && written("").is_none());
    }
    #[test]
    fn what_was_typed_counts_more() {
        let known = Sketch { number: "LH506".into(), from: Stop { gate: "B42".into(), ..Stop::new("FRA") }, to: Stop::new("GRU"), day: Some(100), leaves: Some(1325), lands: Some(350), lands_on: Some(101), boards: Some(5), code: "EXMPL1".into(), seat: "4A".into(), ..Sketch::default() };
        let said = Sketch { number: "LH506".into(), ..Sketch::default() };
        assert_eq!(known.under(&said), known);
        assert!(known.fits(&said) && known.fits(&Sketch { from: Stop::new("FRA"), ..said.clone() }) && !known.fits(&Sketch { to: Stop::new("JFK"), ..said.clone() }) && !known.fits(&Sketch { day: Some(99), ..said.clone() }));
        let k = known.under(&Sketch { leaves: Some(1300), seat: "9C".into(), code: "MINE".into(), ..said.clone() });
        assert_eq!((k.leaves, k.lands, k.lands_on, k.boards, k.seat.as_str(), k.code.as_str(), k.from.gate.as_str()), (Some(1300), Some(350), None, None, "9C", "MINE", "B42"));
        let p = known.on(107);
        assert_eq!((p.day, p.lands_on, p.leaves, p.boards), (Some(107), Some(108), Some(1325), None));
        assert!(p.code.is_empty() && p.seat.is_empty() && p.from.gate.is_empty(), "a booking and a gate are of one day");
    }
    /// It came before Ugot knew flights, or was read by an older one.
    #[test]
    fn older_mail_that_names_it_is_read_then() {
        use crate::*;
        let s = Store::open_in_memory().unwrap();
        let e = Endpoint::new("h", 1, Security::Tls);
        let a = s.save_account(NewAccount { email: "me@test.dev".into(), name: "Me".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e, "me") }).unwrap().id;
        s.add_folder(a, "INBOX", Role::Inbox).unwrap();
        let html = r#"<script type="application/ld+json">{"@context":"http://schema.org","@type":"FlightReservation","reservationNumber":"EXMPL1","reservationFor":{"@type":"Flight","flightNumber":"506","airline":{"iataCode":"LH"},"departureAirport":{"iataCode":"FRA"},"departureTime":"2027-01-14T22:05:00+01:00","arrivalAirport":{"iataCode":"GRU"},"arrivalTime":"2027-01-15T05:50:00-03:00"}}</script><p>LH 506"#;
        let m = s.ingest(&IncomingMessage { account_id: a, folder_id: s.folders(a).unwrap()[0].id, uid: 1, role: Role::Inbox, seen: true, flagged: false, message_id: "<1@x>".into(), references: vec![], subject: "Your booking".into(), from: Address::new("", "a@air.example"), reply_to: vec![], to: vec![], cc: vec![], bcc: vec![],
            date: 1_798_000_000_000, text: "Your flight LH 506".into(), html: html.into(), attachments: vec![], category: None, unsubscribe: None, list_id: false, bulk: false, extra: Extra::default() }).unwrap().unwrap();
        s.write().execute("DELETE FROM flight_mails", []).unwrap();
        let said = Sketch { number: "LH506".into(), day: Some(20_832), ..Sketch::default() };
        assert!(matches!(s.find_flight(&said, None, 0).unwrap(), Finding::Sure(k) if k[0].flight.leaves == Some(1325)));
        assert_eq!(s.flights_in(m).unwrap().len(), 1);
    }
}
