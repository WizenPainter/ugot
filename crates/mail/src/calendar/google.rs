//! Google Calendar, version 3 of its interface.
//!
//! Google mails guests by itself when a change does not say otherwise, so every single one here says `sendUpdates`.

use super::{Answer, Auth, Calendars, Down, There, Up, Web};
use crate::{Error, Result};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use ugot_core::colors;
use ugot_core::calendar::{ics, known, meetings::{self, Online}, repeats::{stamp, write_day, write_time}, sync::{alike, Item, Push, PushTime, Remote, What}, zones::{self, DAY}, Answer as Said, Entry, EventDraft, Found, Guest};
use url::Url;

pub struct Google { web: Web, base: Url, token: String }

impl Google {
    pub fn new(base: &str, token: &str) -> Result<Self> { let base = Url::parse(base).map_err(|e| Error::Invalid(e.to_string()))?; Ok(Self { web: Web::new(base.host_str().unwrap_or_default())?, base, token: token.into() }) }
    pub(super) fn at(&self, path: &[&str], query: &[(&str, &str)]) -> Url {
        let mut u = self.base.clone();
        if let Ok(mut p) = u.path_segments_mut() { p.pop_if_empty().extend(path); }
        if !query.is_empty() { u.query_pairs_mut().extend_pairs(query); }
        u
    }
    pub(super) async fn ask(&self, method: &str, url: &Url, etag: &str, body: Option<Value>) -> Result<Answer> {
        let mut heads = vec![];
        if !etag.is_empty() { heads.push(("if-match", etag)) }
        if body.is_some() { heads.push(("content-type", "application/json")) } else if method == "POST" { heads.push(("content-length", "0")) }
        let a = self.web.ask(method, url, &Auth::Token(&self.token), &heads, body.map(|b| b.to_string())).await?;
        let why = reason(&a);
        // Too much at once is said with 403 too, and passes.
        if a.status.as_u16() == 403 && ["rateLimitExceeded", "userRateLimitExceeded", "quotaExceeded", "calendarUsageLimitsExceeded"].contains(&why.0.as_str()) { return Err(Error::Busy(t!("Google asks to wait a little").into())) }
        if a.status.as_u16() == 403 && ["accessNotConfigured", "insufficientPermissions"].contains(&why.0.as_str()) { return Err(Error::Invalid(t!("Google does not let Ugot see this calendar ({}). Connect it again.", why.1))) }
        if matches!(a.status.as_u16(), 401 | 429 | 500..=599) { return Err(a.failed(&why.1)) }
        Ok(a)
    }
    pub(super) async fn get(&self, url: &Url) -> Result<Value> { let a = self.ask("GET", url, "", None).await?; if a.status.is_success() { a.json() } else { Err(a.failed(&reason(&a).1)) } }
    async fn calendars(&self) -> Result<Vec<Value>> {
        let (mut out, mut page) = (vec![], String::new());
        for _ in 0..50 {
            let mut q = vec![("maxResults", "250"), ("showHidden", "false")];
            if !page.is_empty() { q.push(("pageToken", &page)) }
            let mut v = self.get(&self.at(&["users", "me", "calendarList"], &q)).await?;
            if let Value::Array(a) = v["items"].take() { out.extend(a) }
            page = text(&v["nextPageToken"]);
            if page.is_empty() { break }
        }
        Ok(out)
    }
    /// The address of the account: its first calendar is called like it.
    pub async fn owner(&self) -> Result<String> { self.calendars().await?.iter().find(|c| c["primary"] == true).map(|c| text(&c["id"])).ok_or_else(|| Error::Server(t!("Google did not say whose calendars these are").into())) }

    /// What is there under this name now. `None` when it is gone.
    async fn there(&self, calendar: &str, id: &str) -> Result<Option<Value>> {
        let a = self.ask("GET", &self.at(&["calendars", calendar, "events", id], &[]), "", None).await?;
        if matches!(a.status.as_u16(), 404 | 410) { return Ok(None) }
        if !a.status.is_success() { return Err(a.failed(&reason(&a).1)) }
        Ok(Some(a.json()?).filter(|v| v["status"] != "cancelled"))
    }
    /// One time of a series, also a cancelled one.
    async fn instance(&self, calendar: &str, id: &str, p: &Push, t: &PushTime) -> Result<Option<Value>> {
        let d = &p.entry.draft;
        let at = if d.all_day { day(t.moved.original_start) } else { rfc(t.moved.original_start) };
        let mut v = self.get(&self.at(&["calendars", calendar, "events", id, "instances"], &[("originalStart", &at), ("showDeleted", "true"), ("maxResults", "5")])).await?;
        Ok(match v["items"].take() { Value::Array(a) => a.into_iter().next(), _ => None })
    }
}
pub(super) fn reason(a: &Answer) -> (String, String) {
    let v: Value = serde_json::from_str(&a.body).unwrap_or_default();
    (text(&v["error"]["errors"][0]["reason"]), text(&v["error"]["message"]))
}
fn text(v: &Value) -> String { v.as_str().unwrap_or_default().into() }
fn rfc(ms: i64) -> String { let t = write_time(ms.div_euclid(1000)); format!("{}-{}-{}T{}:{}:{}Z", &t[..4], &t[4..6], &t[6..8], &t[9..11], &t[11..13], &t[13..]) }
fn day(ms: i64) -> String { let t = write_day(ms.div_euclid(DAY * 1000)); format!("{}-{}-{}", &t[..4], &t[4..6], &t[6..]) }

// ----------------------------------------------------------------- reading

/// The moment, whether it is a whole day, and the zone if there is one.
fn when(v: &Value) -> Option<(i64, bool, String)> {
    if let Some(d) = v["date"].as_str() { return Some((stamp(&d.replace('-', ""))?.0 * DAY * 1000, true, String::new())) }
    Some((zones::rfc3339(v["dateTime"].as_str()?)?, false, text(&v["timeZone"])))
}
fn said(v: &Value) -> Said { match v.as_str() { Some("accepted") => Said::Yes, Some("tentative") => Said::Maybe, Some("declined") => Said::No, _ => Said::Waiting } }
fn status(a: Said) -> &'static str { match a { Said::Waiting => "needsAction", Said::Yes => "accepted", Said::Maybe => "tentative", Said::No => "declined" } }

/// `defaults`: the alerts of the calendar, for events that have none of their own.
fn read(v: &Value) -> Option<Entry> {
    let (start, all_day, zone) = when(&v["start"])?;
    let end = when(&v["end"]).map_or(start, |e| e.0).max(start);
    let notes = text(&v["description"]);
    let notes = if notes.contains('<') && notes.contains('>') { mail_parser::decoders::html::html_to_text(&notes).trim().to_string() } else { notes };
    let mail = |g: &Value| text(&g["email"]).to_lowercase();
    let mut guests: Vec<Guest> = vec![];
    if v["attendees"].as_array().is_some_and(|a| !a.is_empty()) {
        guests.push(Guest { email: mail(&v["organizer"]), name: text(&v["organizer"]["displayName"]), answer: Said::Yes, organizer: true });
        for a in v["attendees"].as_array().into_iter().flatten().filter(|a| a["resource"] != true) {
            let g = Guest { email: mail(a), name: text(&a["displayName"]), answer: said(&a["responseStatus"]), organizer: false };
            match guests.iter_mut().find(|x| x.email == g.email) { Some(x) => { x.answer = g.answer; if x.name.is_empty() { x.name = g.name } } None => guests.push(g) }
        }
        guests.retain(|g| !g.email.is_empty());
    }
    let me = v["attendees"].as_array().into_iter().flatten().find(|a| a["self"] == true).map(mail).or_else(|| (v["organizer"]["self"] == true).then(|| mail(&v["organizer"])));
    let list = if v["reminders"]["useDefault"] == true { &v["_defaults"] } else { &v["reminders"]["overrides"] };
    let mut alerts: Vec<i32> = list.as_array().into_iter().flatten().filter(|r| r["method"] == "popup").filter_map(|r| r["minutes"].as_i64()?.try_into().ok()).collect();
    alerts.sort_unstable(); alerts.dedup();
    // The rules are lines of iCalendar, so its reader reads them.
    let z = zones::zone(&zone).unwrap_or_else(zones::utc);
    let lines: String = v["recurrence"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|l| l.replace(['\r', '\n'], "") + "\n").collect();
    let (mut repeats, mut more, mut without) = (String::new(), vec![], vec![]);
    if !lines.is_empty() {
        let begin = if all_day { format!("DTSTART;VALUE=DATE:{}", write_day(start / 1000 / DAY)) } else if zone.is_empty() { format!("DTSTART:{}Z", write_time(start / 1000)) } else { format!("DTSTART;TZID={}:{}", zones::named(&zone), write_time(zones::local(start, &z))) };
        if let Some(f) = ics::read(&format!("BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:x\n{begin}\n{lines}END:VEVENT\nEND:VCALENDAR\n"), "UTC").ok().and_then(|f| f.events.into_iter().next()) { (repeats, more, without) = (f.entry.draft.repeats, f.entry.more, f.entry.without) }
    }
    let video = v["conferenceData"]["entryPoints"].as_array().into_iter().flatten().find(|e| e["entryPointType"] == "video").and_then(|e| meetings::known(e["uri"].as_str()?));
    let place = text(&v["location"]);
    let join = v["hangoutLink"].as_str().and_then(meetings::known).or(video).or_else(|| ics::join_link([place.as_str(), &notes]));
    let known::Facts { private, color, end_zone } = known::google(v);
    let draft = EventDraft { calendar_id: 0, title: crate::one_line(&text(&v["summary"]), 2000), start, end, all_day, zone: if all_day { String::new() } else { zones::named(&zone) }, place, notes, repeats, guests, alerts, free: v["transparency"] == "transparent", end_zone: end_zone.unwrap_or_default(), private: private == Some(true), color: color.flatten() };
    Some(Entry { more, without, join, me, sequence: v["sequence"].as_i64().unwrap_or(0), changed: v["updated"].as_str().and_then(zones::rfc3339).unwrap_or(0), cancelled: v["status"] == "cancelled", ..Entry::new(draft) })
}
fn item(v: &Value) -> Option<Item> {
    let (id, etag) = (text(&v["id"]), text(&v["etag"]));
    if id.is_empty() { return None }
    let (of, gone) = (text(&v["recurringEventId"]), v["status"] == "cancelled");
    let what = if !of.is_empty() {
        let (at, ..) = when(&v["originalStartTime"])?;
        // A cancelled one says little more than when it would have been.
        let entry = read(v).unwrap_or_else(|| Entry { cancelled: true, ..Entry::new(EventDraft { calendar_id: 0, title: String::new(), start: at, end: at, all_day: false, zone: String::new(), place: String::new(), notes: String::new(), repeats: String::new(), guests: vec![], alerts: vec![], free: false, ..Default::default() }) });
        What::Time { of, original_start: at, entry: Entry { cancelled: gone, ..entry } }
    } else if gone { What::Gone } else { What::Event { found: Found { uid: Some(text(&v["iCalUID"])).filter(|u| !u.is_empty()).unwrap_or_else(|| id.clone()), entry: read(v)?, times: vec![] }, whole: false } };
    Some(Item { remote_id: id, etag, raw: matches!(what, What::Event { .. }).then(|| v.to_string()), what })
}

// ----------------------------------------------------------------- writing

fn moments(d: &EventDraft) -> (Value, Value) {
    // `null` takes away what a whole day or a time had before.
    let one = |ms: i64, zone: &str| if d.all_day { json!({ "date": day(ms), "dateTime": null, "timeZone": null }) } else { json!({ "dateTime": rfc(ms), "timeZone": if zone.is_empty() { "UTC" } else { zone }, "date": null }) };
    (one(d.start, &d.zone), one(d.end, if d.end_zone.is_empty() { &d.zone } else { &d.end_zone }))
}
fn lines(e: &Entry) -> Vec<String> {
    let d = &e.draft;
    let mut v = vec![];
    if !d.repeats.is_empty() { v.push(format!("RRULE:{}", d.repeats)) }
    for (n, all) in [("RDATE", &e.more), ("EXDATE", &e.without)] {
        if all.is_empty() { continue }
        let one = |t: &i64| if d.all_day { write_day(t / 1000 / DAY) } else { format!("{}Z", write_time(t.div_euclid(1000))) };
        v.push(format!("{n}{}:{}", if d.all_day { ";VALUE=DATE" } else { "" }, all.iter().map(one).collect::<Vec<_>>().join(",")));
    }
    v
}
/// Only what is different from `old`. `guests`: Google may have them, because the user wants them told, or has just answered.
fn patch(old: Option<(&Entry, &Value)>, new: &Entry, tell: bool, single: bool) -> Value {
    let new = &old.map_or_else(|| new.clone(), |o| new.over(o.0));
    let mut m = Map::new();
    let (o, n) = (old.map(|o| &o.0.draft), &new.draft);
    let mut set = |k: &str, a: Option<&str>, b: &str| if a.unwrap_or_default() != b { m.insert(k.into(), b.into()); };
    set("summary", o.map(|o| &*o.title), &n.title);
    set("location", o.map(|o| &*o.place), &n.place);
    set("description", o.map(|o| &*o.notes), &n.notes);
    if o.is_none_or(|o| (o.start, o.end, o.all_day, &o.zone, &o.end_zone) != (n.start, n.end, n.all_day, &n.zone, &n.end_zone)) { let (a, b) = moments(n); m.insert("start".into(), a); m.insert("end".into(), b); }
    if !single && old.map(|o| lines(o.0)).unwrap_or_default() != lines(new) { m.insert("recurrence".into(), json!(lines(new))); }
    if o.is_some_and(|o| o.free) != n.free { m.insert("transparency".into(), if n.free { "transparent" } else { "opaque" }.into()); }
    if o.is_some_and(|o| o.private) != n.private { m.insert("visibility".into(), if n.private { "private" } else { "default" }.into()); }
    // By the nearest of the eleven that Google has.
    if o.and_then(|o| o.color) != n.color { m.insert("colorId".into(), n.color.map_or(Value::Null, |c| (1 + colors::nearest(&colors::GOOGLE, c)).to_string().into())); }
    if o.map_or(&[][..], |o| &o.alerts) != n.alerts {
        let mails = old.into_iter().flat_map(|o| o.1["reminders"]["overrides"].as_array().cloned().unwrap_or_default()).filter(|r| r["method"] != "popup");
        m.insert("reminders".into(), json!({ "useDefault": false, "overrides": mails.chain(n.alerts.iter().filter(|a| **a >= 0).map(|a| json!({ "method": "popup", "minutes": a }))).take(5).collect::<Vec<_>>() }));
    }
    let had = old.and_then(|o| o.1["attendees"].as_array().cloned()).unwrap_or_default();
    let who = |v: &Value| text(&v["email"]).to_lowercase();
    if tell && !new.guests_here && o.is_none_or(|o| o.guests != n.guests) && !(n.guests.is_empty() && had.is_empty()) {
        let alone = !n.guests.iter().any(|g| !g.organizer);
        // What Google knows about a guest stays, and with it what they answered.
        let all: Vec<Value> = n.guests.iter().filter(|_| !alone).map(|g| had.iter().find(|h| who(h) == g.email).cloned().unwrap_or_else(|| { let mut v = json!({ "email": g.email, "responseStatus": status(if g.organizer { Said::Yes } else { Said::Waiting }) }); if !g.name.is_empty() { v["displayName"] = g.name.as_str().into() } v })).collect();
        m.insert("attendees".into(), json!(all));
    } else if let (Some(me), Some(o)) = (&new.me, o) {
        let mine = |d: &EventDraft| d.guests.iter().find(|g| g.email == *me).map(|g| g.answer);
        if let (Some(a), true) = (mine(n), mine(o) != mine(n)) { let all: Vec<Value> = had.into_iter().map(|mut h| { if who(&h) == *me { h["responseStatus"] = status(a).into() } h }).collect(); if !all.is_empty() { m.insert("attendees".into(), json!(all)); } }
    }
    Value::Object(m)
}
/// A single time that was deleted comes back. What is not said it takes from the series, so also what is empty or as usual is said.
fn again(body: &mut Value, new: &Entry) {
    use ugot_core::calendar::known::Field;
    let d = &new.draft;
    let open = |f: Field| !new.kept.contains(&f) && !new.unknown.contains(&f);
    body["status"] = "confirmed".into();
    for (k, v) in [("summary", &d.title), ("location", &d.place), ("description", &d.notes)] { body[k] = v.as_str().into() }
    body["transparency"] = if d.free { "transparent" } else { "opaque" }.into();
    if open(Field::Private) { body["visibility"] = if d.private { "private" } else { "default" }.into() } else if let Some(m) = body.as_object_mut() { m.remove("visibility"); }
    if open(Field::Color) { if d.color.is_none() { body["colorId"] = Value::Null } } else if let Some(m) = body.as_object_mut() { m.remove("colorId"); }
    if body["reminders"].is_null() { body["reminders"] = json!({ "useDefault": false, "overrides": [] }) }
}
/// The meeting of an event that is `now` there. Google copies one from the words it gave for it.
fn meet(body: &mut Value, wish: Option<&Online>, now: Option<&Value>) -> Result<()> {
    let has = now.is_some_and(|n| n["conferenceData"].is_object());
    body["conferenceData"] = match wish {
        Some(Online::New) if !has => json!({ "createRequest": { "requestId": crate::oauth::random()?, "conferenceSolutionKey": { "type": "hangoutsMeet" } } }),
        Some(Online::Same(c)) if !has => { let mut c: Value = serde_json::from_str(c).unwrap_or_default(); if let Some(m) = c.as_object_mut() { m.remove("createRequest"); } c }
        Some(Online::Off) if has => Value::Null,
        _ => return Ok(()),
    };
    Ok(())
}
/// Without it Google ignores what is said about a meeting. With it and nothing said it could take one away, so it is said only then.
fn about(mut url: Url, body: &Value) -> Url { if body.get("conferenceData").is_some() { url.query_pairs_mut().append_pair("conferenceDataVersion", "1"); } url }
/// Refused with this wish: the next to try, or none at all. The event matters more.
fn less(wish: &mut Option<Online>, body: &Value, trouble: &mut Option<String>, why: &str) -> bool {
    if body.get("conferenceData").is_none() { return false }
    *wish = match wish { Some(Online::Same(_)) => Some(Online::New), _ => { *trouble = Some(why.into()); None } };
    true
}
fn updates(tell: bool) -> [(&'static str, &'static str); 1] { [("sendUpdates", if tell { "all" } else { "none" })] }

impl Calendars for Google {
    async fn list(&self) -> Result<Vec<Remote>> {
        Ok(self.calendars().await?.iter().filter(|c| c["deleted"] != true && c["accessRole"] != "freeBusyReader").map(|c| Remote {
            remote_id: text(&c["id"]), name: Some(text(&c["summaryOverride"])).filter(|s| !s.is_empty()).unwrap_or_else(|| text(&c["summary"])),
            color: c["backgroundColor"].as_str().and_then(|h| u32::from_str_radix(h.strip_prefix('#')?, 16).ok()), writable: matches!(c["accessRole"].as_str(), Some("owner" | "writer" | "writerWithoutPrivateAccess")),
        }).collect())
    }

    async fn down(&self, calendar: &str, sync: &str, _: &HashMap<String, String>) -> Result<Down> {
        let mut sync = sync.to_string();
        'again: loop {
            let (mut items, mut all, mut page) = (vec![], HashSet::new(), String::new());
            for _ in 0..1000 {
                let mut q = vec![("maxResults", "2500"), ("showDeleted", "true"), ("singleEvents", "false")];
                if !sync.is_empty() { q.push(("syncToken", &sync)) }
                if !page.is_empty() { q.push(("pageToken", &page)) }
                let a = self.ask("GET", &self.at(&["calendars", calendar, "events"], &q), "", None).await?;
                // Too long ago for Google: all of it again.
                if a.status.as_u16() == 410 && !sync.is_empty() { sync.clear(); continue 'again }
                if !a.status.is_success() { return Err(a.failed(&reason(&a).1)) }
                let mut v = a.json()?;
                let defaults = v["defaultReminders"].take();
                if let Value::Array(events) = v["items"].take() {
                    for mut e in events {
                        // Where somebody works is no event.
                        if e["eventType"] == "workingLocation" { continue }
                        if e["reminders"]["useDefault"] == true { e["_defaults"] = defaults.clone() }
                        let Some(i) = item(&e) else { continue };
                        if !matches!(i.what, What::Gone) { all.insert(i.remote_id.clone()); }
                        items.push(i);
                    }
                }
                page = text(&v["nextPageToken"]);
                if page.is_empty() { return Ok(Down { items, all: sync.is_empty().then_some(all), sync: text(&v["nextSyncToken"]) }) }
            }
            return Err(Error::Server(t!("the calendar server sent more than Ugot accepts").into()))
        }
    }

    async fn up(&self, calendar: &str, p: &Push) -> Result<Up> {
        let own = p.uid.split('@').next().unwrap_or_default().to_string();
        let id = p.remote_id.clone().unwrap_or_else(|| own.clone());
        let place = |tell: bool| self.at(&["calendars", calendar, "events", &id], &updates(tell));
        let no = |a: &Answer| -> Option<String> { matches!(a.status.as_u16(), 400 | 403 | 404 | 409 | 413).then(|| { let r = reason(a).1; if r.is_empty() { a.status.to_string() } else { r } }) };
        let base: Option<Value> = p.raw.as_deref().and_then(|r| serde_json::from_str(r).ok());
        // The same words under another version are no conflict.
        let same = |theirs: &Value| { let f = |v: &Value| read(v).map(|entry| Found { uid: String::new(), entry, times: vec![] }); let mut t = theirs.clone(); if let Some(b) = &base { t["_defaults"] = b["_defaults"].clone() } matches!((base.as_ref().and_then(f), f(&t)), (Some(a), Some(b)) if alike(&a, &b)) };

        // What Ugot wrote itself, and no answer came, is none either.
        let ours = |theirs: &Value| { let f = |v: &Value| read(v).map(|entry| Found { uid: String::new(), entry, times: vec![] }); let mut t = theirs.clone(); if let Some(b) = &base { t["_defaults"] = b["_defaults"].clone() } f(&t).is_some_and(|t| p.wrote(base.as_ref().and_then(f).as_ref(), &t)) };

        if p.gone {
            let mut etag = p.etag.clone();
            for _ in 0..3 {
                let a = self.ask("DELETE", &place(p.tell), &etag, None).await?;
                match a.status.as_u16() {
                    200..=299 | 404 | 410 => return Ok(Up::Done(There::default())),
                    412 => match self.there(calendar, &id).await? { None => return Ok(Up::Done(There::default())), Some(t) if same(&t) || ours(&t) => etag = text(&t["etag"]), Some(t) => return Ok(Up::Clash(item(&t))) },
                    _ => return match no(&a) { Some(w) => Ok(Up::No(w, self.there(calendar, &id).await?.as_ref().and_then(item))), None => Err(a.failed(&reason(&a).1)) },
                }
            }
            return Err(Error::Busy(t!("Google asks to wait a little").into()))
        }

        let (mut now, mut fresh) = (base.clone(), false);
        let (mut wish, mut trouble) = (p.entry.online.clone(), None);
        while p.remote_id.is_none() && !fresh {
            let mut body = patch(None, &p.entry, p.tell, false);
            body["id"] = own.as_str().into();
            meet(&mut body, wish.as_ref(), None)?;
            let a = self.ask("POST", &about(self.at(&["calendars", calendar, "events"], &updates(p.tell)), &body), "", Some(body.clone())).await?;
            match a.status.as_u16() {
                200..=299 => { now = Some(a.json()?); fresh = true }
                // It arrived earlier, and the answer did not. Goes on as with any other change.
                409 => { now = self.there(calendar, &id).await?; if now.is_none() { return Ok(Up::Clash(None)) } break }
                400 | 403 if less(&mut wish, &body, &mut trouble, &reason(&a).1) => {}
                _ => return match no(&a) { Some(w) => Ok(Up::No(w, None)), None => Err(a.failed(&reason(&a).1)) },
            }
        }
        if p.dirty && !fresh {
            let mut etag = if p.remote_id.is_none() { now.as_ref().map(|n| text(&n["etag"])).unwrap_or_default() } else { p.etag.clone() };
            let mut left = 3;
            loop {
                let Some(old) = now.as_ref().and_then(|n| Some((read(n)?, n))) else { now = self.there(calendar, &id).await?; if now.is_none() { return Ok(Up::Clash(None)) } left -= 1; if left == 0 { return Err(Error::Server(t!("the calendar server gave an unreadable answer").into())) } continue };
                let mut body = patch(Some((&old.0, old.1)), &p.entry, p.tell, false);
                meet(&mut body, wish.as_ref(), Some(old.1))?;
                // Nothing to say, as after an undo. Google may have deleted it all the same, and only the answer to that was lost.
                if body.as_object().is_some_and(Map::is_empty) {
                    let Some(mut t) = self.there(calendar, &id).await? else { return Ok(Up::Clash(None)) };
                    // It may also have what was taken back since, from a try without an answer.
                    if left > 0 && text(&t["etag"]) != text(&old.1["etag"]) && !same(&t) && ours(&t) { if let Some(b) = &base { t["_defaults"] = b["_defaults"].clone() } (etag, left, now) = (text(&t["etag"]), left - 1, Some(t)); continue }
                    break
                }
                let a = self.ask("PATCH", &about(place(p.tell), &body), &etag, Some(body.clone())).await?;
                match a.status.as_u16() {
                    200..=299 => { let mut v = a.json()?; if let Some(b) = &base { v["_defaults"] = b["_defaults"].clone() } now = Some(v); break }
                    404 | 410 => return Ok(Up::Clash(None)),
                    412 => match self.there(calendar, &id).await? { None => return Ok(Up::Clash(None)), Some(mut t) if left > 0 && (same(&t) || p.remote_id.is_none() || ours(&t)) => { etag = text(&t["etag"]); left -= 1; if let Some(b) = &base { t["_defaults"] = b["_defaults"].clone() } now = Some(t) } Some(t) => return Ok(Up::Clash(item(&t))) },
                    400 | 403 if less(&mut wish, &body, &mut trouble, &reason(&a).1) => {}
                    _ => return match no(&a) { Some(w) => Ok(Up::No(w, self.there(calendar, &id).await?.as_ref().and_then(item))), None => Err(a.failed(&reason(&a).1)) },
                }
            }
        }

        // It makes the meeting a moment later.
        if wish.as_ref().is_some_and(|w| *w != Online::Off) {
            let state = |n: &Option<Value>| n.as_ref().map(|n| text(&n["conferenceData"]["createRequest"]["status"]["statusCode"])).unwrap_or_default();
            for ms in super::PROMISED {
                if state(&now) != "pending" { break }
                super::moment(ms).await;
                match self.there(calendar, &id).await? { Some(mut v) => { if let Some(b) = &base { v["_defaults"] = b["_defaults"].clone() } now = Some(v) } None => break }
            }
            if trouble.is_none() && state(&now) != "pending" && now.as_ref().and_then(read).is_none_or(|e| e.join.is_none()) { trouble = Some(t!("Google did not make one.").into()) }
        }

        let time = |i: &Value| { let mut i = i.clone(); if let Some(b) = &base { i["_defaults"] = b["_defaults"].clone() } let gone = i["status"] == "cancelled"; if gone { Some(Entry { cancelled: true, ..Entry::new(EventDraft::default()) }) } else { read(&i) } };
        let (mut times, mut all) = (vec![], vec![]);
        let mut has = |v: &Value| { let mut v = v.clone(); if let Some(b) = &base { v["_defaults"] = b["_defaults"].clone() } all.extend(item(&v)) };
        if let Some(n) = now.as_ref().filter(|_| p.dirty || fresh) { has(n) }
        'times: for t in p.times.iter().filter(|t| t.dirty) {
            let at = t.moved.original_start;
            let i = self.instance(calendar, &id, p, t).await?;
            let Some(i) = i else { if t.moved.entry.cancelled { continue } return Ok(Up::No(t!("That time is no longer in the series.").into(), self.there(calendar, &id).await?.as_ref().and_then(item))) };
            let name = text(&i["id"]);
            // Changed there since it was last seen here. In a series that moved it is another one, whose version says nothing.
            if t.remote_id.as_deref().is_none_or(|r| r.is_empty() || r == name) && !t.etag.is_empty() && !i["etag"].is_null() && text(&i["etag"]) != t.etag && !time(&i).is_some_and(|e| p.wrote_time(at, &e)) { if let Some(theirs) = item(&i) { return Ok(Up::Clash(Some(theirs))) } }
            let url = self.at(&["calendars", calendar, "events", &name], &updates(t.tell));
            let gone = i["status"] == "cancelled";
            let a = if t.moved.entry.cancelled { if gone { continue } self.ask("DELETE", &url, "", None).await? } else {
                let old = read(&i).filter(|_| !gone);
                let mut body = patch(old.as_ref().map(|o| (o, &i)), &t.moved.entry, t.tell, true);
                if gone { again(&mut body, &t.moved.entry) }
                let (mut wish, plain) = (t.moved.entry.online.clone(), body.clone());
                loop {
                    meet(&mut body, wish.as_ref(), Some(&i))?;
                    if body.as_object().is_some_and(Map::is_empty) { has(&i); times.push((at, name, text(&i["etag"]))); continue 'times }
                    let a = self.ask("PATCH", &about(url.clone(), &body), "", Some(body.clone())).await?;
                    if !matches!(a.status.as_u16(), 400 | 403) || !less(&mut wish, &body, &mut trouble, &reason(&a).1) { break a }
                    body = plain.clone();
                }
            };
            if let Some(w) = no(&a) { return Ok(Up::No(w, item(&i))) }
            if !a.status.is_success() && a.status.as_u16() != 410 { return Err(a.failed(&reason(&a).1)) }
            let v = serde_json::from_str::<Value>(&a.body).unwrap_or_default();
            if v["id"].is_string() { has(&v) }
            times.push((at, name, text(&v["etag"])));
        }
        let etag = now.as_ref().map(|n| text(&n["etag"])).filter(|e| !e.is_empty()).unwrap_or_else(|| p.etag.clone());
        let made = now.as_ref().and_then(read).map(|entry| Found { uid: p.uid.clone(), entry, times: vec![] });
        Ok(Up::Done(There { id, etag, raw: now.map(|n| n.to_string()), served: false, times, made, trouble, now: all }))
    }
}
