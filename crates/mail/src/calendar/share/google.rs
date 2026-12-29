//! Google: rules of an access control list (https://developers.google.com/workspace/calendar/api/v3/reference/acl). It takes the scope
//! `calendar.acls`, which counts for calendars that the user owns.

use super::{clash, Joined, Link, Mails, Person, Right, Shareable, Sharing, To, Who, SETTINGS};
use crate::{calendar::{google::{reason, Google}, Answer}, Error, Result};
use serde_json::{json, Value};

/// `more`: with the token for sharing, once the user gave that permission.
pub struct Shares { pub list: Google, pub more: Option<Google>, pub id: String, pub me: String }

const ROLES: [Right; 3] = [Right::Busy, Right::See, Right::Change];
/// The narrower of the two that may write: `writer` would also show private events.
fn name(r: Right) -> &'static str { match r { Right::Busy | Right::Titles => "freeBusyReader", Right::Change => "writerWithoutPrivateAccess", _ => "reader" } }
fn role(s: &str) -> Right { match s { "freeBusyReader" => Right::Busy, "reader" => Right::See, "writer" | "writerWithoutPrivateAccess" => Right::Change, "owner" => Right::Manage, _ => Right::Other } }
fn text(v: &Value) -> String { v.as_str().unwrap_or_default().into() }

impl Shares {
    fn google(&self) -> Result<&Google> { self.more.as_ref().ok_or_else(clash) }
    async fn tell(&self, method: &str, rule: Option<&str>, etag: &str, mail: bool, body: Option<Value>) -> Result<()> {
        let g = self.google()?;
        let path: Vec<&str> = ["calendars", &self.id, "acl"].into_iter().chain(rule).collect();
        // Without a word Google mails.
        let q = [("sendNotifications", if mail { "true" } else { "false" })];
        let a: Answer = g.ask(method, &g.at(&path, if method == "DELETE" { &[] } else { &q }), etag, body).await?;
        match a.status.as_u16() { 412 => Err(clash()), 404 | 410 if method == "DELETE" => Ok(()), _ if a.status.is_success() => Ok(()), _ => Err(a.failed(&reason(&a).1)) }
    }
}
impl super::Shares for Shares {
    async fn look(&self) -> Result<Shareable> {
        // This much can be seen without the permission, so nobody is asked for it in vain.
        let c = self.list.get(&self.list.at(&["users", "me", "calendarList", &self.id], &[])).await?;
        if c["accessRole"] != "owner" { return Ok(super::not_yours()) }
        let Some(g) = &self.more else { return Ok(Shareable::Ask { why: why() }) };
        let (mut people, mut page) = (vec![], String::new());
        let mut link = Link { role: None, address: String::new(), why: String::new(), sure: true, roles: vec![Right::Busy, Right::See], public: true };
        for _ in 0..50 {
            let mut q = vec![("maxResults", "250")];
            if !page.is_empty() { q.push(("pageToken", &page)) }
            let v = g.get(&g.at(&["calendars", &self.id, "acl"], &q)).await?;
            // At least the user is in it.
            let Some(items) = v["items"].as_array() else { return Err(Error::Server(t!("the calendar server gave an unreadable answer").into())) };
            for r in items.iter().filter(|r| r["role"] != "none") {
                let (kind, value, role) = (text(&r["scope"]["type"]), text(&r["scope"]["value"]), role(r["role"].as_str().unwrap_or_default()));
                if kind == "default" {
                    let mut u = url::Url::parse("https://calendar.google.com/").map_err(|e| Error::Invalid(e.to_string()))?;
                    if let Ok(mut p) = u.path_segments_mut() { p.clear().extend(["calendar", "ical", &self.id, "public", "basic.ics"]); }
                    (link.role, link.address) = (Some(role), u.into());
                    continue
                }
                // A calendar that is not the first one owns itself.
                if value == self.id && value.ends_with("@group.calendar.google.com") { continue }
                let mine = crate::oauth::same_google(&value, &self.me);
                let who = match kind.as_str() { "domain" => Who::Organization, "group" => Who::Group, _ => Who::Person };
                let (email, name) = if who == Who::Organization { (String::new(), value) } else { (value, String::new()) };
                people.push(Person { id: text(&r["id"]), etag: text(&r["etag"]), email, name, who, role, roles: if mine || role == Right::Manage { vec![] } else { ROLES.to_vec() }, removable: !mine, joined: Joined::Unknown });
            }
            page = text(&v["nextPageToken"]);
            if page.is_empty() { break }
        }
        if !page.is_empty() { return Err(Error::Server(t!("the calendar server sent more than Ugot accepts").into())) }
        Ok(Shareable::Here(Sharing { people, roles: ROLES.to_vec(), mails: Mails::Choice, mails_off: Mails::Never, link: Some(link), page: SETTINGS.into() }))
    }
    async fn add(&self, to: &To, role: Right, mail: bool) -> Result<()> { self.tell("POST", None, "", mail, Some(json!({ "role": name(role), "scope": { "type": "user", "value": to.email } }))).await }
    async fn change(&self, p: &Person, role: Right, mail: bool) -> Result<()> { self.tell("PATCH", Some(&p.id), &p.etag, mail, Some(json!({ "role": name(role) }))).await }
    async fn end(&self, p: &Person) -> Result<()> { self.tell("DELETE", Some(&p.id), &p.etag, false, None).await }
    async fn link(&self, now: &Link, role: Option<Right>) -> Result<()> {
        match (role, now.role) {
            (None, _) => self.tell("DELETE", Some("default"), "", false, None).await,
            (Some(r), None) => self.tell("POST", None, "", false, Some(json!({ "role": name(r), "scope": { "type": "default" } }))).await,
            (Some(r), Some(_)) => self.tell("PATCH", Some("default"), "", false, Some(json!({ "role": name(r) }))).await,
        }
    }
}
pub(super) fn why() -> String { t!("To share calendars, Google wants you to give Ugot one more permission: to see and change who has access to the calendars you own.").into() }
