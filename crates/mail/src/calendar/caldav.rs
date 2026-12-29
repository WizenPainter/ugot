//! CalDAV (RFC 4791, 6578, 6638, 6764): iCloud, Fastmail, Nextcloud and many others.

use super::{Answer, Auth, Calendars, Down, There, Up, Web};
use crate::{discover::{may_follow, server_name, Net}, jmap::is_safe, Error, Result};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use ugot_core::{calendar::{ics::{self, Line, Part}, sync::{alike, Item, Push, Remote, What}, zones, Found, Moved}, Account, AuthKind};
use url::Url;

/// A calendar server that was found, before anybody signed in there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarServer { pub url: String, /// Where the password would go.
    pub host: String, /// Who runs it, when that is known: "iCloud".
    pub name: String, /// The page that says how to get a password for it. May be empty.
    pub help: String }

/// The mail server, the calendar server of the same company, and the end of the names of its other machines.
const OWN: &[(&str, &str, &str)] = &[
    ("imap.mail.me.com", "https://caldav.icloud.com/", ".icloud.com"),
    ("imap.fastmail.com", "https://caldav.fastmail.com/", ".fastmail.com"),
    ("imap.mailbox.org", "https://dav.mailbox.org/", ".mailbox.org"),
    ("posteo.de", "https://posteo.de:8443/", ""),
    ("imap.gmx.com", "https://caldav.gmx.com/", ".gmx.com"),
];

fn server(url: &Url, name: &str, help: &str) -> CalendarServer { CalendarServer { url: url.to_string(), host: url.host_str().unwrap_or_default().into(), name: name.into(), help: help.into() } }
fn known(imap: &str) -> Option<CalendarServer> {
    let h = crate::hosts::by_server(imap)?;
    let (_, url, _) = OWN.iter().find(|o| o.0 == h.incoming.0)?;
    Some(server(&Url::parse(url).ok()?, h.name, h.help))
}
/// For an account that signs in with a password. An address alone proves nothing, so its mail server has to be the provider's.
pub fn own_server(a: &Account) -> Option<CalendarServer> { if a.auth == AuthKind::Password { known(&a.settings.incoming.host) } else { None } }
/// Whether this address may see the password for `first`: the same server, or another of the same company.
fn same_hands(first: &Url, to: &Url) -> bool {
    let company = |u: &str, end: &str| !end.is_empty() && Url::parse(u).is_ok_and(|u| u.origin() == first.origin()) && to.host_str().is_some_and(|h| h.ends_with(end));
    first.origin() == to.origin() || to.scheme() == "https" && to.port().is_none() && OWN.iter().any(|(_, u, end)| company(u, end))
}

pub async fn find(typed: &str, net: &impl Net) -> Result<CalendarServer> {
    let typed = typed.trim();
    let nowhere = || Error::Invalid(t!("No calendar server was found there. The help pages of your provider say what its CalDAV address is.").into());
    let mut starts: Vec<Url> = vec![];
    if let Some((_, domain)) = typed.rsplit_once('@').filter(|_| !typed.contains("://")) {
        let domain = domain.to_lowercase();
        if let Some(s) = crate::hosts::by_domain(&domain).and_then(|h| known(h.incoming.0)) { return Ok(s) }
        if server_name(&domain).is_none() { return Err(nowhere()) }
        for (h, p) in net.srv(&format!("_caldavs._tcp.{domain}")).await.into_iter().filter(|(h, _)| h != ".").take(2) { starts.extend(Url::parse(&format!("https://{h}:{p}/.well-known/caldav"))) }
        starts.extend(Url::parse(&format!("https://{domain}/.well-known/caldav")));
    } else {
        let full = if typed.contains("://") { typed.to_string() } else { format!("https://{typed}") };
        let url = Url::parse(&full).ok().filter(|u| is_safe(u) && u.host_str().is_some() && u.username().is_empty()).ok_or_else(nowhere)?;
        if url.path() == "/" { starts.push(url.join("/.well-known/caldav").map_err(|_| nowhere())?) }
        starts.push(url);
    }
    let mut why = None;
    for s in starts { match locate(&s).await { Ok(Some(u)) => return Ok(server(&u, "", "")), Ok(None) => {} Err(e) => why = Some(e) } }
    Err(match why { Some(e @ Error::Certificate(_)) => e, _ => nowhere() })
}
/// Where it really is, asked without a password. What wants one, or answers like CalDAV, is a calendar server.
async fn locate(first: &Url) -> Result<Option<Url>> {
    let mut url = first.clone();
    for hop in 1..=5 {
        let a = Web::new(url.host_str().unwrap_or_default())?.ask("PROPFIND", &url, &Auth::None, &[("depth", "0"), XML], Some(props(&["d:current-user-principal"]))).await?;
        if a.status.is_redirection() {
            let to = url.join(a.head("location")).ok().filter(is_safe);
            let Some(to) = to.filter(|t| t.origin() == url.origin() || may_follow(hop, t)) else { return Ok(None) };
            url = to;
            continue
        }
        return Ok(matches!(a.status.as_u16(), 401 | 207).then_some(url))
    }
    Ok(None)
}

pub(super) const XML: (&str, &str) = ("content-type", "application/xml; charset=utf-8");
const ICS: (&str, &str) = ("content-type", "text/calendar; charset=utf-8");
pub(super) const NS: &str = r#"xmlns:o="http://owncloud.org/ns" xmlns:b="http://sabredav.org/ns" xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:s="http://calendarserver.org/ns/" xmlns:a="http://apple.com/ns/ical/""#;
pub(super) fn props(p: &[&str]) -> String { format!(r#"<?xml version="1.0" encoding="utf-8"?><d:propfind {NS}><d:prop>{}</d:prop></d:propfind>"#, p.iter().map(|p| format!("<{p}/>")).collect::<String>()) }
pub(super) fn xml(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }

/// One `response` of a multistatus: its address, and the properties that it has.
#[derive(Debug, Default)]
pub(super) struct Part1 { pub href: String, status: String, pub props: HashMap<String, Prop> }
#[derive(Debug, Default, Clone)]
pub(super) struct Prop { text: String, pub hrefs: Vec<String>, names: Vec<String>, comps: Vec<String> }
impl Part1 {
    pub fn text(&self, p: &str) -> Option<&str> { self.props.get(p).map(|p| p.text.trim()).filter(|t| !t.is_empty()) }
    pub fn names(&self, p: &str, n: &str) -> bool { self.props.get(p).is_some_and(|p| p.names.iter().any(|x| x == n)) }
}
pub(super) fn unreadable() -> Error { Error::Server(t!("the calendar server gave an unreadable answer").into()) }
pub(super) fn multi(body: &str) -> Result<(Vec<Part1>, String)> {
    type Node<'a, 'b> = roxmltree::Node<'a, 'b>;
    // It allows no document type, and so no entities that grow.
    let doc = roxmltree::Document::parse(body).map_err(|_| unreadable())?;
    let root = doc.root_element();
    if root.tag_name().name() != "multistatus" { return Err(unreadable()) }
    fn text(n: Node) -> String { n.descendants().filter(|t| t.is_text()).filter_map(|t| t.text()).collect() }
    fn kids<'a, 'b>(n: Node<'a, 'b>, name: &'static str) -> impl Iterator<Item = Node<'a, 'b>> { n.children().filter(move |c| c.tag_name().name() == name) }
    let one = |n: Node, name: &'static str| kids(n, name).next().map(|n| text(n).trim().to_string()).unwrap_or_default();
    let mut out = vec![];
    for r in kids(root, "response") {
        let mut f = Part1 { href: one(r, "href"), status: one(r, "status"), props: HashMap::new() };
        for p in kids(r, "propstat").filter(|p| { let s = one(*p, "status"); s.is_empty() || s.contains(" 200") }) {
            for prop in kids(p, "prop").flat_map(|p| p.children().filter(|c| c.is_element())) {
                let hrefs = prop.descendants().filter(|n| n.tag_name().name() == "href").map(|n| text(n).trim().to_string()).collect();
                let names = prop.descendants().skip(1).filter(|n| n.is_element()).map(|n| n.tag_name().name().to_string()).collect();
                f.props.insert(prop.tag_name().name().into(), Prop { text: text(prop), hrefs, names, comps: prop.descendants().filter_map(|n| n.attribute("name")).map(String::from).collect() });
            }
        }
        out.push(f);
    }
    Ok((out, one(root, "sync-token")))
}

pub struct CalDav { web: Web, pub(super) first: Url, pub(super) home: Vec<Url>, user: String, password: String,
    /// Addresses under which the server knows the user, and whether it mails guests by itself.
    pub(super) me: Vec<String>, /// The same where they are no mail addresses.
    pub(super) names: Vec<Url>, pub(super) serves: bool }

impl CalDav {
    pub async fn new(address: &str, user: &str, password: &str) -> Result<Self> {
        let first = Url::parse(address).map_err(|e| Error::Invalid(e.to_string()))?;
        let mut s = Self { web: Web::new(first.host_str().unwrap_or_default())?, first: first.clone(), home: vec![], user: user.into(), password: password.into(), me: vec![], names: vec![], serves: false };
        let a = s.find(&first, "0", &["d:current-user-principal", "d:principal-URL", "d:resourcetype"]).await?;
        let to = ["current-user-principal", "principal-URL"].iter().find_map(|n| a.iter().find_map(|f| f.props.get(*n)?.hrefs.first().cloned()));
        let principal = match &to { Some(h) => s.near(&first, h)?, None => first.clone() };
        let found = s.find(&principal, "0", &["c:calendar-home-set", "c:calendar-user-address-set"]).await?;
        let hrefs = |n: &str| found.iter().filter_map(|f| f.props.get(n)).flat_map(|p| p.hrefs.clone()).collect::<Vec<_>>();
        for h in hrefs("calendar-home-set") { s.home.push(s.near(&principal, &h)?) }
        if s.home.is_empty() {
            // Perhaps the address of one calendar was given.
            if !a.iter().any(|f| f.names("resourcetype", "calendar")) { return Err(Error::Server(t!("This server has no calendars for you. Check the address.").into())) }
            s.home.push(first.clone());
        }
        s.names = hrefs("calendar-user-address-set").iter().filter_map(|h| s.name(h)).chain([principal.clone()]).collect();
        s.me = hrefs("calendar-user-address-set").iter().filter(|h| h.get(..7).is_some_and(|m| m.eq_ignore_ascii_case("mailto:"))).map(|h| h[7..].to_lowercase()).collect();
        if s.me.is_empty() && user.contains('@') { s.me.push(user.to_lowercase()) }
        let o = s.ask("OPTIONS", &s.home[0], &[], None).await?;
        s.serves = o.heads.get_all("dav").iter().filter_map(|v| v.to_str().ok()).any(|v| v.contains("calendar-auto-schedule"));
        Ok(s)
    }
    /// An address that the server named. The password goes there only if it is the same server, or one of the same company.
    pub(super) fn near(&self, base: &Url, href: &str) -> Result<Url> {
        base.join(href).ok().filter(|u| is_safe(u) && same_hands(&self.first, u)).ok_or_else(|| Error::Server(t!("The calendar server points to another one, and Ugot does not send your password there. Use the address of that server.").into()))
    }
    /// What a stranger gets there: without the password, and without following anything.
    pub(super) async fn open(&self, url: &Url) -> Result<Answer> { self.web.ask("GET", url, &Auth::None, &[], None).await }
    pub(super) async fn ask(&self, method: &str, url: &Url, heads: &[(&str, &str)], body: Option<String>) -> Result<Answer> {
        let mut url = self.near(url, url.as_str())?;
        for _ in 0..4 {
            let a = self.web.ask(method, &url, &Auth::Basic(&self.user, &self.password), heads, body.clone()).await?;
            if a.status.as_u16() == 401 { return Err(Error::SignIn(t!("The calendar server refused this name or password. Many providers want an app password that is made for calendars.").into())) }
            if !matches!(a.status.as_u16(), 301 | 302 | 307 | 308) { return Ok(a) }
            url = self.near(&url, a.head("location"))?;
        }
        Err(Error::Server(t!("This calendar address leads nowhere").into()))
    }
    pub(super) async fn fine(&self, method: &str, url: &Url, heads: &[(&str, &str)], body: String) -> Result<(Vec<Part1>, String)> { let a = self.ask(method, url, heads, Some(body)).await?; if a.status.is_success() { multi(&a.body) } else { Err(a.failed("")) } }
    pub(super) async fn find(&self, url: &Url, depth: &str, p: &[&str]) -> Result<Vec<Part1>> { Ok(self.fine("PROPFIND", url, &[("depth", depth), XML], props(p)).await?.0) }

    /// How people are named who are no mail address, such as "/principals/me/".
    fn name(&self, s: &str) -> Option<Url> { self.first.join(s.trim()).ok().filter(|u| !s.trim().is_empty() && u.scheme() != "mailto") }
    fn is_me(&self, l: &Line) -> bool {
        let same = |a: &Url, b: &Url| a.as_str().trim_end_matches('/') == b.as_str().trim_end_matches('/');
        match self.name(&l.value) { Some(n) => self.names.iter().any(|m| same(m, &n)), None => self.me.iter().any(|m| l.value.trim().to_lowercase().strip_prefix("mailto:") == Some(m)) }
    }
    /// The file with the user's mail address beside the name that the server has for them.
    fn named(&self, raw: &str) -> Result<Part> {
        let mut root = Part::read(raw)?;
        for l in root.parts.iter_mut().filter(|p| p.name == "VEVENT").flat_map(|p| &mut p.lines).filter(|l| matches!(l.name.as_str(), "ORGANIZER" | "ATTENDEE")) {
            if let (Some(m), None, true) = (self.me.first(), l.param("EMAIL"), self.name(&l.value).is_some() && self.is_me(l)) { l.params.push(("EMAIL".into(), m.clone())) }
        }
        Ok(root)
    }
    fn edit(&self, raw: &str, f: &Found, quiet: bool) -> Result<String> { Ok(ics::edit(&self.named(raw)?.write(), f, quiet)?) }
    /// What a file says, with what only this server knows about it.
    fn read(&self, raw: &str) -> Option<Found> {
        let root = self.named(raw).ok()?;
        let mut all = ics::read_tree(&root, &zones::here()).events.into_iter();
        let mut f = all.next()?;
        // Invited to several times of a series but not to all of it: one event with these times.
        for o in all.take(500).filter(|o| o.uid.contains('#')) {
            let t = o.entry.draft.start;
            if f.uid.contains('#') && t != f.entry.draft.start && !f.entry.more.contains(&t) { f.entry.more.push(t); f.times.push(Moved { original_start: t, entry: o.entry }) }
        }
        let own = |l: &Line| self.is_me(l) || l.param("EMAIL").is_some_and(|e| self.me.contains(&e.to_lowercase()));
        let loud = self.serves && root.named("VEVENT").flat_map(|p| &p.lines).any(|l| l.name == "ATTENDEE" && !own(l) && l.param("SCHEDULE-AGENT").is_none_or(|a| a.eq_ignore_ascii_case("SERVER")));
        // The server goes by its own name for the user, whatever address stands beside it.
        let mine = root.named("VEVENT").flat_map(|p| &p.lines).any(|l| l.name == "ORGANIZER" && self.is_me(l));
        for e in f.times.iter_mut().map(|m| &mut m.entry).chain([&mut f.entry]) {
            e.me = e.draft.guests.iter().find(|g| self.me.contains(&g.email)).map(|g| g.email.clone());
            // Who the host is cannot be told then, and it may be the user.
            e.served = loud && (mine || e.host_hidden || e.draft.guests.iter().any(|g| g.organizer && self.me.contains(&g.email)));
        }
        Some(f)
    }
    fn item(&self, href: &str, etag: &str, raw: &str) -> Option<Item> { Some(Item { remote_id: href.into(), etag: etag.into(), raw: Some(raw.into()), what: What::Event { found: self.read(raw)?, whole: true } }) }
    async fn get(&self, url: &Url, href: &str) -> Result<Option<Item>> {
        let a = self.ask("GET", url, &[], None).await?;
        if matches!(a.status.as_u16(), 404 | 410) { return Ok(None) }
        if !a.status.is_success() { return Err(a.failed("")) }
        self.item(href, a.head("etag"), &a.body).map(Some).ok_or_else(unreadable)
    }
    async fn fetch(&self, calendar: &Url, hrefs: &[String]) -> Result<Vec<Item>> {
        let mut out = vec![];
        for some in hrefs.chunks(50) {
            let body = format!(r#"<?xml version="1.0" encoding="utf-8"?><c:calendar-multiget {NS}><d:prop><d:getetag/><c:calendar-data/></d:prop>{}</c:calendar-multiget>"#, some.iter().map(|h| format!("<d:href>{}</d:href>", xml(h))).collect::<String>());
            for f in self.fine("REPORT", calendar, &[("depth", "1"), XML], body).await?.0 { if let (Some(e), Some(d)) = (f.text("getetag"), f.props.get("calendar-data")) { out.extend(self.item(&path(calendar, &f.href), e, &d.text)) } }
        }
        Ok(out)
    }
    /// How to ask for news later, and the mark of all that is there now.
    async fn marks(&self, url: &Url) -> Result<(Option<String>, Option<String>)> {
        let m = self.find(url, "0", &["d:sync-token", "s:getctag"]).await?;
        let tag = |n: &str| m.iter().find_map(|f| f.text(n)).map(String::from);
        Ok((tag("sync-token"), tag("getctag")))
    }
    async fn all(&self, url: &Url, known: &HashMap<String, String>) -> Result<Down> {
        // The mark first: what changes meanwhile comes again next time.
        let sync = match self.marks(url).await? { (Some(t), _) => format!("T{t}"), (_, Some(c)) => format!("C{c}"), _ => String::new() };
        let found = self.find(url, "1", &["d:getetag", "d:resourcetype"]).await?;
        let files: Vec<(&str, String)> = found.iter().filter(|f| !f.names("resourcetype", "collection")).filter_map(|f| Some((f.text("getetag")?, path(url, &f.href)))).filter(|(_, h)| h != url.path()).collect();
        let new: Vec<String> = files.iter().filter(|(e, h)| known.get(h).is_none_or(|k| k != e)).map(|(_, h)| h.clone()).collect();
        Ok(Down { items: self.fetch(url, &new).await?, all: Some(files.into_iter().map(|(_, h)| h).collect::<HashSet<_>>()), sync })
    }

    /// The version changed, but not what it says.
    fn same(&self, p: &Push, theirs: &Item) -> bool { matches!((&theirs.what, p.raw.as_deref().and_then(|r| self.read(r))), (What::Event { found, .. }, Some(base)) if alike(found, &base)) }
    fn ours(&self, p: &Push, theirs: &Item) -> bool { matches!(&theirs.what, What::Event { found, .. } if p.wrote(p.raw.as_deref().and_then(|r| self.read(r)).as_ref(), found)) }
    async fn stored(&self, a: Answer, at: &Url, href: &str, text: String) -> Result<Up> {
        if refuses(&a) { return Ok(Up::No(why(&a), None)) }
        if !a.status.is_success() { return Err(a.failed("")) }
        // Without a version the server changed something in it.
        let (etag, raw) = if a.head("etag").is_empty() { match self.get(at, href).await? { Some(i) => (i.etag, i.raw.unwrap_or_default()), None => return Ok(Up::Clash(None)) } } else { (a.head("etag").into(), text) };
        Ok(Up::Done(There { id: href.into(), served: self.read(&raw).is_some_and(|f| f.entry.served), now: self.item(href, &etag, &raw).into_iter().collect(), etag, raw: Some(raw), ..There::default() }))
    }
    /// Over a version that this computer put there itself and does not remember.
    async fn over(&self, at: &Url, href: &str, p: &Push, theirs: &Item, quiet: bool) -> Result<Up> {
        let (What::Event { found, .. }, Some(raw)) = (&theirs.what, &theirs.raw) else { return Ok(Up::Clash(None)) };
        if found.uid != p.uid { return Ok(Up::Clash(Some(theirs.clone()))) }
        let text = self.edit(raw, &p.found(), quiet)?;
        let a = self.ask("PUT", at, &[("if-match", &theirs.etag), ICS], Some(text.clone())).await?;
        if a.status.as_u16() == 412 { return Err(busy()) }
        self.stored(a, at, href, text).await
    }
}

/// Servers write the same address in several ways.
fn path(base: &Url, href: &str) -> String { base.join(href).map_or_else(|_| href.into(), |u| u.path().into()) }
fn color(s: &str) -> Option<u32> { u32::from_str_radix(s.trim().strip_prefix('#')?.get(..6)?, 16).ok() }
fn busy() -> Error { Error::Busy(t!("The calendar server is busy").into()) }
fn refuses(a: &Answer) -> bool { matches!(a.status.as_u16(), 400 | 403 | 405 | 409 | 413 | 415 | 507) }
fn why(a: &Answer) -> String { if a.status.as_u16() == 507 { t!("the server has no more room").into() } else { t!("the calendar server answered {}", a.status) } }

impl Calendars for CalDav {
    async fn list(&self) -> Result<Vec<Remote>> {
        let mut out: Vec<Remote> = vec![];
        for home in &self.home {
            for f in self.find(home, "1", &["d:resourcetype", "d:displayname", "a:calendar-color", "d:current-user-privilege-set", "c:supported-calendar-component-set"]).await? {
                let comps = f.props.get("supported-calendar-component-set").map(|p| p.comps.clone()).unwrap_or_default();
                if !f.names("resourcetype", "calendar") || !comps.is_empty() && !comps.iter().any(|c| c == "VEVENT") { continue }
                let Ok(url) = self.near(home, &f.href) else { continue };
                let name = f.text("displayname").map(|n| crate::one_line(n, 200)).unwrap_or_else(|| url.path().trim_end_matches('/').rsplit('/').next().unwrap_or_default().into());
                // Without a word about rights, the server says no when it comes to it.
                let writable = !f.props.contains_key("current-user-privilege-set") || ["all", "write", "write-content", "bind"].iter().any(|n| f.names("current-user-privilege-set", n));
                if !out.iter().any(|r| r.remote_id == url.as_str()) { out.push(Remote { remote_id: url.into(), name, color: f.text("calendar-color").and_then(color), writable }) }
            }
        }
        Ok(out)
    }

    async fn down(&self, calendar: &str, sync: &str, known: &HashMap<String, String>) -> Result<Down> {
        let url = self.near(&self.first, calendar)?;
        let Some(token) = sync.strip_prefix('T') else {
            if let Some(c) = sync.strip_prefix('C') { if let (None, Some(now)) = self.marks(&url).await? { if now == c { return Ok(Down { sync: sync.into(), ..Down::default() }) } } }
            return self.all(&url, known).await
        };
        let mut token = token.to_string();
        let mut last: HashMap<String, Option<String>> = HashMap::new();
        for _ in 0..500 {
            let body = format!(r#"<?xml version="1.0" encoding="utf-8"?><d:sync-collection {NS}><d:sync-token>{}</d:sync-token><d:sync-level>1</d:sync-level><d:prop><d:getetag/></d:prop></d:sync-collection>"#, xml(&token));
            let a = self.ask("REPORT", &url, &[("depth", "0"), XML], Some(body)).await?;
            // Too long ago for the server: all of it again.
            if a.status.is_client_error() && a.status.as_u16() != 429 { return self.all(&url, known).await }
            if !a.status.is_success() { return Err(a.failed("")) }
            let (found, next) = multi(&a.body)?;
            // It names itself when there is more than it wanted to say at once.
            let more = found.iter().any(|f| f.status.contains(" 507"));
            for f in found { let h = path(&url, &f.href); if h == url.path() { continue } if f.status.contains(" 404") { last.insert(h, None); } else if let Some(e) = f.text("getetag") { last.insert(h, Some(e.into())); } }
            let stuck = next.is_empty() || next == token;
            if !next.is_empty() { token = next }
            if !more || stuck { break }
        }
        let new: Vec<String> = last.iter().filter(|(h, e)| e.is_some() && known.get(*h) != e.as_ref()).map(|(h, _)| h.clone()).collect();
        let mut items = self.fetch(&url, &new).await?;
        items.extend(last.into_iter().filter(|(_, e)| e.is_none()).map(|(h, _)| Item { remote_id: h, etag: String::new(), raw: None, what: What::Gone }));
        Ok(Down { items, all: None, sync: format!("T{token}") })
    }

    async fn up(&self, calendar: &str, p: &Push) -> Result<Up> {
        let url = self.near(&self.first, calendar)?;
        // A time that the user leaves and wants the host to know of is told by itself.
        let quiet = !p.tell && !p.entry.served && !p.times.iter().any(|t| t.dirty && t.tell);
        let Some(id) = p.remote_id.clone() else {
            // Those of others are called in every way, and two may differ only where a file name cannot.
            let name: String = match p.uid.strip_suffix("@ugotmai.co") { Some(n) => n.into(), None => Sha256::digest(&p.uid).iter().take(16).map(|b| format!("{b:02x}")).collect() };
            let at = Url::parse(&format!("{}/{name}.ics", url.as_str().trim_end_matches('/'))).map_err(|e| Error::Invalid(e.to_string()))?;
            let href = at.path().to_string();
            // The answer to an earlier try may have been lost.
            if p.gone { let a = self.ask("DELETE", &at, &[], None).await?; return if a.status.is_success() || matches!(a.status.as_u16(), 404 | 410) { Ok(Up::Done(There::default())) } else { Err(a.failed("")) } }
            // Deleted and wanted back: with everything that was in it.
            let mut text = p.raw.as_ref().and_then(|r| self.edit(&ics::renamed(r, &p.uid).ok()?, &p.found(), quiet).ok()).unwrap_or_else(|| ics::write(&[p.found()], ""));
            if quiet { text = ics::quiet(&text)? }
            let a = self.ask("PUT", &at, &[("if-none-match", "*"), ICS], Some(text.clone())).await?;
            if a.status.as_u16() == 412 { return match self.get(&at, &href).await? { Some(i) => self.over(&at, &href, p, &i, quiet).await, None => Err(busy()) } }
            return self.stored(a, &at, &href, text).await
        };
        let at = self.near(&url, &id)?;
        let mut etag = p.etag.clone();
        for _ in 0..3 {
            let mut heads = if etag.is_empty() { vec![] } else { vec![("if-match", etag.as_str())] };
            let (a, text) = if p.gone {
                // The user says no with a mail of their own, if they want to.
                if !p.tell { heads.push(("schedule-reply", "F")) }
                (self.ask("DELETE", &at, &heads, None).await?, String::new())
            } else {
                let Some(raw) = &p.raw else { return match self.get(&at, &id).await? { Some(i) => self.over(&at, &id, p, &i, quiet).await, None => Ok(Up::Clash(None)) } };
                let text = self.edit(raw, &p.found(), quiet)?;
                heads.push(ICS);
                (self.ask("PUT", &at, &heads, Some(text.clone())).await?, text)
            };
            match a.status.as_u16() {
                200..=299 | 404 | 410 if p.gone => return Ok(Up::Done(There::default())),
                404 | 410 => return Ok(Up::Clash(None)),
                412 => match self.get(&at, &id).await? {
                    None if p.gone => return Ok(Up::Done(There::default())),
                    // The same to the user, or Ugot's own, whose answer was lost: the change goes on from there. There may be more in the file
                    // than Ugot shows, as a category or an attachment.
                    Some(theirs) if theirs.etag != etag && (self.same(p, &theirs) || self.ours(p, &theirs)) => if p.gone { etag = theirs.etag } else { return self.over(&at, &id, p, &theirs, quiet).await },
                    theirs => return Ok(Up::Clash(theirs)),
                },
                _ if refuses(&a) => return Ok(Up::No(why(&a), self.get(&at, &id).await?)),
                _ => return self.stored(a, &at, &id, text).await,
            }
        }
        Err(busy())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_password_stays_with_its_company() {
        let u = |s: &str| Url::parse(s).unwrap();
        for (a, b, ok) in [("https://caldav.icloud.com/", "https://p42-caldav.icloud.com/1/", true), ("https://caldav.icloud.com/", "https://icloud.com.evil.dev/", false), ("https://caldav.icloud.com/", "https://evilicloud.com/", false), ("https://caldav.icloud.com/", "http://p42-caldav.icloud.com/", false), ("https://caldav.icloud.com/", "https://p42-caldav.icloud.com:444/", false),
            ("https://dav.example.com/", "https://dav.example.com/x", true), ("https://dav.example.com/", "https://other.example.com/x", false), ("https://dav.example.com/", "https://dav.example.com:8443/x", false)] { assert_eq!(same_hands(&u(a), &u(b)), ok, "{a} {b}") }
    }
    #[test]
    fn answers_of_strangers() {
        let bomb = format!("<!DOCTYPE x [<!ENTITY a \"aaaaaaaaaa\">{}]><multistatus>&z;</multistatus>", ('b'..='z').map(|c| format!("<!ENTITY {c} \"{}\">", format!("&{};", (c as u8 - 1) as char).repeat(10))).collect::<String>());
        for bad in ["", "<html/>", "<a>", "<multistatus>", &bomb, &"<a>".repeat(200_000)] { assert!(multi(bad).is_err()) }
        assert!(multi("<multistatus><response/><response><propstat/></response></multistatus>").unwrap().0.len() == 2);
    }
    #[test]
    fn every_company_in_the_list_is_one_that_ugot_knows() { for o in OWN { let k = known(o.0).unwrap(); assert!(k.url == o.1 && !k.name.is_empty()) } }
}
