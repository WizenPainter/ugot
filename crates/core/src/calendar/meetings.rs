//! Online meetings: which links lead into one, the services that can make one, and the user's own links.
//!
//! A link becomes a button only if its service is in the list below. Nothing here opens one or reaches the network.
//!
//! A service that can make one is a small file beside this one and a line in [`SERVICES`]. Those of a calendar make it when the event
//! goes up: until then the wish waits in [`Entry::online`], so nothing is made before the user saves, and undo takes the wish back.

mod jitsi;
mod meet;
mod teams;

use super::{store::Row, sync::Push, Entry, EventDraft, Found, Origin};
use crate::{Error, Event, Result, Store};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Names of services, and how their links begin. Subdomains count too. What comes after has to say which meeting it is.
const LINKS: [(&str, &[&str]); 47] = [
    ("Google Meet", &["meet.google.com/", "g.co/meet/"]),
    ("Zoom", &["zoom.us/j/", "zoom.us/my/", "zoom.us/w/", "zoom.us/s/", "zoomgov.com/j/", "zoom.com.cn/j/", "zoom.com/j/", "zoom.com/my/"]),
    ("Microsoft Teams", &["teams.microsoft.com/l/meetup-join", "teams.microsoft.com/meet/", "teams.live.com/meet/", "teams.microsoft.us/l/meetup-join", "teams.cloud.microsoft/l/meetup-join", "teams.cloud.microsoft/meet/"]),
    ("Webex", &["webex.com/"]), ("Jitsi", &["meet.jit.si/", "8x8.vc/"]), ("Whereby", &["whereby.com/"]), ("FaceTime", &["facetime.apple.com/join"]),
    ("Slack", &["app.slack.com/huddle/"]), ("Signal", &["signal.link/call"]), ("WhatsApp", &["call.whatsapp.com/"]), ("Proton Meet", &["meet.proton.me/"]), ("Ugot", &["meet.ugotmai.co/"]),
    ("Amazon Chime", &["chime.aws/"]), ("GoTo Meeting", &["gotomeeting.com/join", "meet.goto.com/", "gotomeet.me/"]), ("RingCentral", &["meetings.ringcentral.com/j/", "v.ringcentral.com/join/", "video.ringcentral.com/join/"]),
    ("Dialpad", &["meetings.dialpad.com/"]), ("Zoho Meeting", &["meet.zoho.com/", "meet.zoho.eu/", "meet.zoho.in/", "meeting.zoho.com/", "meeting.zoho.eu/", "meeting.zoho.in/"]), ("Livestorm", &["app.livestorm.co/"]), ("Gather", &["app.gather.town/"]),
    ("Butter", &["app.butter.us/"]), ("Daily", &["daily.co/"]), ("Doxy.me", &["doxy.me/"]), ("Element Call", &["call.element.io/"]), ("Cal Video", &["app.cal.com/video/", "cal.com/video/"]), ("Adobe Connect", &["adobeconnect.com/"]),
    ("ClickMeeting", &["clickmeeting.com/"]), ("LiveKit", &["meet.livekit.io/"]), ("Eyeson", &["app.eyeson.com/"]), ("Pexip", &["pexip.me/meet"]), ("Huddle01", &["huddle01.app/"]),
    ("kMeet", &["kmeet.infomaniak.com/"]), ("Framatalk", &["framatalk.org/"]), ("Senfcall", &["senfcall.de/"]),
    ("Tencent Meeting", &["meeting.tencent.com/dm/", "meeting.tencent.com/p/", "meeting.tencent.com/s/"]), ("VooV Meeting", &["voovmeeting.com/dm/", "voovmeeting.com/p/"]), ("DingTalk", &["meeting.dingtalk.com/j/"]), ("Feishu", &["vc.feishu.cn/j/"]), ("Lark", &["vc.larksuite.com/j/"]),
    ("Yandex Telemost", &["telemost.yandex.ru/j/", "telemost.yandex.com/j/", "telemost.360.yandex.ru/j/"]), ("VK", &["vk.com/call/join/"]), ("Kontur Talk", &["ktalk.ru/"]), ("SberJazz", &["jazz.sber.ru/", "salutejazz.ru/"]),
    ("JioMeet", &["jiomeetpro.jio.com/"]), ("RemoteMeeting", &["remotemeeting.com/"]), ("Gooroomee", &["gooroomee.com/"]),
    // Last, because such a link may only lead to where people write to each other.
    ("Discord", &["discord.com/channels/", "discord.com/events/"]), ("Discord", &["discord.gg/", "discord.com/invite/"]),
];
/// The place of a link in the list, the best first.
fn rank(url: &str) -> Option<usize> {
    let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
    if url.len() > 2000 || host.contains(['@', ':', '\\']) { return None }
    let host = host.to_ascii_lowercase();
    let ours = |c: &&str| { let (h, p) = c.split_once('/').unwrap_or((c, "")); (host == h || host.strip_suffix(h).is_some_and(|r| r.ends_with('.'))) && path.starts_with(p) && path.len() > p.len().max(1) };
    LINKS.iter().position(|s| s.1.iter().any(|c| ours(&c)))
}
fn links(t: &str) -> impl Iterator<Item = &str> {
    t.match_indices("https://").take(200).map(|(i, _)| t[i..].split(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '"' | '\'' | ')' | ']' | '\\')).next().unwrap_or_default().trim_end_matches(['.', ',', ';']))
}
/// Whose meeting this link leads to.
pub fn service(url: &str) -> Option<&'static str> { rank(url).map(|i| LINKS[i].0) }
/// The link to join a call by, out of what people wrote. A way into a chat counts only if there is nothing better.
pub fn link<'a>(texts: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let all = || LINKS.len() - 2;
    texts.into_iter().flat_map(links).filter_map(|u| Some((rank(u)?.max(all()), u))).min_by_key(|x| x.0).map(|x| x.1.into())
}
/// What a calendar's service gives as the way in. It may come from whoever wrote the event, so it has to be a service that is known too.
pub fn known(url: &str) -> Option<String> { service(url).map(|_| url.into()) }

// ----------------------------------------------------------------- services that make one

pub enum Way {
    /// The service of a calendar makes it with the event. `stays`: and does not take it off again.
    Calendar { origin: Origin, stays: bool },
    /// A link that is made here and stands in the event like any other text.
    Link(fn() -> Result<String>),
}
pub struct Service { pub id: &'static str, pub name: &'static str, pub way: Way, /// What the user should know before.
    pub note: fn() -> &'static str }
pub const SERVICES: [&Service; 3] = [&meet::MEET, &teams::TEAMS, &jitsi::JITSI];
impl Service {
    /// Whether an event in a calendar from there can have one.
    pub fn fits(&self, o: Origin) -> bool { match self.way { Way::Calendar { origin, .. } => origin == o, Way::Link(_) => true } }
}
pub fn by_id(id: &str) -> Option<&'static Service> { SERVICES.into_iter().find(|s| s.id == id) }
/// The one that comes with this calendar.
pub fn of_calendar(o: Origin) -> Option<&'static Service> { SERVICES.into_iter().find(|s| matches!(s.way, Way::Calendar { origin, .. } if origin == o)) }

/// What the calendar's service still has to do about the meeting of an event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Online { New, /// The one it had, in the words of the service.
    Same(String), Off }
/// The meeting that the service keeps with this event.
fn kept(raw: Option<&str>) -> Option<serde_json::Value> {
    let v: serde_json::Value = serde_json::from_str(raw?).ok()?;
    if v["isOnlineMeeting"] == true { return Some(true.into()) }
    Some(v["conferenceData"].clone()).filter(|c| c.is_object())
}
fn written(d: &EventDraft) -> Option<String> { link([d.place.as_str(), &d.notes]) }
/// The link that only the service knows.
fn theirs(e: &Entry) -> Option<&String> { e.join.as_ref().filter(|j| !e.draft.place.contains(*j) && !e.draft.notes.contains(*j)) }
fn wished(e: &Entry) -> bool { matches!(e.online, Some(Online::New | Online::Same(_))) }

/// The way into an event that was changed. `want`: the user asked for a meeting of the calendar's service, or wants none any more.
pub(super) fn wish(e: &mut Entry, old: &Entry, want: Option<bool>, origin: Origin) {
    e.join = if want == Some(false) { written(&e.draft) } else { theirs(old).cloned().or_else(|| written(&e.draft)) };
    if let Some(w) = want.filter(|_| of_calendar(origin).is_some()) { e.online = Some(if w { Online::New } else { Online::Off }) }
}
/// The event becomes a new one in a calendar from `to`. A meeting belongs to its event, so it needs one of its own.
pub(super) fn moved(n: &mut Row, to: Origin) {
    let new = |e: &mut Entry, had: bool| {
        let had = (had || wished(e)) && e.online != Some(Online::Off);
        e.online = (had && of_calendar(to).is_some()).then_some(Online::New);
        if e.online.is_some() { e.join = written(&e.draft) }
        e.online.is_some()
    };
    let had = kept(n.raw.as_deref()).is_some();
    let all = new(&mut n.entry, had);
    // Its times get that of the series.
    for t in &mut n.times { if !new(&mut t.moved.entry, false) && all { t.moved.entry.join = written(&t.moved.entry.draft) } }
}
/// The service has to make the event anew, as it was, with the meeting that it had.
pub(super) fn again(r: &mut Row) {
    let Some(k) = kept(r.raw.as_deref()) else { return };
    if r.entry.online.is_none() { r.entry.online = Some(if k.is_object() { Online::Same(k.to_string()) } else { Online::New }) }
}
/// Undo: `r` is how it was, about to take the place of `now`.
pub(super) fn back(origin: Origin, r: &mut Row, now: &Row) -> Result<()> {
    let Some(s) = of_calendar(origin) else { return Ok(()) };
    let (had, has) = (kept(r.raw.as_deref()), kept(now.raw.as_deref()));
    if had.is_none() && has.is_some() && !wished(&r.entry) && matches!(s.way, Way::Calendar { stays: true, .. }) { return Err(Error::Invalid(t!("Microsoft does not take the Teams meeting off an event again. Delete the event to be rid of it.").into())) }
    let off = now.entry.online == Some(Online::Off);
    if had.is_none() && !wished(&r.entry) && (has.is_some() || wished(&now.entry)) { r.entry.online = Some(Online::Off) }
    else if had.is_some() && r.entry.online.is_none() && (has.is_none() || off) { again(r) }
    for t in &mut r.times {
        let Some(n) = now.times.iter().find(|n| n.moved.original_start == t.moved.original_start) else { continue };
        let (e, n) = (&mut t.moved.entry, &n.moved.entry);
        if e.online.is_some() { continue }
        match (theirs(e).is_some(), wished(n) || theirs(n).is_some() && n.online != Some(Online::Off)) { (false, true) => e.online = Some(Online::Off), (true, false) => e.online = Some(Online::New), _ => {} }
    }
    Ok(())
}

/// How the user can join an event, and what can be done about that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Meeting { None, /// The calendar's service is asked for it with the next upload.
    Waiting, /// Made by it. `stays`: it cannot be taken off.
    Made { link: String, stays: bool }, /// Stands in the event.
    Written(String) }

impl Store {
    /// The meeting of one time of an event, which the panel shows and changes.
    pub fn meeting(&self, o: &super::Occurrence) -> Result<Meeting> {
        let r = super::store::load(&self.read(), o.event_id)?;
        let e = r.as_ref().map(|r| r.at(o.original_start));
        if e.as_ref().is_some_and(wished) { return Ok(Meeting::Waiting) }
        if e.as_ref().is_some_and(|e| e.online == Some(Online::Off)) { return Ok(self.way_in(&o.event).map_or(Meeting::None, Meeting::Written)) }
        // Microsoft writes its link into the notes too.
        let k = r.as_ref().and_then(|r| kept(r.raw.as_deref()));
        if let Some(j) = &o.join { if k == Some(true.into()) || e.as_ref().is_some_and(|e| theirs(e).is_some()) {
            // Other calendars bring a link of theirs too, which can only be taken off there.
            let there = self.calendars()?.iter().find(|c| r.as_ref().is_some_and(|r| r.calendar_id == c.id)).is_some_and(|c| c.origin != Origin::Ugot && of_calendar(c.origin).is_none());
            return Ok(Meeting::Made { link: j.clone(), stays: k == Some(true.into()) || there })
        } }
        Ok(self.way_in(&o.event).map_or(Meeting::None, Meeting::Written))
    }
    /// What the service made of the wishes that went up with `p`. `trouble`: why there is no meeting. The event is there all the same.
    pub fn meeting_answered(&self, p: &Push, made: Option<&Found>, trouble: Option<&str>) -> Result<()> {
        self.transact(|c| {
            let Some(mut r) = super::store::load(c, p.id)? else { return Ok(()) };
            let take = |e: &mut Entry, sent: &Entry, made: Option<&Entry>| {
                if sent.online.is_none() || e.online != sent.online { return }
                e.online = None;
                let Some(m) = made else { return };
                e.join = m.join.clone();
                // Microsoft writes how to join into the notes.
                if e.draft.notes == sent.draft.notes { e.draft.notes = m.draft.notes.clone() }
                if e.draft.place == sent.draft.place { e.draft.place = m.draft.place.clone() }
            };
            take(&mut r.entry, &p.entry, made.map(|f| &f.entry));
            for t in &mut r.times { let at = t.moved.original_start; if let Some(s) = p.times.iter().find(|s| s.moved.original_start == at) { take(&mut t.moved.entry, &s.moved.entry, made.and_then(|f| f.times.iter().find(|m| m.original_start == at)).map(|m| &m.entry)) } }
            super::store::put(c, &r).map(|_| ())
        })?;
        self.emit(Event::Changed);
        let title = &p.entry.draft.title;
        if let Some(why) = trouble { self.emit(Event::Alert { tag: format!("calendar-{}", p.id), title: t!("Calendar").into(), text: if p.entry.online == Some(Online::Off) { format!("{title}: {why}") } else { t!("\"{title}\" is in the calendar, but without an online meeting: {why}") } }) }
        Ok(())
    }
}
impl Push { /// Something about a meeting goes up with it.
    pub fn meets(&self) -> bool { self.entry.online.is_some() || self.times.iter().any(|t| t.dirty && t.moved.entry.online.is_some()) } }

// ----------------------------------------------------------------- the user's own links

/// A room that is always the same, at any service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnLink { pub name: String, pub url: String }
const OWN: &str = "meeting_links";
const FIRST: &str = "meeting_first";

/// What was typed or pasted, as an address that may be kept.
pub fn clean(typed: &str) -> Result<String> {
    let t = typed.trim();
    let url = if t.contains("://") { t.to_string() } else { format!("https://{t}") };
    let host = url.strip_prefix("https://").ok_or_else(|| Error::Invalid(t!("The link has to start with https://").into()))?.split(['/', '?', '#']).next().unwrap_or_default();
    if url.len() > 1000 || host.contains(['@', ':', '\\']) || !host.contains('.') || host.starts_with('.') || host.ends_with('.') || url.contains(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '"')) { return Err(Error::Invalid(t!("This is not a link to a meeting").into())) }
    Ok(url)
}
fn host(url: &str) -> &str { url.trim_start_matches("https://").split('/').next().unwrap_or_default() }
/// How a link is called where there is little room.
pub fn called(url: &str) -> String { service(url).map_or_else(|| host(url).to_string(), Into::into) }

/// Into the place, or below the notes where the event takes place somewhere.
pub fn put_in(d: &mut EventDraft, url: &str) {
    if d.place.contains(url) || d.notes.contains(url) { return }
    if d.place.trim().is_empty() { d.place = url.into() } else { d.notes = format!("{}\n\n{url}", d.notes.trim_end()).trim_start().into() }
}
/// Only the link itself and nothing the user wrote around it.
pub fn take_out(d: &mut EventDraft, url: &str) {
    d.place = d.place.replace(url, "").trim().into();
    if d.notes.contains(url) { d.notes = d.notes.lines().filter(|l| l.trim() != url).collect::<Vec<_>>().join("\n").replace(url, "").trim_end().into() }
}

impl Store {
    pub fn own_links(&self) -> Result<Vec<OwnLink>> { Ok(self.setting(OWN)?.unwrap_or_default()) }
    /// Keeps it under a name, once. Gives it as it is kept.
    pub fn keep_own_link(&self, name: &str, typed: &str) -> Result<OwnLink> {
        let url = clean(typed)?;
        let name: String = name.split(char::is_control).collect::<Vec<_>>().join(" ").trim().chars().take(100).collect();
        let l = OwnLink { name: if name.is_empty() { called(&url) } else { name }, url };
        let mut all = self.own_links()?;
        match all.iter_mut().find(|x| x.url == l.url) { Some(x) => *x = l.clone(), None => all.push(l.clone()) }
        self.set_setting(OWN, &all)?;
        Ok(l)
    }
    /// Events that have it already keep it.
    pub fn forget_own_link(&self, url: &str) -> Result<()> { let mut all = self.own_links()?; all.retain(|l| l.url != url); self.set_setting(OWN, &all) }
    /// What stands first when a meeting is added to an event of this calendar: the id of a service, or a link.
    pub fn first_meeting(&self, calendar: i64) -> Result<Option<String>> { Ok(self.setting::<HashMap<i64, String>>(FIRST)?.and_then(|mut m| m.remove(&calendar))) }
    pub fn set_first_meeting(&self, calendar: i64, what: Option<&str>) -> Result<()> {
        let mut m: HashMap<i64, String> = self.setting(FIRST)?.unwrap_or_default();
        match what { Some(w) => m.insert(calendar, w.into()), None => m.remove(&calendar) };
        self.set_setting(FIRST, &m)
    }
    /// The same event once more. It happens once, and is not held in the online meeting of the first one: only a room that the user
    /// keeps under a name is always the same. Whoever was only invited to it does not invite the others.
    /// A private one stays private, and so does one of which nobody has said yet whether it is.
    pub fn copy_of(&self, o: &super::Occurrence) -> Result<EventDraft> {
        let mut d = EventDraft { repeats: String::new(), ..o.event.clone() };
        let row = super::store::load(&self.read(), o.event_id)?;
        if let Some(r) = row { d.private |= r.at(o.original_start).maybe_private(r.raw.as_deref()) }
        if o.answer.is_some() { d.guests.clear() }
        let own = self.own_links()?;
        for part in [d.place.clone(), d.notes.clone()] {
            let mut rest = part;
            while let Some(url) = link([rest.as_str()]) { rest = rest.replace(&url, ""); if !own.iter().any(|l| l.url == url) { take_out(&mut d, &url) } }
        }
        Ok(d)
    }
    /// The way into this event, also by a link of the user's own whose service nobody knows.
    pub fn way_in(&self, d: &EventDraft) -> Option<String> { link([d.place.as_str(), &d.notes]).or_else(|| self.own_links().unwrap_or_default().into_iter().map(|l| l.url).find(|u| d.place.contains(u.as_str()) || d.notes.contains(u.as_str()))) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::{sync, Scope};
    #[test]
    fn a_copy_is_not_held_in_the_meeting_of_the_first() {
        use crate::calendar::{Answer, Guest, Occurrence};
        let s = Store::open_in_memory().unwrap();
        s.keep_own_link("Team", "https://app.slack.com/huddle/T1/C1").unwrap();
        let e = EventDraft { repeats: "FREQ=DAILY".into(), guests: vec![Guest { email: "a@x.example".into(), name: String::new(), answer: Answer::Waiting, organizer: false }], ..Default::default() };
        let of = |place: &str, notes: &str, answer| { let event = EventDraft { place: place.into(), notes: notes.into(), ..e.clone() }; s.copy_of(&Occurrence { event_id: 1, original_start: 0, event, answer, cancelled: false, join: None, pending: false }).unwrap() };
        let d = of("https://meet.jit.si/Ugot-abc", "Bring the plans\n\nhttps://us02web.zoom.us/j/123456", None);
        assert_eq!((d.place.as_str(), d.notes.as_str(), d.repeats.as_str(), d.guests.len()), ("", "Bring the plans", "", 1));
        assert_eq!(s.way_in(&d), None);
        let d = of("https://app.slack.com/huddle/T1/C1", "https://meet.google.com/abc-defg-hij", Some(Answer::Yes));
        assert_eq!((d.place.as_str(), d.notes.as_str(), d.guests.len()), ("https://app.slack.com/huddle/T1/C1", "", 0), "the user's own room stays, and nobody is invited for others");
        assert_eq!(of("Room 2", "https://example.com/agenda", None).notes, "https://example.com/agenda", "other links are no meetings");
    }
    #[test]
    fn a_copy_says_no_more_to_others_than_the_first() {
        use crate::calendar::{known::Field, store::load};
        let (s, c) = world(Origin::Google);
        let id = s.add_event(&plan(c, "FREQ=DAILY")).unwrap();
        let copy = |private, unknown: &[Field], kept: &[Field], raw: Option<&str>| {
            let mut r = load(&s.read(), id).unwrap().unwrap();
            (r.entry.draft.private, r.entry.unknown, r.entry.kept, r.raw) = (private, unknown.to_vec(), kept.to_vec(), raw.map(String::from));
            s.write().execute("UPDATE events SET json = ?, raw = ? WHERE id = ?", rusqlite::params![serde_json::to_string(&r.entry).unwrap(), r.raw, id]).unwrap();
            let all = s.occurrences(T, T + 2 * 86_400_000).unwrap();
            let d = s.copy_of(all.last().unwrap()).unwrap();
            let new = s.add_event(&d).unwrap();
            assert_eq!(load(&s.read(), new).unwrap().unwrap().entry.draft.private, d.private);
            s.remove_event(new, d.start, Scope::All).unwrap();
            d.private
        };
        let there = Some(r#"{"visibility":"private"}"#);
        assert!(!copy(false, &[], &[], None) && copy(true, &[], &[], None));
        assert!(copy(false, &[Field::Private], &[], None), "nobody knows, so it counts as private");
        assert!(copy(false, &[], &[Field::Private], there), "private at the service, and not changed here");
        assert!(!copy(false, &[], &[], there), "the user made it public here, which the service will hear");
    }
    #[test]
    fn links_from_all_over() {
        for (url, name) in [("https://meet.google.com/abc-defg-hij", "Google Meet"), ("https://us02web.zoom.us/j/123?pwd=x", "Zoom"), ("https://teams.live.com/meet/93", "Microsoft Teams"), ("https://acme.webex.com/meet/ana", "Webex"), ("https://app.slack.com/huddle/T1/C1", "Slack"),
            ("https://meeting.tencent.com/dm/abc", "Tencent Meeting"), ("https://vc.larksuite.com/j/1", "Lark"), ("https://telemost.yandex.ru/j/1", "Yandex Telemost"), ("https://acme.ktalk.ru/room", "Kontur Talk"), ("https://call.whatsapp.com/video/x", "WhatsApp"), ("https://Discord.gg/abc", "Discord")] {
            assert_eq!(service(url), Some(name), "{url}");
            assert_eq!(link([format!("Dial in: <{url}>.").as_str()]).as_deref(), Some(url));
        }
        for no in ["http://zoom.us/j/1", "https://zoom.us/", "https://zoom.us/pricing", "https://zoom.us.evil.dev/j/1", "https://evilzoom.us/j/1", "https://zoom.us@evil.dev/j/1", "https://zoom.us:8443/j/1", "https://evil.dev/zoom.us/j/1", "https://evil.dev\\@zoom.us/j/1", "https://discord.com/blog", "https://meet.jit.si/", "javascript:alert(1)", "zoommtg://zoom.us/join?confno=1", "https://vk.com/ana"] { assert_eq!((service(no), link([no])), (None, None), "{no}") }
        // The first that is a call, before a way into a chat.
        assert_eq!(link(["", "Chat https://discord.gg/a then https://zoom.us/j/1 or https://zoom.us/j/2"]).as_deref(), Some("https://zoom.us/j/1"));
    }
    fn world(origin: Origin) -> (Store, i64) {
        let s = Store::open_in_memory().unwrap();
        let k = s.save_calendar_source(&sync::Source { id: 0, origin, account_id: None, title: "x".into(), address: "a".into(), username: String::new(), secret: String::new(), mails: true, checked_at: None, error: None }).unwrap();
        let c = s.found_calendars(k.id, &[sync::Remote { remote_id: "one".into(), name: "One".into(), color: None, writable: true }]).unwrap()[0].id;
        (s, c)
    }
    const T: i64 = 1_800_000_000_000;
    const MEET: &str = "https://meet.google.com/abc-defg-hij";
    fn plan(c: i64, repeats: &str) -> EventDraft { EventDraft { title: "Plan".into(), repeats: repeats.into(), ..super::super::words::blank(c, T, T + 3_600_000, false, &crate::zones::Zone::fixed(0).unwrap()) } }
    /// The service makes what was asked for.
    fn goes_up(s: &Store, c: i64, link: Option<&str>) -> Option<Online> {
        let p = s.calendar_uploads(c).unwrap().remove(0);
        let raw = match link { Some(l) => format!(r#"{{"conferenceData":{{"entryPoints":["{l}"]}}}}"#), None => "{}".into() };
        s.went_up(&p, "r", "e", Some(&raw), false, &[]).unwrap();
        if p.meets() { s.meeting_answered(&p, Some(&Found { entry: Entry { join: link.map(Into::into), online: None, ..p.entry.clone() }, ..p.found() }), None).unwrap() }
        assert!(s.calendar_uploads(c).unwrap().is_empty());
        p.entry.online
    }
    fn first(s: &Store) -> super::super::Occurrence { s.occurrences(T, T + 1).unwrap().remove(0) }
    fn meeting(s: &Store) -> Meeting { s.meeting(&first(s)).unwrap() }

    #[test]
    fn a_meeting_comes_with_the_event_and_goes_with_undo() {
        let (s, c) = world(Origin::Google);
        let made = || Meeting::Made { link: MEET.into(), stays: false };
        let id = s.add_event_online(&plan(c, ""), false, Some(true)).unwrap();
        assert_eq!((meeting(&s), first(&s).join), (Meeting::Waiting, None));
        assert_eq!(goes_up(&s, c, Some(MEET)), Some(Online::New));
        assert_eq!((meeting(&s), first(&s).join.as_deref()), (made(), Some(MEET)));
        // Other changes leave it alone, also those of an app that knows nothing about meetings.
        s.change_event(id, T, Scope::All, &EventDraft { notes: "x".into(), ..plan(c, "") }).unwrap();
        assert_eq!((meeting(&s), goes_up(&s, c, Some(MEET))), (made(), None));
        // Taken off, and back again as the same.
        let u = s.change_event_online(id, T, Scope::All, &plan(c, ""), false, Some(false)).unwrap();
        assert_eq!((meeting(&s), goes_up(&s, c, None)), (Meeting::None, Some(Online::Off)));
        s.undo_event(u).unwrap();
        assert!(matches!(goes_up(&s, c, Some(MEET)), Some(Online::Same(j)) if j.contains(MEET)));
        assert_eq!(meeting(&s), made());
        // Added to an event that had none, and undone before and after it was made.
        s.remove_event(id, T, Scope::All).unwrap();
        s.went_up(&s.calendar_uploads(c).unwrap()[0], "", "", None, false, &[]).unwrap();
        let id = s.add_event(&plan(c, "")).unwrap();
        assert_eq!(goes_up(&s, c, None), None);
        for wait in [true, false] {
            let u = s.change_event_online(id, T, Scope::All, &plan(c, ""), false, Some(true)).unwrap();
            if !wait { goes_up(&s, c, Some(MEET)); }
            s.undo_event(u).unwrap();
            assert_eq!((meeting(&s), goes_up(&s, c, None)), (Meeting::None, Some(Online::Off)));
        }
    }
    #[test]
    fn the_rest_of_a_series_gets_a_meeting_of_its_own() {
        let (s, c) = world(Origin::Google);
        let id = s.add_event_online(&plan(c, "FREQ=DAILY"), false, Some(true)).unwrap();
        goes_up(&s, c, Some(MEET));
        let day = 86_400_000;
        s.change_event(id, T + day, Scope::Following, &EventDraft { start: T + day, end: T + day + 60_000, ..plan(c, "FREQ=DAILY") }).unwrap();
        let up = s.calendar_uploads(c).unwrap();
        assert_eq!(up.iter().map(|p| (p.entry.online.clone(), p.entry.join.as_deref())).collect::<Vec<_>>(), [(None, Some(MEET)), (Some(Online::New), None)]);
        // In a calendar that makes none the link stays what it was.
        let home = s.calendars().unwrap()[0].id;
        s.change_event(id, T, Scope::All, &plan(home, "FREQ=DAILY;COUNT=1")).unwrap();
        assert_eq!((first(&s).join.as_deref(), s.meeting(&first(&s)).unwrap()), (Some(MEET), Meeting::Made { link: MEET.into(), stays: false }));
        // Nor is one asked for there.
        s.add_event_online(&EventDraft { start: T + 5000, end: T + 6000, ..plan(home, "") }, false, Some(true)).unwrap();
        assert!(s.occurrences(T + 5000, T + 5001).unwrap().iter().all(|o| s.meeting(o).unwrap() != Meeting::Waiting));
    }
    #[test]
    fn microsoft_keeps_what_it_made() {
        let (s, c) = world(Origin::Microsoft);
        let id = s.add_event(&plan(c, "")).unwrap();
        goes_up(&s, c, None);
        let u = s.change_event_online(id, T, Scope::All, &plan(c, ""), false, Some(true)).unwrap();
        let p = s.calendar_uploads(c).unwrap().remove(0);
        s.went_up(&p, "r", "f", Some(r#"{"isOnlineMeeting":true}"#), false, &[]).unwrap();
        let link = "https://teams.microsoft.com/l/meetup-join/1";
        let mut e = Entry { join: Some(link.into()), online: None, ..p.entry.clone() };
        e.draft.notes = format!("Join: {link}");
        s.meeting_answered(&p, Some(&Found { entry: e, ..p.found() }), None).unwrap();
        assert_eq!((meeting(&s), first(&s).event.notes), (Meeting::Made { link: link.into(), stays: true }, format!("Join: {link}")));
        assert!(s.undo_event(u).unwrap_err().to_string().contains("Teams") && s.calendar_uploads(c).unwrap().is_empty());
    }
    #[test]
    fn own_links() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(s.keep_own_link("", " zoom.us/my/ana ").unwrap(), OwnLink { name: "Zoom".into(), url: "https://zoom.us/my/ana".into() });
        s.keep_own_link("My\nroom", "https://zoom.us/my/ana").unwrap();
        let own = s.keep_own_link("", "https://talk.studio.example/r/1").unwrap();
        assert_eq!(s.own_links().unwrap().iter().map(|l| l.name.clone()).collect::<Vec<_>>(), ["My room", "talk.studio.example"]);
        for no in ["", "http://zoom.us/my/a", "file:///etc", "ana", "https://a b.c/", "https://me@zoom.us/j/1", "https://localhost/x", "javascript://a.b/"] { assert!(clean(no).is_err(), "{no}") }
        s.set_first_meeting(1, Some("jitsi")).unwrap();
        assert_eq!((s.first_meeting(1).unwrap().as_deref(), s.first_meeting(2).unwrap()), (Some("jitsi"), None));

        let mut d = super::super::words::blank(1, 0, 1, false, &crate::zones::Zone::fixed(0).unwrap());
        put_in(&mut d, &own.url); put_in(&mut d, &own.url);
        assert_eq!((d.place.as_str(), d.notes.as_str(), s.way_in(&d)), (own.url.as_str(), "", Some(own.url.clone())));
        take_out(&mut d, &own.url);
        (d.place, d.notes) = ("Room 2".into(), "Bring the plan".into());
        put_in(&mut d, &own.url);
        assert_eq!((d.place.as_str(), d.notes.as_str()), ("Room 2", "Bring the plan\n\nhttps://talk.studio.example/r/1"));
        take_out(&mut d, &own.url);
        assert_eq!((d.place.as_str(), d.notes.as_str(), s.way_in(&d)), ("Room 2", "Bring the plan", None));
        let room = || if let Way::Link(f) = by_id("jitsi").unwrap().way { f().unwrap() } else { panic!() };
        assert!(room() != room() && known(&room()).is_some());
        s.forget_own_link(&own.url).unwrap();
        assert_eq!(s.own_links().unwrap().len(), 1);
    }
}
