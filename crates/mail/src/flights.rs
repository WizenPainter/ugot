//! Services that know more about a flight or an airport. Each is one small file that only says what to ask and what an answer means;
//! asking is done here. Off until the user turns one on, and then nothing leaves this computer but the flight number and the day, or
//! the code of an airport, and the user's own key for that service.
//!
//! A flight is asked about seldom: when it is added, the day before, and then more often until the luggage is there.

mod aerodatabox;
mod faa;
mod swedavia;

use crate::{calendar::{Auth, Web}, Engine, Error, Result, Shared};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use ugot_core::{calendar::flights::{airports, pass, Busy, Finding, Flight, Known, Seen, Sketch, Trip, Whence}, lang, now_ms, Event};
use url::Url;

pub(crate) struct Info { pub id: &'static str, pub name: &'static str, /// Who sells the key, where there are several.
    pub seller: &'static str, /// Where it is asked, before the part that names the flight or airport.
    pub base: &'static str, /// Where the user gets a key. Empty where none is needed.
    pub key: &'static str, /// Its own page, which has to be linked beside its data.
    pub site: &'static str, /// What it knows and what it is told, for the settings.
    pub about: &'static str }
pub(crate) struct Ask { pub url: String, pub heads: Vec<(&'static str, String)> }

/// Knows flights by number and day.
pub(crate) trait FlightData: Sync {
    fn info(&self) -> &'static Info;
    /// `day`: "2027-01-14", where the flight departs.
    fn ask(&self, base: &str, key: &str, number: &str, day: &str) -> Ask;
    /// All flights of this number on that day. `None`: unreadable.
    fn read(&self, body: &str, number: &str) -> Option<Vec<Seen>>;
}
/// Knows how busy some airports are.
pub(crate) trait AirportData: Sync {
    fn info(&self) -> &'static Info;
    fn covers(&self, airport: &airports::Airport) -> bool;
    fn ask(&self, base: &str, key: &str, airport: &str) -> Ask;
    fn read(&self, body: &str, airport: &str, now: i64) -> Option<Busy>;
}
// A new service is a file of its own and a line here.
const FLIGHTS: [&dyn FlightData; 3] = [&aerodatabox::RAPID, &aerodatabox::MARKET, &aerodatabox::DIRECT];
const AIRPORTS: [&dyn AirportData; 2] = [&faa::Faa, &swedavia::Swedavia];

/// For the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlightService {
    pub id: &'static str, pub name: &'static str,
    /// One service can be sold by several, each with keys, an address and an id of its own. Empty where there is only one.
    pub seller: &'static str,
    /// What it knows, and what it is told. Show this before it is turned on.
    pub about: String,
    /// The server that is asked.
    pub host: String,
    /// Link this beside everything that comes from it: the terms of some want that.
    pub site: &'static str,
    /// Where to get a key. `None`: it needs none.
    pub key_page: Option<&'static str>, pub has_key: bool,
    pub on: bool,
    /// Knows flights; otherwise how busy airports are. Of those for flights only one is on.
    pub flights: bool,
    /// Why it did not answer last time.
    pub trouble: Option<String>,
}

const SETTING: &str = "flight_services";
const ASKED: &str = "flight_asks";
/// How often on one day, for all flights together and for each.
const A_DAY: usize = 40;
const EACH: usize = 12;
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Chosen { flights: Option<String>, airports: Vec<String>, trouble: BTreeMap<String, String> }
/// When was asked, by trip; 0 is for a flight that is not in the calendar yet, and airports are below that.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Asked { of: BTreeMap<i64, Vec<i64>> }

fn secret(id: &str) -> String { format!("flight-service-{id}") }
fn day(days: i64) -> String { let (y, m, d) = ugot_core::calendar::zones::date(days); format!("{y:04}-{m:02}-{d:02}") }
const MIN: i64 = 60_000;
/// Minutes around the departure and the landing at which something new can be expected.
const BEFORE: [i64; 7] = [24 * 60, 6 * 60, 3 * 60, 120, 75, 45, 15];
const AFTER: [i64; 3] = [-30, 5, 20];
const QUEUES: [i64; 3] = [300, 210, 150];

/// Whether one of these moments has come since the last time. After a long sleep all of them together are one.
fn due(moments: impl Iterator<Item = i64>, last: Option<i64>, now: i64) -> bool { moments.filter(|m| *m <= now).max().is_some_and(|m| last.is_none_or(|l| l < m) && now - m < 6 * 60 * MIN) }
fn flight_due(t: &Trip, last: Option<i64>, now: i64) -> bool {
    if t.live.as_ref().is_some_and(|l| l.seen.status.over()) { return false }
    let (a, b) = t.live.as_ref().map_or((None, None), |l| (l.seen.departs, l.seen.arrives));
    let (a, b) = (a.unwrap_or(t.flight.departs), b.unwrap_or(t.flight.arrives));
    due(BEFORE.iter().map(|m| a - m * MIN).chain(AFTER.iter().map(|m| b + m * MIN)), last, now)
}
/// Several legs can have one number, and it can be another flight altogether.
fn pick(all: Vec<Seen>, f: &Flight) -> Option<Seen> {
    let near = |s: &Seen| (s.flight.departs - f.departs).abs();
    let to = all.iter().any(|s| s.flight.from.code == f.from.code && s.flight.to.code == f.to.code);
    all.into_iter().filter(|s| s.flight.from.code == f.from.code && (!to || s.flight.to.code == f.to.code) && near(s) < 36 * 60 * MIN).min_by_key(near)
}

impl Shared {
    fn chosen(&self) -> Chosen { self.store.setting(SETTING).ok().flatten().unwrap_or_default() }
    fn key_of(&self, i: &Info) -> Result<String> {
        if i.key.is_empty() { return Ok(String::new()) }
        tokio::task::block_in_place(|| self.secrets.get(&secret(i.id)))?.ok_or_else(|| Error::SignIn(t!("The key for {} is missing. Enter it again in the settings.", i.name)))
    }
    fn base(&self, i: &Info) -> String { self.services.flight_data.get(i.id).cloned().unwrap_or_else(|| i.base.into()) }
    /// Counts one question, or says that it was enough for today.
    fn may_ask(&self, of: i64, now: i64) -> Result<()> {
        let mut a: Asked = self.store.setting(ASKED).ok().flatten().unwrap_or_default();
        a.of.retain(|_, v| { v.retain(|t| (0..24 * 60 * MIN).contains(&(now - t))); !v.is_empty() });
        if a.of.values().map(Vec::len).sum::<usize>() >= A_DAY || of > 0 && a.of.get(&of).is_some_and(|v| v.len() >= EACH) { return Err(Error::Busy(t!("Ugot has asked often enough for today, so that your key is not used up. The airline's own page knows more.").into())) }
        a.of.entry(of).or_default().push(now);
        Ok(self.store.set_setting(ASKED, &a)?)
    }
    fn last_asked(&self, of: i64) -> Option<i64> { self.store.setting::<Asked>(ASKED).ok().flatten().and_then(|a| a.of.get(&of).and_then(|v| v.last().copied())) }

    /// Asks, and notes for the settings what went wrong. Gives nothing where the service knows nothing.
    async fn hear<T>(&self, i: &'static Info, ask: impl FnOnce(&str, &str) -> Ask, read: impl FnOnce(&str) -> Option<T>) -> Result<Option<T>> {
        let r = async {
            let a = ask(self.base(i).trim_end_matches('/'), &self.key_of(i)?);
            let url = Url::parse(&a.url).map_err(|e| Error::Invalid(e.to_string()))?;
            let web = Web::new(url.host_str().unwrap_or_default())?;
            let heads: Vec<(&str, &str)> = a.heads.iter().map(|(k, v)| (*k, v.as_str())).collect();
            let got = web.ask("GET", &url, &Auth::None, &heads, None).await.map_err(|e| match e { Error::Network(_) => Error::Network(t!("{} cannot be reached just now", i.name)), e => e })?;
            match got.status.as_u16() {
                200 if got.body.len() > 4 << 20 => Err(Error::Server(t!("{} gave an answer that Ugot cannot read", i.name))),
                200 => read(&got.body).map(Some).ok_or_else(|| Error::Server(t!("{} gave an answer that Ugot cannot read", i.name))),
                204 | 404 => Ok(None),
                401 | 403 => Err(Error::SignIn(t!("{} does not accept this key", i.name))),
                429 | 503 => Err(Error::Busy(t!("{} answers no more questions just now. Perhaps your key is used up for this month.", i.name))),
                n => Err(Error::Server(t!("{} answered with error {n}", i.name))),
            }
        }.await;
        let mut c = self.chosen();
        let trouble = r.as_ref().err().map(ToString::to_string);
        if c.trouble.get(i.id) != trouble.as_ref() { match trouble { Some(t) => c.trouble.insert(i.id.into(), t), None => c.trouble.remove(i.id) }; self.store.set_setting(SETTING, &c)?; self.store.emit(Event::Changed) }
        r
    }
    fn flight_service(&self) -> Option<&'static dyn FlightData> { let id = self.chosen().flights?; FLIGHTS.into_iter().find(|f| f.info().id == id) }

    async fn look_up(&self, of: i64, number: &str, on: i64) -> Result<Vec<Seen>> {
        let s = self.flight_service().ok_or_else(|| Error::Invalid(t!("No service for flights is turned on").into()))?;
        self.may_ask(of, now_ms())?;
        Ok(self.hear(s.info(), |base, key| s.ask(base, key, number, &day(on)), |b| s.read(b, number)).await?.unwrap_or_default())
    }
    async fn look_again(&self, t: &Trip) -> Result<()> {
        let all = self.look_up(t.id, &t.flight.number, t.flight.leaves_at().0).await?;
        let (Some(seen), Some(s)) = (pick(all, &t.flight), self.flight_service()) else { return Ok(()) };
        if let Some(text) = self.store.seen_flight(t.id, s.info().name, &seen, now_ms())? { self.store.emit(Event::Alert { tag: format!("flight-{}", t.id), title: t.flight.title(), text }) }
        Ok(())
    }
    async fn busy(&self, code: &str) -> Result<Vec<Busy>> {
        let Some(a) = airports::airport(code) else { return Ok(vec![]) };
        let (c, mut out, mut trouble) = (self.chosen(), vec![], None);
        for s in AIRPORTS.into_iter().filter(|s| s.covers(a) && c.airports.iter().any(|i| i == s.info().id)) {
            let now = now_ms();
            self.may_ask(place(code), now)?;
            match self.hear(s.info(), |base, key| s.ask(base, key, a.code), |b| s.read(b, a.code, now)).await { Ok(Some(b)) => { self.store.seen_airport(&b)?; out.push(b) } Ok(None) => {} Err(e) => trouble = Some(e) }
        }
        match trouble { Some(e) if out.is_empty() => Err(e), _ => Ok(out) }
    }
    /// One look at everything that is due.
    async fn look_after_flights(&self) -> Result<()> {
        let now = now_ms();
        self.store.settle_trips(now)?;
        let c = self.chosen();
        if c.flights.is_none() && c.airports.is_empty() { return Ok(()) }
        for t in self.store.trips(now - 36 * 60 * MIN, now + 25 * 60 * MIN)? {
            // What went wrong is in the settings, and the next moment is another try.
            if c.flights.is_some() && flight_due(&t, self.last_asked(t.id), now) { let _ = self.look_again(&t).await; }
            let code = &t.flight.from.code;
            if !c.airports.is_empty() && t.choices.be && due(QUEUES.iter().map(|m| t.flight.departs - m * MIN), self.last_asked(place(code)), now) { let _ = self.busy(code).await; }
        }
        Ok(())
    }
}
/// A number below zero for an airport.
fn place(code: &str) -> i64 { -code.bytes().take(3).fold(0, |n, b| n * 256 + i64::from(b)) }

pub(crate) async fn run(shared: Arc<Shared>) {
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        if let Err(e) = shared.look_after_flights().await { log::warn!("flights: {}", e.kind()) }
    }
}

impl Engine {
    pub fn flight_services(&self) -> Vec<FlightService> {
        let s = &self.inner.shared;
        let c = s.chosen();
        let one = |i: &'static Info, flights: bool, on: bool| FlightService { id: i.id, name: i.name, seller: i.seller, about: lang::tr(i.about).into(), host: Url::parse(i.base).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default(), site: i.site, key_page: (!i.key.is_empty()).then_some(i.key), has_key: !i.key.is_empty() && s.secrets.get(&secret(i.id)).ok().flatten().is_some(), on, flights, trouble: c.trouble.get(i.id).cloned() };
        FLIGHTS.iter().map(|f| one(f.info(), true, c.flights.as_deref() == Some(f.info().id))).chain(AIRPORTS.iter().map(|a| one(a.info(), false, c.airports.iter().any(|x| x == a.info().id)))).collect()
    }
    /// Only after the user agreed to what [`FlightService::about`] says. `key`: `None` keeps the one that is there, an empty one deletes it.
    /// It goes to the keychain and never into the database.
    pub fn set_flight_service(&self, id: &str, on: bool, key: Option<&str>) -> Result<()> {
        let s = &self.inner.shared;
        let flights = FLIGHTS.iter().map(|f| f.info()).find(|i| i.id == id);
        let i = flights.or_else(|| AIRPORTS.iter().map(|a| a.info()).find(|i| i.id == id)).ok_or_else(|| Error::Invalid(t!("There is no such service").into()))?;
        if let Some(k) = key.map(str::trim) {
            if !k.chars().all(|c| c.is_ascii_graphic()) || k.len() > 1000 { return Err(Error::Invalid(t!("That does not look like a key. Copy it again.").into())) }
            if k.is_empty() { s.secrets.delete(&secret(id))? } else if !i.key.is_empty() { s.secrets.set(&secret(id), k)? }
        }
        if on && !i.key.is_empty() && s.secrets.get(&secret(id))?.is_none() { return Err(Error::Invalid(t!("{} needs a key of your own", i.name))) }
        let mut c = s.chosen();
        c.trouble.remove(id);
        if flights.is_some() { if on { c.flights = Some(id.into()) } else if c.flights.as_deref() == Some(id) { c.flights = None } }
        else { c.airports.retain(|a| a != id); if on { c.airports.push(id.into()) } }
        s.store.set_setting(SETTING, &c)?;
        s.store.emit(Event::Changed);
        Ok(())
    }
    /// The service for flights that is on, without a look into the keychain.
    pub fn flight_service(&self) -> Option<&'static str> { self.inner.shared.flight_service().map(|s| s.info().name) }
    /// What is known here about the flight of which the user said this much: see [`ugot_core::Store::find_flight`]. Where no mail names that
    /// day it also reads the boarding passes in the newest mails. Those come from the user's own mail server; nobody else is asked.
    pub async fn find_flight(&self, said: Sketch, but: Option<i64>) -> Result<Finding> {
        let (shared, engine, now) = (self.inner.shared.clone(), self.clone(), now_ms());
        let (store, what) = (shared.store.clone(), said.clone());
        let found = self.spawn(async move { tokio::task::block_in_place(|| store.find_flight(&what, but, now)).map_err(Error::from) }).await?;
        if matches!(found, Finding::Sure(_) | Finding::Here | Finding::Off(_)) { return Ok(found) }
        let passes = shared.store.passes_in_mail(now - 120 * 24 * 60 * MIN, 8)?;
        // One that cannot be fetched is not worth waiting for.
        let read = self.spawn(async move {
            let end = tokio::time::Instant::now() + Duration::from_secs(12);
            for (message, part) in passes {
                let Ok(Ok(file)) = tokio::time::timeout_at(end, engine.attachment(message, part)).await else { continue };
                let Some(flight) = pass::read(&file, now) else { continue };
                if flight.fits(&said) && flight.day.is_some_and(|d| said.day.is_some() || d * 24 * 60 * MIN >= now - 24 * 60 * MIN) { return Ok(Some(Known { flight, whence: Whence::Pass { message } })) }
            }
            Ok(None)
        }).await?;
        Ok(match read { Some(k) => Finding::Sure(vec![k]), None => found })
    }
    /// The flights with this number on that day, counted from 1970, where they depart. Several when it has more than one leg.
    /// None is no error: far ahead or after a mistyped number there are none, and the user fills in the rest.
    pub async fn look_up_flight(&self, number: &str, day: i64) -> Result<Vec<Seen>> {
        let number = airports::number(number, "").ok_or_else(|| Error::Invalid(t!("A flight number is two letters or digits of the airline and up to four digits, such as LH 506").into()))?;
        let shared = self.inner.shared.clone();
        self.spawn(async move { shared.look_up(0, &number, day).await }).await
    }
    /// The user wants to know now. What is new is in [`Trip::news`].
    pub async fn refresh_flight(&self, trip: i64) -> Result<()> {
        let shared = self.inner.shared.clone();
        self.spawn(async move { match shared.store.trip(trip)? { Some(t) => shared.look_again(&t).await, None => Ok(()) } }).await
    }
    /// Empty where no service that is turned on knows this airport. Say so then, and that the time is a rule of thumb.
    pub async fn airport_busy(&self, code: &str) -> Result<Vec<Busy>> {
        let (shared, code) = (self.inner.shared.clone(), code.to_string());
        self.spawn(async move { shared.busy(&code).await }).await
    }
    /// What Ugot does every minute while it runs, for a phone that is woken for a moment.
    pub async fn look_after_flights(&self) -> Result<()> { let shared = self.inner.shared.clone(); self.spawn(async move { shared.look_after_flights().await }).await }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_flight_is_asked_about_a_few_times() {
        let (departs, long) = (100_000 * MIN, 90);
        let mut last = None;
        let mut n = 0;
        let moments = || BEFORE.iter().map(move |m| departs - m * MIN).chain(AFTER.iter().map(move |m| departs + (long + m) * MIN));
        for now in (departs - 3 * 24 * 60 * MIN..departs + 24 * 60 * MIN).step_by(MIN as usize) { if due(moments(), last, now) { (last, n) = (Some(now), n + 1) } }
        assert_eq!(n, BEFORE.len() + AFTER.len());
        assert!(n <= EACH);
        // Open again after the flight: once at most, and not days later.
        assert!(due(moments(), None, departs + 200 * MIN) && !due(moments(), None, departs + 24 * 60 * MIN));
    }
    #[test]
    fn every_service_says_what_it_is_told() {
        for i in FLIGHTS.iter().map(|f| f.info()).chain(AIRPORTS.iter().map(|a| a.info())) { assert!(i.base.starts_with("https://") && i.site.starts_with("https://") && !i.about.is_empty(), "{}", i.id) }
    }
}
