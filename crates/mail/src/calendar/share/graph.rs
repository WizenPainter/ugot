//! Microsoft: calendarPermission (https://learn.microsoft.com/en-us/graph/api/resources/calendarpermission). Calendars.ReadWrite, which
//! Ugot has for the calendars anyway, is enough, for personal accounts too.
//!
//! The documentation does not say whether Graph sends the person an invitation; people report that it does.

use super::{Joined, Link, Mails, Person, Right, Shareable, Sharing, To, Who};
use crate::{calendar::graph::{reason, Graph}, Result};
use serde_json::{json, Value};

pub struct Shares { pub graph: Graph, pub id: String, pub me: String }

fn name(r: Right) -> &'static str { match r { Right::Busy => "freeBusyRead", Right::Titles => "limitedRead", Right::Change => "write", _ => "read" } }
fn role(s: &str) -> Right { match s { "freeBusyRead" => Right::Busy, "limitedRead" => Right::Titles, "read" => Right::See, "write" => Right::Change, "none" => Right::None, _ => Right::Other } }
fn text(v: &Value) -> String { v.as_str().unwrap_or_default().into() }
fn domain(m: &str) -> &str { m.rsplit_once('@').map_or("", |m| m.1) }

impl Shares {
    async fn tell(&self, method: &str, rule: Option<&str>, body: Option<Value>) -> Result<()> {
        let path: Vec<&str> = ["calendars", &self.id, "calendarPermissions"].into_iter().chain(rule).collect();
        let a = self.graph.ask(method, &self.graph.at(&path, &[]), body).await?;
        if a.status.is_success() || method == "DELETE" && a.status.as_u16() == 404 { Ok(()) } else { Err(a.failed(&reason(&a))) }
    }
}
impl super::Shares for Shares {
    async fn look(&self) -> Result<Shareable> {
        let a = self.graph.ask("GET", &self.graph.at(&["calendars", &self.id], &[("$select", "id,canShare,owner")]), None).await?;
        if !a.status.is_success() { return Err(a.failed(&reason(&a))) }
        if a.json()?["canShare"] != true { return Ok(super::not_yours()) }
        let mut people = vec![];
        for p in self.graph.pages(self.graph.at(&["calendars", &self.id, "calendarPermissions"], &[])).await? {
            let email = text(&p["emailAddress"]["address"]).to_lowercase();
            let (r, all) = (role(p["role"].as_str().unwrap_or_default()), p["allowedRoles"].as_array().cloned().unwrap_or_default());
            let everybody = email.is_empty();
            let mut roles: Vec<Right> = all.iter().filter_map(|a| Some(role(a.as_str()?))).filter(|r| !matches!(r, Right::Other | Right::None)).collect();
            // Another role would end what a delegate does for the user.
            if r == Right::Other { roles.clear() }
            let removable = p["isRemovable"] == true || everybody && r != Right::None && all.iter().any(|a| a == "none");
            people.push(Person { id: text(&p["id"]), etag: if p["isRemovable"] == true { String::new() } else { "none".into() }, name: Some(text(&p["emailAddress"]["name"])).filter(|n| !n.eq_ignore_ascii_case(&email)).unwrap_or_default(), email, who: if everybody { Who::Organization } else { Who::Person }, role: r, roles, removable, joined: Joined::Unknown });
        }
        let page = if ["outlook.", "hotmail.", "live.", "msn."].iter().any(|d| domain(&self.me).starts_with(d)) { "https://outlook.live.com/calendar/" } else { "https://outlook.office.com/calendar/" };
        // Those outside of the company may not write. Microsoft says it when it comes to that.
        Ok(Shareable::Here(Sharing { people, roles: vec![Right::Busy, Right::Titles, Right::See, Right::Change], mails: Mails::Maybe, mails_off: Mails::Maybe, link: None, page: page.into() }))
    }
    async fn add(&self, to: &To, role: Right, _: bool) -> Result<()> {
        self.tell("POST", None, Some(json!({ "emailAddress": { "name": to.email, "address": to.email }, "isInsideOrganization": domain(&to.email).eq_ignore_ascii_case(domain(&self.me)), "isRemovable": true, "role": name(role) }))).await
    }
    async fn change(&self, p: &Person, role: Right, _: bool) -> Result<()> { self.tell("PATCH", Some(&p.id), Some(json!({ "role": name(role) }))).await }
    async fn end(&self, p: &Person) -> Result<()> {
        // The company as a whole cannot be deleted, only set to nothing.
        if p.etag == "none" { self.tell("PATCH", Some(&p.id), Some(json!({ "role": "none" }))).await } else { self.tell("DELETE", Some(&p.id), None).await }
    }
    async fn link(&self, _: &Link, _: Option<Right>) -> Result<()> { Err(super::clash()) }
}
