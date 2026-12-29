//! CalDAV has no sharing of its own. Two extensions are in use, and the DAV header of a server names the one it has:
//! `oc-resource-sharing` of Nextcloud and ownCloud, with `oc-calendar-publishing` for a secret address, and Apple's
//! `calendarserver-sharing` (https://github.com/apple/ccs-calendarserver/blob/master/doc/Extensions/caldav-sharing.txt), which SabreDAV has too.
//! iCloud and Fastmail let nobody share from outside their own pages.

use super::{Joined, Link, Mails, Offer, Offers, Person, Right, Shareable, Sharing, To, Who};
use crate::{calendar::caldav::{multi, unreadable, xml, CalDav, NS, XML}, one_line, Error, Result};
use ugot_core::actions::valid_email;
use url::Url;

pub const ICLOUD: &str = "https://www.icloud.com/calendar/";
/// Providers whose servers do not do it, known without asking them.
pub fn elsewhere(address: &str) -> Option<Shareable> {
    let u = Url::parse(address).ok()?;
    let at = |d: &str| u.host_str().is_some_and(|h| h == d || h.strip_suffix(d).is_some_and(|r| r.ends_with('.')));
    let (name, page) = if at("icloud.com") { ("iCloud", ICLOUD) } else if at("fastmail.com") { ("Fastmail", "https://app.fastmail.com/settings/calendars") } else { return None };
    Some(Shareable::Elsewhere { why: t!("{name} lets no app share its calendars. Do it in the settings of {name}."), page: page.into() })
}

pub struct Dav { dav: CalDav, url: Url }

const ROLES: [Right; 2] = [Right::See, Right::Change];
type Node<'a, 'b> = roxmltree::Node<'a, 'b>;
fn child<'a, 'b>(n: Node<'a, 'b>, name: &str) -> Option<Node<'a, 'b>> { n.children().find(|c| c.tag_name().name() == name) }
fn text(n: Node, name: &str) -> String { child(n, name).map(|c| c.descendants().filter_map(|t| t.is_text().then(|| t.text()).flatten()).collect::<String>().trim().to_string()).unwrap_or_default() }
fn mail_of(href: &str) -> Option<String> { let m = href.get(..7).filter(|p| p.eq_ignore_ascii_case("mailto:")).map(|_| &href[7..])?; Some(m.to_lowercase()).filter(|m| valid_email(m)) }
fn access(n: Node) -> Right { child(n, "access").map_or(Right::Other, |a| if child(a, "read-write").is_some() { Right::Change } else if child(a, "read").is_some() { Right::See } else { Right::Other }) }
fn joined(n: Node) -> Joined { if child(n, "invite-accepted").is_some() { Joined::Yes } else if child(n, "invite-noresponse").is_some() { Joined::Waiting } else if child(n, "invite-declined").is_some() || child(n, "invite-invalid").is_some() { Joined::No } else { Joined::Unknown } }
/// Everybody in an `invite` property, whichever of the two wrote it.
fn invited(body: &str) -> Result<Vec<Person>> {
    let doc = roxmltree::Document::parse(body).map_err(|_| unreadable())?;
    let mut out: Vec<Person> = vec![];
    for u in doc.descendants().filter(|n| n.tag_name().name() == "invite").flat_map(|n| n.children().filter(|c| c.tag_name().name() == "user")) {
        let href = text(u, "href");
        if href.is_empty() || out.iter().any(|p| p.id == href) { continue }
        let email = mail_of(&href).unwrap_or_default();
        let last = href.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
        let name = Some(one_line(&text(u, "common-name"), 200)).filter(|n| !n.is_empty() && *n != href && !n.eq_ignore_ascii_case(&email)).unwrap_or_else(|| if email.is_empty() { one_line(last, 200) } else { String::new() });
        let group = ["/groups/", "/circles/"].iter().any(|g| href.contains(g));
        out.push(Person { id: href, etag: String::new(), email, name, who: if group { Who::Group } else { Who::Person }, role: access(u), roles: ROLES.to_vec(), removable: true, joined: joined(u) });
    }
    Ok(out)
}

/// The server knows this property and would not say it: another reason than that there is none.
fn withheld(body: &str, name: &str) -> bool {
    let Ok(doc) = roxmltree::Document::parse(body) else { return true };
    doc.descendants().filter(|n| n.tag_name().name() == "propstat").filter(|p| child(*p, "prop").is_some_and(|p| child(p, name).is_some())).any(|p| { let s = text(p, "status"); !s.is_empty() && ![" 200", " 404"].iter().any(|c| s.contains(c)) })
}
/// The same address with https, where it is the server that the user signed in to. Nothing else may be made of an address.
fn safer(u: &Url, own: &Url) -> Option<Url> {
    if u.scheme() != "http" || own.scheme() != "https" || u.host_str() != own.host_str() { return None }
    let mut s = u.clone();
    s.set_scheme("https").ok()?;
    s.set_port(own.port()).ok()?;
    Some(s)
}

impl Dav {
    /// The address that the server gives to everybody, as it can be passed on, or why it cannot.
    async fn public(&self, said: &str) -> std::result::Result<String, String> {
        let form = |u: &Url| format!("{}/?export", u.as_str().trim_end_matches('/'));
        let u = self.url.join(said).map_err(|_| -> String { t!("The server gives an address that Ugot cannot read.").into() })?;
        if crate::jmap::is_safe(&u) { return Ok(form(&u)) }
        // Only if it really answers there. Whoever has the address gets in without a name, so none is sent.
        if let Some(s) = safer(&u, &self.dav.first).and_then(|s| Url::parse(&form(&s)).ok()) {
            if self.dav.open(&s).await.is_ok_and(|a| a.status.is_success() && a.body.trim_start().starts_with("BEGIN:VCALENDAR")) { return Ok(s.into()) }
        }
        Err(t!("The server gives an address without https://, where others on the way could read along. So it is not shown here.").into())
    }
    pub fn new(dav: CalDav, calendar: &str) -> Result<Self> { let url = dav.near(&dav.first, calendar)?; Ok(Self { dav, url }) }
    /// What the server says it can do with this calendar.
    async fn can(&self) -> Result<Vec<String>> {
        let o = self.dav.ask("OPTIONS", &self.url, &[], None).await?;
        Ok(o.heads.get_all("dav").iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')).map(|v| v.trim().to_lowercase()).collect())
    }
    async fn nextcloud(&self) -> Result<bool> { Ok(self.can().await?.iter().any(|c| c == "oc-resource-sharing")) }
    async fn post(&self, body: String) -> Result<()> {
        let a = self.dav.ask("POST", &self.url, &[XML], Some(format!(r#"<?xml version="1.0" encoding="utf-8"?>{body}"#))).await?;
        if a.status.is_success() { Ok(()) } else { Err(a.failed("")) }
    }
    async fn set(&self, href: &str, role: Option<Right>) -> Result<()> {
        let p = if self.nextcloud().await? { "o" } else { "s" };
        let href = xml(href);
        self.post(match role {
            Some(r) => format!("<{p}:share {NS}><{p}:set><d:href>{href}</d:href><{p}:{}/></{p}:set></{p}:share>", if r == Right::Change { "read-write" } else { "read" }),
            None => format!("<{p}:share {NS}><{p}:remove><d:href>{href}</d:href></{p}:remove></{p}:share>"),
        }).await
    }
}
impl super::Shares for Dav {
    async fn look(&self) -> Result<Shareable> {
        let can = self.can().await?;
        let has = |n: &str| can.iter().any(|c| c == n);
        let nextcloud = has("oc-resource-sharing");
        if !nextcloud && !has("calendarserver-sharing") { return Ok(Shareable::No { why: t!("This calendar server lets no app share its calendars. Perhaps its own web page does.").into() }) }
        let ask = ["d:resourcetype", "d:current-user-privilege-set", "s:allowed-sharing-modes", "s:publish-url", if nextcloud { "o:invite" } else { "s:invite" }];
        let a = self.dav.ask("PROPFIND", &self.url, &[("depth", "0"), XML], Some(crate::calendar::caldav::props(&ask))).await?;
        if !a.status.is_success() { return Err(a.failed("")) }
        let all = multi(&a.body)?.0;
        let f = all.first().ok_or_else(unreadable)?;
        let rights = "current-user-privilege-set";
        let barred = f.props.contains_key(rights) && !["all", "write-acl", "share"].iter().any(|r| f.names(rights, r));
        if f.names("resourcetype", "shared") || barred { return Ok(super::not_yours()) }
        if !nextcloud && f.props.contains_key("allowed-sharing-modes") && !f.names("allowed-sharing-modes", "can-be-shared") { return Ok(Shareable::No { why: t!("The server does not let this calendar be shared").into() }) }
        if withheld(&a.body, "invite") { return Err(Error::Server(t!("The server does not say who has access to this calendar.").into())) }
        let said = f.props.get("publish-url").and_then(|p| p.hrefs.first().cloned()).or_else(|| f.text("publish-url").map(String::from)).filter(|h| !h.is_empty());
        let none = Link { role: None, address: String::new(), why: String::new(), sure: true, roles: if has("oc-calendar-publishing") { vec![Right::See] } else { vec![] }, public: false };
        // It is there whether Ugot can show its address or not.
        let link = match said {
            Some(u) => { let (address, why) = match self.public(&u).await { Ok(a) => (a, String::new()), Err(why) => (String::new(), why) }; Some(Link { role: Some(Right::See), address, why, ..none }) }
            None if withheld(&a.body, "publish-url") => Some(Link { why: super::untold(), sure: false, ..none }),
            None => has("oc-calendar-publishing").then_some(none),
        };
        // Nextcloud tells people as they set it there, and Ugot cannot see how.
        Ok(Shareable::Here(Sharing { people: invited(&a.body)?, roles: ROLES.to_vec(), mails: Mails::Maybe, mails_off: Mails::Maybe, link, page: if nextcloud { self.page() } else { String::new() } }))
    }
    async fn find(&self, email: &str, now: &Sharing) -> Result<To> {
        if self.dav.me.iter().any(|m| m == email) { return Err(Error::Invalid(t!("That is your own address").into())) }
        if !self.nextcloud().await? {
            // The person may be among them, and would get another role without anybody having asked for that.
            if let Some(p) = now.people.iter().find(|p| p.email.is_empty()) { return Err(Error::Invalid(t!("The server does not say under which address {} has access, so Ugot cannot tell whether this is somebody else. Share it on the page of the server.", p.name))) }
            return Ok(To { id: String::new(), email: email.into() })
        }
        // It drops in silence whom it does not know, and has its own names for the others.
        let ask = |p: &str| format!("<d:property-search><d:prop><{p}/></d:prop><d:match>{}</d:match></d:property-search>", xml(email));
        let body = format!(r#"<?xml version="1.0" encoding="utf-8"?><d:principal-property-search {NS} test="anyof">{}{}<d:prop><d:displayname/><c:calendar-user-address-set/><b:email-address/></d:prop><d:apply-to-principal-collection-set/></d:principal-property-search>"#, ask("b:email-address"), ask("c:calendar-user-address-set"));
        let me = self.dav.names.last().unwrap_or(&self.dav.first);
        let mut found: Vec<String> = self.dav.fine("REPORT", me, &[("depth", "0"), XML], body).await?.0.into_iter()
            .filter(|f| f.text("email-address").is_some_and(|m| m.eq_ignore_ascii_case(email)) || f.props.get("calendar-user-address-set").is_some_and(|p| p.hrefs.iter().any(|h| mail_of(h).as_deref() == Some(email))))
            .filter_map(|f| { let at = f.href.find("principals/users/")?; Some(format!("principal:{}", f.href[at..].trim_end_matches('/'))) }).collect();
        found.sort(); found.dedup();
        match &found[..] { [one] => Ok(To { id: one.clone(), email: email.into() }), _ => Err(Error::Invalid(t!("The server knows nobody with the address {email}. Only people with an account there can get in; for others there is the secret address."))) }
    }
    async fn add(&self, to: &To, role: Right, _: bool) -> Result<()> { let href = if to.id.is_empty() { format!("mailto:{}", to.email) } else { to.id.clone() }; self.set(&href, Some(role)).await }
    async fn change(&self, p: &Person, role: Right, _: bool) -> Result<()> { self.set(&p.id, Some(role)).await }
    async fn end(&self, p: &Person) -> Result<()> { self.set(&p.id, None).await }
    async fn link(&self, _: &Link, role: Option<Right>) -> Result<()> { let w = if role.is_some() { "publish" } else { "unpublish" }; self.post(format!("<s:{w}-calendar {NS}/>")).await }
}
impl Dav {
    /// Nextcloud has its calendar app beside the address for apps.
    fn page(&self) -> String { let u = self.url.as_str(); u.find("/remote.php/").map(|i| format!("{}/apps/calendar", &u[..i])).filter(|u| u.starts_with("https://")).unwrap_or_default() }
}

// ----------------------------------------------------------------- what others offer

fn offer(body: &str, id: &str) -> Option<Offer> {
    let doc = roxmltree::Document::parse(body).ok()?;
    let n = doc.descendants().find(|n| n.tag_name().name() == "invite-notification")?;
    if joined(n) != Joined::Waiting { return None }
    let by = child(n, "organizer")?;
    let href = text(by, "href");
    let from = [text(by, "common-name"), format!("{} {}", text(by, "first-name"), text(by, "last-name")).trim().into(), mail_of(&href).unwrap_or(href)].into_iter().find(|s: &String| !s.is_empty())?;
    let host = child(n, "hosturl").map(|h| text(h, "href")).filter(|h| !h.is_empty())?;
    Some(Offer { id: id.into(), uid: text(n, "uid"), host, me: text(n, "href"), from: one_line(&from, 200), title: one_line(&text(n, "summary"), 200), role: access(n) }).filter(|o| !o.uid.is_empty())
}
pub async fn offers(d: &CalDav) -> Result<Offers> {
    let how = t!("Many servers add a calendar that is shared with you by themselves. It is here after the next look.").into();
    let me = d.names.last().unwrap_or(&d.first);
    let to = d.find(me, "0", &["s:notification-URL"]).await?.iter().find_map(|f| f.props.get("notification-URL")?.hrefs.first().cloned());
    let Some(to) = to else { return Ok(Offers { list: vec![], how }) };
    let at = d.near(me, &to)?;
    let mut list = vec![];
    for f in d.find(&at, "1", &["d:resourcetype", "s:notificationtype"]).await?.iter().filter(|f| !f.names("resourcetype", "collection")).take(200) {
        if f.props.contains_key("notificationtype") && !f.names("notificationtype", "invite-notification") { continue }
        let Ok(url) = d.near(&at, &f.href) else { continue };
        let a = d.ask("GET", &url, &[], None).await?;
        if a.status.is_success() { list.extend(offer(&a.body, url.as_str())) }
    }
    Ok(Offers { list, how })
}
pub async fn answer(d: &CalDav, o: &Offer, yes: bool) -> Result<()> {
    // Still open, and still the same?
    let a = d.ask("GET", &d.near(&d.first, &o.id)?, &[], None).await?;
    if !a.status.is_success() || offer(&a.body, &o.id).as_ref() != Some(o) { return Err(Error::Invalid(t!("This offer has changed or is gone. Look again.").into())) }
    let body = format!(r#"<?xml version="1.0" encoding="utf-8"?><s:invite-reply {NS}><d:href>{}</d:href><s:invite-{}/><s:hosturl><d:href>{}</d:href></s:hosturl><s:in-reply-to>{}</s:in-reply-to><s:summary>{}</s:summary></s:invite-reply>"#, xml(&o.me), if yes { "accepted" } else { "declined" }, xml(&o.host), xml(&o.uid), xml(&o.title));
    let a = d.ask("POST", &d.home[0], &[XML], Some(body)).await?;
    if a.status.is_success() { Ok(()) } else { Err(a.failed("")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_users_own_server_is_asked_with_https() {
        let u = |s: &str| Url::parse(s).unwrap();
        for (there, own, to) in [("http://cloud.example.org/p/x", "https://cloud.example.org/dav/", Some("https://cloud.example.org/p/x")), ("http://cloud.example.org:8080/p/x", "https://cloud.example.org:8443/dav/", Some("https://cloud.example.org:8443/p/x")),
            ("http://other.example.org/p/x", "https://cloud.example.org/", None), ("http://cloud.example.org.evil.dev/x", "https://cloud.example.org/", None), ("http://cloud.example.org/x", "http://cloud.example.org/", None), ("ftp://cloud.example.org/x", "https://cloud.example.org/", None)] { assert_eq!(safer(&u(there), &u(own)).map(String::from).as_deref(), to, "{there}") }
    }
}
