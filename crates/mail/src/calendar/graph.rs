//! Microsoft Graph: calendars of Microsoft 365 and Outlook.com.
//!
//! It mails the guests of a meeting with every change by the organizer, and nothing in a request can stop that. So events with guests
//! are `served`, and only what the user agreed to tell ([`Push::tell`]) goes up for them.

use super::{Answer, Auth, Calendars, Down, There, Up, Web};
use crate::{Error, Result};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use ugot_core::{calendar::{ics, known, meetings::{self, Online}, repeats::{Freq, Rule}, sync::{alike, Item, Push, Remote, What}, zones::{self, DAY}, Answer as Said, Entry, EventDraft, Found, Guest, Moved}, now_ms};
use url::Url;

pub struct Graph { web: Web, base: Url, token: String, me: String }

const FIELDS: &str = "id,changeKey,type,iCalUId,subject,body,start,end,isAllDay,originalStartTimeZone,originalEndTimeZone,sensitivity,location,attendees,organizer,isOrganizer,responseStatus,showAs,isReminderOn,reminderMinutesBeforeStart,recurrence,isCancelled,onlineMeeting,isOnlineMeeting,lastModifiedDateTime,originalStart,transactionId";
const MASTER: &str = "exceptionOccurrences,cancelledOccurrences,occurrenceId";

fn text(v: &Value) -> String { v.as_str().unwrap_or_default().into() }
pub(super) fn reason(a: &Answer) -> String { serde_json::from_str::<Value>(&a.body).map(|v| text(&v["error"]["message"])).unwrap_or_default() }
fn refused(a: &Answer) -> Option<String> { matches!(a.status.as_u16(), 400 | 403 | 405 | 409 | 413 | 422).then(|| { let r = reason(a); if r.is_empty() { a.status.to_string() } else { r } }) }

impl Graph {
    pub fn new(base: &str, token: &str, me: &str) -> Result<Self> { let base = Url::parse(base).map_err(|e| Error::Invalid(e.to_string()))?; Ok(Self { web: Web::new(base.host_str().unwrap_or_default())?, base, token: token.into(), me: me.to_lowercase() }) }
    pub(super) fn at(&self, path: &[&str], query: &[(&str, &str)]) -> Url {
        let mut u = self.base.clone();
        if let Ok(mut p) = u.path_segments_mut() { p.pop_if_empty().extend(path); }
        if !query.is_empty() { u.query_pairs_mut().extend_pairs(query); }
        u
    }
    pub(super) async fn ask(&self, method: &str, url: &Url, body: Option<Value>) -> Result<Answer> {
        // One that names another server must not get the token.
        if url.origin() != self.base.origin() { return Err(Error::Server(t!("the calendar server gave an unreadable answer").into())) }
        let mut heads = vec![("prefer", r#"IdType="ImmutableId", outlook.body-content-type="text""#)];
        if body.is_some() { heads.push(("content-type", "application/json")) }
        let a = self.web.ask(method, url, &Auth::Token(&self.token), &heads, body.map(|b| b.to_string())).await?;
        if matches!(a.status.as_u16(), 401 | 429 | 500..=599) { return Err(a.failed(&reason(&a))) }
        Ok(a)
    }
    pub(super) async fn pages(&self, first: Url) -> Result<Vec<Value>> {
        let (mut out, mut url) = (vec![], first);
        for _ in 0..2000 {
            let a = self.ask("GET", &url, None).await?;
            if !a.status.is_success() { return Err(a.failed(&reason(&a))) }
            let mut v = a.json()?;
            let Value::Array(a) = v["value"].take() else { return Err(Error::Server(t!("the calendar server gave an unreadable answer").into())) };
            out.extend(a);
            let next = text(&v["@odata.nextLink"]);
            if next.is_empty() { return Ok(out) }
            url = Url::parse(&next).map_err(|e| Error::Server(e.to_string()))?;
        }
        Err(Error::Server(t!("the calendar server sent more than Ugot accepts").into()))
    }
    /// All of an event, with the times of a series that differ.
    async fn there(&self, id: &str) -> Result<Option<Value>> {
        let get = async |fields: &str, more: &[(&str, &str)]| -> Result<Option<Value>> {
            let q: Vec<(&str, &str)> = [("$select", fields)].into_iter().chain(more.iter().copied()).collect();
            let a = self.ask("GET", &self.at(&["events", id], &q), None).await?;
            if matches!(a.status.as_u16(), 404 | 410) { return Ok(None) }
            if a.status.is_success() { a.json().map(Some) } else { Err(a.failed(&reason(&a))) }
        };
        let v = get(FIELDS, &[]).await?;
        if v.as_ref().is_some_and(|v| v["type"] == "seriesMaster") { return get(&format!("{FIELDS},{MASTER}"), &[("$expand", "exceptionOccurrences")]).await }
        Ok(v)
    }
    async fn master(&self, id: &str) -> Result<Option<Value>> {
        let a = self.ask("GET", &self.at(&["events", id], &[("$select", &format!("{FIELDS},{MASTER}")), ("$expand", "exceptionOccurrences")]), None).await?;
        if matches!(a.status.as_u16(), 404 | 410) { return Ok(None) }
        if a.status.is_success() { a.json().map(Some) } else { Err(a.failed(&reason(&a))) }
    }
    /// One time of a series that is still there.
    async fn instance(&self, id: &str, master: &Entry, at: i64, now: i64) -> Result<Option<Value>> {
        let edge = |ms: i64| zoned(ms, "UTC")["dateTime"].as_str().unwrap_or_default().to_string();
        let (from, to) = (edge(at.min(now) - 2 * DAY * 1000), edge(at.max(now) + 2 * DAY * 1000));
        let all = self.pages(self.at(&["events", id, "instances"], &[("startDateTime", &from), ("endDateTime", &to), ("$select", &format!("{FIELDS},occurrenceId")), ("$top", "100")])).await?;
        Ok(all.into_iter().find(|v| original(v, master) == Some(at)))
    }
    fn item(&self, v: &Value) -> Option<Item> {
        let (id, etag) = (text(&v["id"]), text(&v["changeKey"]));
        if id.is_empty() { return None }
        Some(Item { remote_id: id, etag, raw: Some(v.to_string()), what: What::Event { found: self.found(v)?, whole: true } })
    }
    fn found(&self, v: &Value) -> Option<Found> {
        let mut entry = self.read(v)?;
        let times = v["exceptionOccurrences"].as_array().into_iter().flatten().filter_map(|x| Some(Moved { original_start: original(x, &entry)?, entry: self.read(x)? })).collect();
        entry.without = v["cancelledOccurrences"].as_array().into_iter().flatten().filter_map(|c| named(c.as_str()?, &entry)).collect();
        Some(Found { uid: Some(text(&v["iCalUId"])).filter(|u| !u.is_empty()).unwrap_or_else(|| text(&v["id"])), entry, times })
    }
    fn read(&self, v: &Value) -> Option<Entry> {
        let all_day = v["isAllDay"] == true;
        let zone = zones::named(&text(&v["originalStartTimeZone"]));
        let when = |w: &Value| -> Option<i64> {
            let z = zones::zone(w["timeZone"].as_str().unwrap_or("UTC")).unwrap_or_else(zones::utc);
            let ms = zones::moment(seconds(w["dateTime"].as_str()?)?, &z)?;
            if !all_day || ms.rem_euclid(DAY * 1000) == 0 { return Some(ms) }
            // Midnight where it was made.
            Some((zones::local(ms, &zones::zone(&zone)?) + DAY / 2).div_euclid(DAY) * DAY * 1000)
        };
        let start = when(&v["start"])?;
        let end = when(&v["end"]).unwrap_or(start).max(start);
        let known::Facts { private, end_zone, .. } = known::microsoft(v);
        let who = |r: &Value| (text(&r["emailAddress"]["address"]).to_lowercase(), text(&r["emailAddress"]["name"]));
        let mut guests: Vec<Guest> = vec![];
        for (i, a) in [&v["organizer"]].into_iter().chain(v["attendees"].as_array().into_iter().flatten().filter(|a| a["type"] != "resource")).enumerate() {
            let (email, name) = who(a);
            if v["attendees"].as_array().is_none_or(|a| a.is_empty()) || !ugot_core::actions::valid_email(&email) || guests.iter().any(|g| g.email == email) { continue }
            guests.push(Guest { answer: if i == 0 { Said::Yes } else { said(&a["status"]["response"]) }, name: if name.eq_ignore_ascii_case(&email) { String::new() } else { name }, email, organizer: i == 0 });
        }
        let mine = v["isOrganizer"] == true;
        let me = if mine { Some(who(&v["organizer"]).0) } else { guests.iter().find(|g| g.email == self.me).map(|g| g.email.clone()) };
        // The answer is only in the user's own copy, not in its list of guests.
        if let (Some(g), false) = (guests.iter_mut().find(|g| Some(&g.email) == me.as_ref()), mine) { g.answer = said(&v["responseStatus"]["response"]) }
        let served = mine && guests.iter().any(|g| !g.organizer);
        let notes = text(&v["body"]["content"]).replace("\r\n", "\n").trim().to_string();
        let place = text(&v["location"]["displayName"]);
        let join = v["onlineMeeting"]["joinUrl"].as_str().and_then(meetings::known).or_else(|| ics::join_link([place.as_str(), &notes]));
        let alerts = if v["isReminderOn"] == true { v["reminderMinutesBeforeStart"].as_i64().and_then(|m| m.try_into().ok()).into_iter().collect() } else { vec![] };
        let draft = EventDraft { calendar_id: 0, title: crate::one_line(&text(&v["subject"]), 2000), start, end, all_day, zone: if all_day { String::new() } else { zone }, place, notes, repeats: rule(&v["recurrence"]).unwrap_or_default(), guests, alerts, free: v["showAs"] == "free", end_zone: end_zone.unwrap_or_default(), private: private == Some(true), color: None };
        Some(Entry { join, me, served, changed: v["lastModifiedDateTime"].as_str().and_then(zones::rfc3339).unwrap_or(0), cancelled: v["isCancelled"] == true, ..Entry::new(draft) })
    }
    /// The same words under another version are no conflict. What an older Ugot did not ask for is no difference.
    fn same(&self, p: &Push, theirs: &Value) -> bool {
        let fill = |a: &mut Value, b: &Value| for k in ["sensitivity", "originalEndTimeZone"] { if a.get(k).is_none() { a[k] = b[k].clone() } };
        let Some(mut base) = p.raw.as_deref().and_then(|r| serde_json::from_str::<Value>(r).ok()).filter(Value::is_object) else { return false };
        fill(&mut base, theirs);
        for x in base["exceptionOccurrences"].as_array_mut().into_iter().flatten().filter(|x| x.is_object()) { if let Some(t) = theirs["exceptionOccurrences"].as_array().into_iter().flatten().find(|t| t["id"] == x["id"]) { fill(x, t) } }
        matches!((self.found(&base), self.found(theirs)), (Some(a), Some(b)) if alike(&a, &b))
    }

    /// Only what is different. `Err` holds what Microsoft cannot keep.
    fn patch(&self, old: Option<(&Entry, &Value)>, new: &Entry, tell: bool, single: bool) -> std::result::Result<Value, String> {
        let new = &old.map_or_else(|| new.clone(), |o| new.over(o.0));
        let mut m = Map::new();
        let (o, n) = (old.map(|o| &o.0.draft), &new.draft);
        if o.map_or("", |o| &o.title) != n.title { m.insert("subject".into(), n.title.as_str().into()); }
        if o.map_or("", |o| &o.place) != n.place { m.insert("location".into(), json!({ "displayName": n.place })); }
        if o.map_or("", |o| &o.notes) != n.notes {
            // The way into the meeting is in there, and Microsoft shuts it when that is overwritten.
            let on = old.is_some_and(|o| o.1["isOnlineMeeting"] == true);
            if on && new.online.is_none() { return Err(t!("the notes of an online meeting can only be changed in Outlook").into()) }
            if !on { m.insert("body".into(), json!({ "contentType": "text", "content": n.notes })); }
        }
        if o.is_none_or(|o| (o.start, o.end, o.all_day, &o.zone, &o.end_zone) != (n.start, n.end, n.all_day, &n.zone, &n.end_zone)) {
            let zone = if n.all_day { "UTC" } else { &n.zone };
            m.insert("isAllDay".into(), n.all_day.into());
            m.insert("start".into(), zoned(n.start, zone));
            m.insert("end".into(), zoned(n.end, if n.all_day || n.end_zone.is_empty() { zone } else { &n.end_zone }));
        }
        // It begins on the day of the event, so a moved one needs it again.
        if !single && (o.map_or("", |o| &o.repeats) != n.repeats || !n.repeats.is_empty() && m.contains_key("start")) {
            m.insert("recurrence".into(), if n.repeats.is_empty() { Value::Null } else { pattern(n).ok_or_else(|| -> String { t!("the calendar of Microsoft cannot repeat an event like this").into() })? });
        }
        if o.is_some_and(|o| o.free) != n.free { m.insert("showAs".into(), if n.free { "free" } else { "busy" }.into()); }
        if o.is_some_and(|o| o.private) != n.private { m.insert("sensitivity".into(), if n.private { "private" } else { "normal" }.into()); }
        if o.is_none_or(|o| o.alerts != n.alerts) {
            // It keeps one, and the earliest is the one that must not be missed.
            let first = n.alerts.iter().max().filter(|a| **a >= 0);
            m.insert("isReminderOn".into(), first.is_some().into());
            if let Some(a) = first { m.insert("reminderMinutesBeforeStart".into(), (*a).into()); }
        }
        let had = old.and_then(|o| o.1["attendees"].as_array().cloned()).unwrap_or_default();
        let names = |d: &EventDraft| d.guests.iter().filter(|g| !g.organizer).map(|g| g.email.clone()).collect::<HashSet<_>>();
        if tell && !new.guests_here && o.map(names).unwrap_or_default() != names(n) {
            let all: Vec<Value> = n.guests.iter().filter(|g| !g.organizer).map(|g| had.iter().find(|h| text(&h["emailAddress"]["address"]).eq_ignore_ascii_case(&g.email)).cloned().unwrap_or_else(|| json!({ "type": "required", "emailAddress": { "address": g.email, "name": if g.name.is_empty() { &g.email } else { &g.name } } }))).collect();
            m.insert("attendees".into(), json!(all));
        }
        // It cannot be switched off again.
        if matches!(new.online, Some(Online::New | Online::Same(_))) && old.is_none_or(|o| o.1["isOnlineMeeting"] != true) { m.insert("isOnlineMeeting".into(), true.into()); m.insert("onlineMeetingProvider".into(), "teamsForBusiness".into()); }
        Ok(Value::Object(m))
    }
    /// Brings one event, or one time of it, to what the user wants. `Some`: why Microsoft does not.
    async fn change(&self, id: &str, now: &Value, new: &Entry, tell: bool, single: bool, trouble: &mut Option<String>) -> Result<Option<String>> {
        let Some(old) = self.read(now) else { return Err(Error::Server(t!("the calendar server gave an unreadable answer").into())) };
        let mut body = match self.patch(Some((&old, now)), new, tell, single) { Ok(b) => b, Err(why) => return Ok(Some(why)) };
        while body.as_object().is_some_and(|b| !b.is_empty()) {
            let a = self.ask("PATCH", &self.at(&["events", id], &[]), Some(body.clone())).await?;
            if refused(&a).is_some_and(|w| less(&mut body, trouble, w)) { continue }
            if let Some(w) = refused(&a) { return Ok(Some(w)) }
            if !a.status.is_success() { return Err(a.failed(&reason(&a))) }
            break
        }
        let mine = |e: &Entry| old.me.as_ref().and_then(|m| e.draft.guests.iter().find(|g| g.email == *m && !g.organizer)).map(|g| g.answer);
        if let (Some(a), true) = (mine(new), mine(new) != mine(&old)) {
            let verb = match a { Said::Yes => "accept", Said::Maybe => "tentativelyAccept", Said::No => "decline", Said::Waiting => return Ok(Some(t!("Microsoft cannot take an answer back. You can give another one instead.").into())) };
            let a = self.ask("POST", &self.at(&["events", id, verb], &[]), Some(json!({ "sendResponse": tell }))).await?;
            if let Some(w) = refused(&a) { return Ok(Some(w)) }
            if !a.status.is_success() { return Err(a.failed(&reason(&a))) }
        }
        Ok(None)
    }
}

/// Refused with a meeting: once more without it. The event matters more.
fn less(body: &mut Value, trouble: &mut Option<String>, why: String) -> bool {
    let Some(b) = body.as_object_mut() else { return false };
    let had = b.remove("isOnlineMeeting").is_some();
    b.remove("onlineMeetingProvider");
    if had { *trouble = Some(why) }
    had
}
fn said(v: &Value) -> Said { match v.as_str() { Some("accepted" | "organizer") => Said::Yes, Some("tentativelyAccepted") => Said::Maybe, Some("declined") => Said::No, _ => Said::Waiting } }
/// `2026-03-18T09:30:00.0000000`: what the clocks there show, in seconds.
fn seconds(s: &str) -> Option<i64> { zones::rfc3339(&format!("{}Z", s.split('.').next()?.trim_end_matches('Z'))).map(|ms| ms / 1000) }
fn dashed(day: i64) -> String { let (y, m, d) = zones::date(day); format!("{y:04}-{m:02}-{d:02}") }
fn zoned(ms: i64, zone: &str) -> Value {
    let z = zones::zone(zone);
    let (s, name) = match &z { Some(z) => (zones::local(ms, z), zones::windows_name(zone).unwrap_or(zone)), None => (ms.div_euclid(1000), "UTC") };
    let t = s.rem_euclid(DAY);
    json!({ "dateTime": format!("{}T{:02}:{:02}:{:02}", dashed(s.div_euclid(DAY)), t / 3600, t / 60 % 60, t % 60), "timeZone": name })
}
/// `OID.….2020-04-30`: the day, where the series was made.
fn named(id: &str, master: &Entry) -> Option<i64> {
    let day = seconds(&format!("{}T00:00:00", id.get(id.len().checked_sub(10)?..)?))?;
    if master.draft.all_day { return Some(day * 1000) }
    let z = zones::zone(&master.draft.zone)?;
    zones::moment(day + zones::local(master.draft.start, &z).rem_euclid(DAY), &z)
}
fn original(v: &Value, master: &Entry) -> Option<i64> {
    let exact = if master.draft.all_day { None } else { v["originalStart"].as_str().and_then(zones::rfc3339) };
    // An hour that the series does not have is from before it moved. The day still says which one it is.
    let fits = |t: &i64| zones::zone(&master.draft.zone).is_none_or(|z| (zones::local(*t, &z) - zones::local(master.draft.start, &z)).rem_euclid(DAY) == 0);
    exact.filter(fits).or_else(|| named(v["occurrenceId"].as_str()?, master)).or(exact)
}

const DAYS: [(&str, &str); 7] = [("monday", "MO"), ("tuesday", "TU"), ("wednesday", "WE"), ("thursday", "TH"), ("friday", "FR"), ("saturday", "SA"), ("sunday", "SU")];
const INDEX: [(&str, i32); 5] = [("first", 1), ("second", 2), ("third", 3), ("fourth", 4), ("last", -1)];
fn rule(v: &Value) -> Option<String> {
    let (p, r) = (&v["pattern"], &v["range"]);
    let kind = p["type"].as_str()?;
    let days: Vec<&str> = p["daysOfWeek"].as_array().into_iter().flatten().filter_map(|d| DAYS.iter().find(|x| d.as_str().is_some_and(|d| d.eq_ignore_ascii_case(x.0)))).map(|d| d.1).collect();
    let freq = match kind { "daily" => "DAILY", "weekly" => "WEEKLY", "absoluteMonthly" | "relativeMonthly" => "MONTHLY", "absoluteYearly" | "relativeYearly" => "YEARLY", _ => return None };
    let mut s = format!("FREQ={freq};INTERVAL={}", p["interval"].as_i64().unwrap_or(1).max(1));
    match r["type"].as_str() {
        Some("numbered") => s += &format!(";COUNT={}", r["numberOfOccurrences"].as_i64()?),
        Some("endDate") => s += &format!(";UNTIL={}", text(&r["endDate"]).replace('-', "")),
        _ => {}
    }
    if kind.ends_with("Yearly") { s += &format!(";BYMONTH={}", p["month"].as_i64()?) }
    if kind.starts_with("absolute") { s += &format!(";BYMONTHDAY={}", p["dayOfMonth"].as_i64()?) }
    if kind.starts_with("relative") {
        let n = INDEX.iter().find(|i| p["index"] == i.0).map_or(1, |i| i.1);
        s += &if let [one] = days[..] { format!(";BYDAY={n}{one}") } else { format!(";BYDAY={};BYSETPOS={n}", days.join(",")) };
    }
    if kind == "weekly" { s += &format!(";BYDAY={}", days.join(",")); if let Some(d) = DAYS.iter().find(|d| p["firstDayOfWeek"] == d.0) { s += &format!(";WKST={}", d.1) } }
    Rule::parse(&s).map(|r| r.write())
}
/// `None`: Microsoft has no words for it.
fn pattern(d: &EventDraft) -> Option<Value> {
    let r = Rule::parse(&d.repeats)?;
    let z = if d.all_day { zones::utc() } else { zones::zone(&d.zone)? };
    let first = zones::local(d.start, &z).div_euclid(DAY);
    let (_, month, day) = zones::date(first);
    let name = |w: u8| DAYS[w as usize % 7].0;
    let index = |n: i32| INDEX.iter().find(|i| i.1 == n).map(|i| i.0);
    let plain = r.by_day.iter().all(|b| b.0 == 0);
    let all: Vec<&str> = r.by_day.iter().map(|b| name(b.1)).collect();
    let mut p = json!({ "interval": r.interval });
    match r.freq {
        Freq::Daily | Freq::Weekly => {
            if !r.by_month.is_empty() || !r.by_month_day.is_empty() || !r.by_set_pos.is_empty() || !plain { return None }
            if r.freq == Freq::Daily && all.is_empty() { p["type"] = "daily".into() } else {
                if r.freq == Freq::Daily && r.interval != 1 { return None }
                p["type"] = "weekly".into();
                p["daysOfWeek"] = if all.is_empty() { json!([name(zones::weekday(first))]) } else { json!(all) };
                p["firstDayOfWeek"] = name(r.week_start).into();
            }
        }
        Freq::Monthly | Freq::Yearly => {
            let end = if r.freq == Freq::Yearly { p["month"] = match r.by_month[..] { [] => month, [m] => m, _ => return None }.into(); "Yearly" } else if r.by_month.is_empty() { "Monthly" } else { return None };
            if all.is_empty() {
                if !r.by_set_pos.is_empty() { return None }
                p["dayOfMonth"] = match r.by_month_day[..] { [] => day as i32, [n] if n > 0 => n, _ => return None }.into();
                p["type"] = format!("absolute{end}").into();
            } else {
                // Without a month "the 20th Monday of the year" is another thing.
                if !r.by_month_day.is_empty() || r.freq == Freq::Yearly && r.by_month.is_empty() { return None }
                p["index"] = match (&r.by_day[..], &r.by_set_pos[..]) { ([(n, _)], []) if *n != 0 => index(*n)?, (_, [n]) if plain => index(*n)?, _ => return None }.into();
                p["daysOfWeek"] = json!(all);
                p["type"] = format!("relative{end}").into();
            }
        }
    }
    let mut range = json!({ "startDate": dashed(first), "recurrenceTimeZone": zoned(d.start, if d.all_day { "UTC" } else { &d.zone })["timeZone"], "type": "noEnd" });
    if let Some(n) = r.count { range["type"] = "numbered".into(); range["numberOfOccurrences"] = n.into() }
    else if let Some(u) = r.until { range["type"] = "endDate".into(); range["endDate"] = dashed(u.last(d.start, &z)).into() }
    Some(json!({ "pattern": p, "range": range }))
}

impl Calendars for Graph {
    async fn list(&self) -> Result<Vec<Remote>> {
        Ok(self.pages(self.at(&["calendars"], &[("$top", "100")])).await?.iter().map(|c| Remote { remote_id: text(&c["id"]), name: text(&c["name"]), color: c["hexColor"].as_str().and_then(|h| u32::from_str_radix(h.strip_prefix('#')?, 16).ok()), writable: c["canEdit"] == true }).collect())
    }

    async fn down(&self, calendar: &str, sync: &str, known: &HashMap<String, String>) -> Result<Down> {
        let list = |fields: &str, top: &str| self.at(&["calendars", calendar, "events"], &[("$select", fields), ("$top", top)]);
        let heads = self.pages(list("id,changeKey,type", "500")).await?;
        // A series should have another version when one of its times has. In case it does not, all are read once a day.
        let today = format!("E{}", now_ms() / 1000 / DAY);
        // Versions of Ugot that wrote another letter there did not ask what is private: all of it once more.
        let none = HashMap::new();
        let known = if sync.starts_with('E') { known } else { &none };
        let news: Vec<&Value> = heads.iter().filter(|h| known.get(&text(&h["id"])).is_none_or(|k| h["changeKey"] != k.as_str()) || sync != today && h["type"] == "seriesMaster").collect();
        let many = if news.iter().filter(|n| n["type"] != "seriesMaster").count() > 20 { self.pages(list(FIELDS, "100")).await? } else { vec![] };
        let many: HashMap<String, Value> = many.into_iter().map(|v| (text(&v["id"]), v)).collect();
        let mut items = vec![];
        for n in news {
            let id = text(&n["id"]);
            let v = if n["type"] == "seriesMaster" { self.master(&id).await? } else if let Some(v) = many.get(&id) { Some(v.clone()) } else { self.there(&id).await? };
            items.extend(v.as_ref().and_then(|v| self.item(v)));
        }
        Ok(Down { items, all: Some(heads.iter().map(|h| text(&h["id"])).collect()), sync: today })
    }

    async fn up(&self, calendar: &str, p: &Push) -> Result<Up> {
        if !p.entry.more.is_empty() && !p.gone { let theirs = match &p.remote_id { Some(id) => self.there(id).await?, None => None }; return Ok(Up::No(t!("the calendar of Microsoft cannot repeat an event like this").into(), theirs.as_ref().and_then(|v| self.item(v)))) }
        let mut trouble = None;
        let (id, now, fresh) = match &p.remote_id {
            Some(id) => {
                let Some(v) = self.there(id).await? else { return Ok(if p.gone { Up::Done(There::default()) } else { Up::Clash(None) }) };
                if v["changeKey"] != p.etag.as_str() && !self.same(p, &v) && !self.found(&v).is_some_and(|t| p.wrote_series(p.raw.as_deref().and_then(|r| serde_json::from_str(r).ok()).and_then(|b: Value| self.found(&b)).as_ref(), &t)) { return Ok(Up::Clash(self.item(&v))) }
                (id.clone(), v, false)
            }
            None => {
                // The answer to an earlier try may have been lost. Microsoft makes no second one with the same number.
                let ours = async || -> Result<Option<Value>> { Ok(self.pages(self.at(&["calendars", calendar, "events"], &[("$select", "id,transactionId"), ("$top", "500")])).await?.into_iter().find(|v| v["transactionId"] == p.uid.as_str())) };
                if p.gone {
                    let Some(v) = ours().await? else { return Ok(Up::Done(There::default())) };
                    let id = text(&v["id"]);
                    let Some(v) = self.there(&id).await? else { return Ok(Up::Done(There::default())) };
                    (id, v, false)
                } else {
                    let mut body = match self.patch(None, &p.entry, p.tell, false) { Ok(b) => b, Err(why) => return Ok(Up::No(why, None)) };
                    body["transactionId"] = p.uid.as_str().into();
                    let a = loop {
                        let a = self.ask("POST", &self.at(&["calendars", calendar, "events"], &[]), Some(body.clone())).await?;
                        if a.status.as_u16() == 409 || !refused(&a).is_some_and(|w| less(&mut body, &mut trouble, w)) { break a }
                    };
                    let v = if a.status.as_u16() == 409 { match ours().await? { Some(v) => v, None => return Ok(Up::No(reason(&a), None)) } } else if let Some(w) = refused(&a) { return Ok(Up::No(w, None)) } else if a.status.is_success() { a.json()? } else { return Err(a.failed(&reason(&a))) };
                    let id = text(&v["id"]);
                    let Some(v) = self.there(&id).await? else { return Ok(Up::Clash(None)) };
                    (id, v, true)
                }
            }
        };
        let served = |v: &Value| self.read(v).is_some_and(|e| e.served);
        // Whoever has the guests told about the whole series means its single times too, which only go up again because it moved.
        let all = p.dirty && p.tell;
        // It became a meeting meanwhile, and nobody agreed to mail its guests.
        if served(&now) && !fresh && ((p.gone || p.dirty) && !p.tell || !all && p.times.iter().any(|t| t.dirty && !t.tell)) { return Ok(Up::Clash(self.item(&now))) }
        if p.gone {
            let a = self.ask("DELETE", &self.at(&["events", &id], &[]), None).await?;
            if let Some(w) = refused(&a) { return Ok(Up::No(w, self.item(&now))) }
            return if a.status.is_success() || matches!(a.status.as_u16(), 404 | 410) { Ok(Up::Done(There::default())) } else { Err(a.failed(&reason(&a))) }
        }
        let stop = async |why: String| -> Result<Up> { Ok(Up::No(why, self.there(&id).await?.as_ref().and_then(|v| self.item(v)))) };
        // A new one only if an earlier try brought an older version: guests are mailed with every change, also with one that is none.
        let older = || self.read(&now).is_some_and(|e| { let f = |d: &EventDraft| (d.title.clone(), d.start, d.end, d.all_day, d.place.clone(), if now["isOnlineMeeting"] == true { String::new() } else { d.notes.trim().to_string() }); f(&e.draft) != f(&p.entry.draft) || !known::same_rule(&e.draft, &p.entry.draft) || e.draft.private != p.entry.draft.private });
        if p.dirty && (!fresh || older()) { if let Some(w) = self.change(&id, &now, &p.entry, p.tell, false, &mut trouble).await? { return stop(w).await } }
        // A new one comes with gaps that a rule cannot say. Another rule or other hours make Microsoft forget them, and every time of the
        // series that was not like the rest.
        // `now` may be what an earlier try left there, whose answer was lost. What stood there before it is in the copy.
        let was = p.raw.as_deref().filter(|_| now["changeKey"] != p.etag.as_str()).and_then(|r| serde_json::from_str::<Value>(r).ok()).and_then(|v| self.found(&v)).or_else(|| self.found(&now)).filter(|_| p.dirty && !fresh);
        let had: HashSet<i64> = was.as_ref().map(|f| f.times.iter().map(|t| t.original_start).chain(f.entry.without.iter().copied()).collect()).unwrap_or_default();
        let mut changes: Vec<(i64, Option<&Entry>, bool, bool)> = p.entry.without.iter().filter(|_| fresh || p.dirty).map(|t| (*t, None, p.tell, false)).collect();
        for t in p.times.iter().filter(|t| t.dirty || had.contains(&t.moved.original_start)) { let c = (t.moved.original_start, (!t.moved.entry.cancelled).then_some(&t.moved.entry), t.tell || all, t.dirty); if let Some(o) = changes.iter_mut().find(|o| o.0 == c.0) { *o = c } else { changes.push(c) } }
        // Those that the user takes back are deleted there, and only another rule brings them again.
        let back: Vec<i64> = was.as_ref().filter(|w| w.entry.draft.start == p.entry.draft.start).map(|w| w.entry.without.clone()).unwrap_or_default().into_iter().filter(|t| !changes.iter().any(|c| c.0 == *t)).collect();
        if !changes.is_empty() || !back.is_empty() {
            let Some(v) = self.master(&id).await? else { return Ok(Up::Clash(None)) };
            let Some(m) = self.found(&v) else { return Err(Error::Server(t!("the calendar server gave an unreadable answer").into())) };
            if back.iter().any(|t| m.entry.without.contains(t)) { return stop(t!("Microsoft cannot bring back a time that was deleted").into()).await }
            for (at, to, tell, wish) in changes {
                if !wish && (m.entry.without.contains(&at) || m.times.iter().any(|t| t.original_start == at)) { continue }
                let old = m.times.iter().find(|t| t.original_start == at).map_or(at, |t| t.entry.draft.start);
                let Some(i) = self.instance(&id, &m.entry, at, old).await? else {
                    if to.is_none() || !wish { continue }
                    return stop(t!("Microsoft cannot bring back a time that was deleted").into()).await
                };
                let name = text(&i["id"]);
                match to {
                    Some(new) => {
                        // Forgotten there: what stands in its place now is the series, which says nothing about this one. So all of it is
                        // said, as it was before the series changed.
                        let one = |f: &Found| f.times.iter().find(|t| t.original_start == at).map(|t| t.entry.clone());
                        let forgotten = one(&m).is_none() && (had.contains(&at) || p.times.iter().any(|t| t.moved.original_start == at && t.remote_id.is_some()));
                        let new = &if !forgotten { new.clone() } else if let Some(before) = was.as_ref().and_then(one) { new.over(&before) } else { new.in_full() };
                        if let Some(w) = self.change(&name, &i, new, tell, true, &mut trouble).await? { return stop(w).await }
                    }
                    None => { let a = self.ask("DELETE", &self.at(&["events", &name], &[]), None).await?; if let Some(w) = refused(&a) { return stop(w).await } if !a.status.is_success() && a.status.as_u16() != 404 { return Err(a.failed(&reason(&a))) } }
                }
            }
        }
        // Outlook puts a declined meeting away. The next look takes it away here too.
        let Some(mut v) = self.there(&id).await? else { return Ok(Up::Done(There { id, etag: p.etag.clone(), raw: p.raw.clone(), trouble, ..There::default() })) };
        let wants = |e: &Entry| matches!(e.online, Some(Online::New | Online::Same(_)));
        // The link may come a moment later.
        if wants(&p.entry) && trouble.is_none() {
            for ms in super::PROMISED {
                if v["isOnlineMeeting"] != true || v["onlineMeeting"]["joinUrl"].is_string() { break }
                super::moment(ms).await;
                if let Some(n) = self.there(&id).await? { v = n }
            }
        }
        let made = self.found(&v);
        // Personal accounts take the wish and do nothing about it.
        let lacks = |f: &Found| wants(&p.entry) && f.entry.join.is_none() || p.times.iter().any(|t| t.dirty && !t.moved.entry.cancelled && wants(&t.moved.entry) && f.times.iter().find(|x| x.original_start == t.moved.original_start).is_none_or(|x| x.entry.join.is_none()));
        if trouble.is_none() && made.as_ref().is_some_and(lacks) { trouble = Some(t!("Microsoft did not make one. It needs an account of work or school with Teams.").into()) }
        if p.entry.online == Some(Online::Off) && v["isOnlineMeeting"] == true { trouble = Some(t!("Microsoft does not take the Teams meeting off an event again. Delete the event to be rid of it.").into()) }
        Ok(Up::Done(There { id, etag: text(&v["changeKey"]), served: served(&v), raw: Some(v.to_string()), times: vec![], made, trouble, now: self.item(&v).into_iter().collect() }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn draft(repeats: &str) -> EventDraft { EventDraft { calendar_id: 0, title: String::new(), start: zones::rfc3339("2026-03-18T08:30:00Z").unwrap(), end: 0, all_day: false, zone: "Europe/Berlin".into(), place: String::new(), notes: String::new(), repeats: repeats.into(), guests: vec![], alerts: vec![], free: false, ..Default::default() } }
    #[test]
    fn rules_there_and_back() {
        for (there, back) in [("FREQ=DAILY;INTERVAL=3;COUNT=5", ""), ("FREQ=WEEKLY;BYDAY=MO,WE", ""), ("FREQ=WEEKLY", "FREQ=WEEKLY;BYDAY=WE"), ("FREQ=DAILY;BYDAY=MO,TU", "FREQ=WEEKLY;BYDAY=MO,TU"), ("FREQ=MONTHLY", "FREQ=MONTHLY;BYMONTHDAY=18"), ("FREQ=MONTHLY;BYDAY=-1FR", ""), ("FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1", ""),
            ("FREQ=YEARLY", "FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=18"), ("FREQ=YEARLY;BYMONTH=11;BYDAY=4TH", ""), ("FREQ=WEEKLY;UNTIL=20260430;BYDAY=WE", "")] {
            let p = pattern(&draft(there)).unwrap_or_else(|| panic!("{there}"));
            let want = Rule::parse(if back.is_empty() { there } else { back }).unwrap();
            assert_eq!(Rule::parse(&rule(&p).unwrap()).unwrap(), want, "{there}: {p}");
        }
        for no in ["FREQ=MONTHLY;BYMONTHDAY=1,15", "FREQ=MONTHLY;BYMONTHDAY=-1", "FREQ=YEARLY;BYDAY=20MO", "FREQ=MONTHLY;BYDAY=5MO", "FREQ=DAILY;INTERVAL=2;BYDAY=MO", "FREQ=MONTHLY;BYMONTH=1,2"] { assert!(pattern(&draft(no)).is_none(), "{no}") }
        for (until, end) in [("20260320T230000Z", "2026-03-20"), ("20260320T083000Z", "2026-03-20"), ("20260320T082959Z", "2026-03-19"), ("20260320", "2026-03-20"), ("20260301T000000Z", "2026-03-18")] { assert_eq!(pattern(&draft(&format!("FREQ=DAILY;UNTIL={until}"))).unwrap()["range"]["endDate"], end, "{until}") }
        let p = pattern(&draft("FREQ=DAILY;UNTIL=20260321T230000Z")).unwrap();
        assert_eq!((&p["range"]["startDate"], &p["range"]["endDate"], &p["range"]["recurrenceTimeZone"]), (&json!("2026-03-18"), &json!("2026-03-21"), &json!("W. Europe Standard Time")));
    }
    #[test]
    fn whole_days_from_everywhere() {
        let g = Graph::new("https://graph.microsoft.com/v1.0/me/", "x", "me@test.dev").unwrap();
        for (start, zone) in [("2026-05-21T00:00:00.0000000", "Pacific/Auckland"), ("2026-05-20T22:00:00.0000000", "W. Europe Standard Time"), ("2026-05-21T04:00:00.0000000", "Eastern Standard Time"), ("2026-05-20T12:00:00.0000000", "New Zealand Standard Time")] {
            let e = g.read(&json!({ "isAllDay": true, "originalStartTimeZone": zone, "start": { "dateTime": start, "timeZone": "UTC" }, "end": { "dateTime": start, "timeZone": "UTC" } })).unwrap();
            assert_eq!(e.draft.start, zones::rfc3339("2026-05-21T00:00:00Z").unwrap(), "{zone}");
        }
    }
}
