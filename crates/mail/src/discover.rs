//! Working out how to connect from the address alone. Only its domain is ever sent anywhere.

use crate::{hosts::{self, Host}, imap::Imap, oauth::Services, smtp::Smtp, trust::Judge, BridgeServer, Discovery, Error, Found, Result, Source};
use ugot_core::{Endpoint, Protocol, Provider, Security, ServerSettings};
use futures_util::{future::join_all, stream::FuturesUnordered, StreamExt};
use hickory_resolver::{proto::rr::{RData, RecordType}, TokioResolver};
use std::{future::Future, pin::pin, time::Duration};
use tokio::time::timeout;
use url::Url;

/// For what the domain itself says, and again for what others know and what answers.
pub const PATIENCE: Duration = Duration::from_millis(3500);
/// For this computer, which answers at once or not at all.
const BRIEF: Duration = Duration::from_millis(900);
const MAX_BODY: usize = 256 << 10;
/// What a server says about itself is a few lines.
pub const MAX_CARD: usize = 16 << 10;

/// What discovery asks of the outside world.
pub trait Net: Sync {
    /// Mail servers of a domain, best first.
    fn mx(&self, domain: &str) -> impl Future<Output = Vec<String>> + Send;
    /// Best first. The target "." means that the service is not offered.
    fn srv(&self, name: &str) -> impl Future<Output = Vec<(String, u16)>> + Send;
    fn cname(&self, host: &str) -> impl Future<Output = Option<String>> + Send;
    fn get(&self, url: &str) -> impl Future<Output = Option<Page>> + Send;
    /// Whether a mail server answers there and gets as far as the sign-in.
    fn answers(&self, p: Kind, ep: &Endpoint) -> impl Future<Output = Answer> + Send;
}
#[derive(Debug, Clone, PartialEq)]
pub struct Page { pub url: String, pub status: u16, pub body: Vec<u8> }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind { Imap, Pop, Smtp }
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Answer { Trusted, BadCertificate, None }

pub struct Internet { dns: Option<TokioResolver>, http: reqwest::Client, max: usize }
impl Internet {
    pub fn new() -> Result<Self> {
        let policy = reqwest::redirect::Policy::custom(|a| if may_follow(a.previous().len(), a.url()) { a.follow() } else { a.stop() });
        let http = reqwest::Client::builder().tls_backend_preconfigured(Judge::new("", None)?.config()?).https_only(true).redirect(policy).timeout(PATIENCE).build();
        Ok(Self { dns: TokioResolver::builder_tokio().and_then(|b| b.build()).ok(), http: http.map_err(|e| Error::Server(e.to_string()))?, max: MAX_BODY })
    }
    async fn records(&self, name: &str, kind: RecordType) -> Vec<RData> {
        let Some(dns) = &self.dns else { return vec![] };
        dns.lookup(format!("{name}."), kind).await.map(|l| l.answers().iter().map(|r| r.data.clone()).collect()).unwrap_or_default()
    }
}
fn host_name(n: &impl ToString) -> String { let n = n.to_string().to_lowercase(); if n == "." { n } else { n.trim_end_matches('.').into() } }

impl Net for Internet {
    async fn mx(&self, domain: &str) -> Vec<String> {
        let mut v: Vec<_> = self.records(domain, RecordType::MX).await.iter().filter_map(|r| if let RData::MX(m) = r { Some((m.preference, host_name(&m.exchange))) } else { None }).collect();
        v.sort();
        v.into_iter().map(|(_, h)| h).collect()
    }
    async fn srv(&self, name: &str) -> Vec<(String, u16)> {
        let mut v: Vec<_> = self.records(name, RecordType::SRV).await.iter().filter_map(|r| if let RData::SRV(s) = r { Some((s.priority, u16::MAX - s.weight, host_name(&s.target), s.port)) } else { None }).collect();
        v.sort();
        v.into_iter().map(|(.., h, p)| (h, p)).collect()
    }
    async fn cname(&self, host: &str) -> Option<String> {
        self.records(host, RecordType::CNAME).await.iter().find_map(|r| if let RData::CNAME(c) = r { Some(host_name(&c.0)) } else { None })
    }
    async fn get(&self, url: &str) -> Option<Page> {
        let mut res = self.http.get(url).send().await.ok()?;
        let mut page = Page { url: res.url().to_string(), status: res.status().as_u16(), body: vec![] };
        while let Some(c) = res.chunk().await.ok()? {
            page.body.extend_from_slice(&c);
            if page.body.len() > self.max { return None; }
        }
        Some(page)
    }
    async fn answers(&self, kind: Kind, ep: &Endpoint) -> Answer {
        let reach = async |ep: &Endpoint| match kind {
            Kind::Imap => Imap::reach(ep).await.map(drop),
            Kind::Pop => crate::pop::Pop::reach(ep).await.map(drop),
            Kind::Smtp => Smtp::reach(ep).await.map(drop),
        };
        match reach(ep).await {
            Ok(()) => Answer::Trusted,
            // Nothing private is sent here, so look past the certificate to see whether this is a mail server at all.
            Err(Error::Certificate(c)) if reach(&Endpoint { trusted: Some(c.sha256.clone()), ..ep.clone() }).await.is_ok() => Answer::BadCertificate,
            Err(_) => Answer::None,
        }
    }
}

/// Encrypted, few, and never to an address or a name inside the user's own network.
pub fn may_follow(before: usize, to: &Url) -> bool { before <= 3 && to.scheme() == "https" && to.port().is_none() && matches!(to.host(), Some(url::Host::Domain(d)) if public_name(d)) }

fn public_name(host: &str) -> bool {
    let label = |l: &str| !l.is_empty() && l.len() < 64 && !l.starts_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    let last = host.rsplit('.').next().unwrap_or_default();
    host.len() < 254 && host.contains('.') && host.split('.').all(label) && !last.bytes().all(|b| b.is_ascii_digit()) && !["local", "localhost", "internal", "lan", "home", "arpa"].contains(&last)
}

#[derive(Debug, Clone, PartialEq)]
struct Side { ep: Endpoint, user: String, source: Source }
/// For each service: not known, known not to be offered, or where it is.
type Service = Option<Option<Side>>;
#[derive(Debug, Default, Clone)]
struct Finds { name: Option<String>, imap: Service, pop: Service, smtp: Service, jmap: Service, jmap_url: Option<String> }
impl Finds {
    fn or(self, o: Self) -> Self {
        let (jmap, jmap_url) = if self.jmap.is_some() { (self.jmap, self.jmap_url) } else { (o.jmap, o.jmap_url) };
        Self { name: self.name.or(o.name), imap: self.imap.or(o.imap), pop: self.pop.or(o.pop), smtp: self.smtp.or(o.smtp), jmap, jmap_url }
    }
    /// Whether mail can be received and sent with this.
    fn complete(&self) -> bool { self.jmap.iter().flatten().next().is_some() || self.smtp.iter().flatten().next().is_some() && self.imap.iter().chain(&self.pop).flatten().next().is_some() }

    fn options(self) -> Vec<Found> {
        let smtp = self.smtp.flatten();
        let with_smtp = |protocol, s: Service| {
            let (i, o) = (s.flatten()?, smtp.clone()?);
            let outgoing_username = (o.user != i.user).then_some(o.user);
            Some(Found { source: i.source.max(o.source), settings: ServerSettings { protocol, outgoing_username, ..ServerSettings::imap(i.ep, o.ep, i.user) } })
        };
        let jmap = self.jmap.flatten().zip(self.jmap_url).map(|(j, url)| Found { source: j.source, settings: ServerSettings { protocol: Protocol::Jmap, jmap_url: Some(url), ..ServerSettings::imap(j.ep.clone(), j.ep, j.user) } });
        [with_smtp(Protocol::Imap, self.imap), jmap, with_smtp(Protocol::Pop, self.pop)].into_iter().flatten().collect()
    }
}

pub async fn discover(email: &str, services: &Services, net: &impl Net) -> Result<Discovery> {
    let not_one = || Error::Invalid(t!("That is not an email address").into());
    let email = email.trim().to_lowercase();
    if !ugot_core::actions::valid_email(&email) { return Err(not_one()); }
    let domain = email.rsplit('@').next().unwrap_or_default();
    let Ok(url::Host::Domain(domain)) = url::Host::parse(domain) else { return Err(not_one()) };
    if !public_name(&domain) { return Err(not_one()); }
    let domain = domain.as_str();

    let hosted = |provider, personal| Discovery { provider, name: None, options: vec![Found { settings: services.settings(provider, &email, personal), source: Source::Known }], note: None };
    let own = |incoming, outgoing| Discovery { provider: Provider::Imap, name: None, options: vec![Found { settings: ServerSettings::imap(incoming, outgoing, &email), source: Source::Known }], note: None };
    let known = async |h: &'static Host| {
        let mut d = Discovery { provider: Provider::Imap, name: Some(h.name.into()), options: vec![], note: None };
        if h.is_closed() { return d }
        let mut settings = h.settings(&email);
        if h.is_bridge() && !bridge(net, &mut settings).await { d.note = Some(t!("Proton Mail Bridge does not answer on this computer yet. Start it, then go on here.").into()) }
        d.options.push(Found { settings, source: Source::Known });
        if h.name == "Fastmail" { let at = Endpoint::new("api.fastmail.com", 443, Security::Tls); d.options.push(Found { source: Source::Known, settings: ServerSettings { protocol: Protocol::Jmap, jmap_url: Some("https://api.fastmail.com/.well-known/jmap".into()), ..ServerSettings::imap(at.clone(), at, &email) } }) }
        d
    };
    match domain {
        "gmail.com" | "googlemail.com" => return Ok(hosted(Provider::Google, true)),
        d if ["hotmail.", "outlook.", "live.", "msn.", "passport."].iter().any(|p| d.starts_with(p)) => return Ok(hosted(Provider::Microsoft, true)),
        d => if let Some(h) = hosts::by_domain(d) { return Ok(known(h).await) }
    }

    let autodiscover = format!("autodiscover.{domain}");
    let mut said = pin!(async { tokio::join!(published(net, domain, &email), dns_records(net, domain, &email), jmap(net, domain, &email), soon(net.cname(&autodiscover))) });
    let mut mx = pin!(timeout(PATIENCE, net.mx(domain)));
    // Who receives the mail settles most cases, so that answer does not wait for the others.
    let (mx, early) = tokio::select! {
        biased;
        m = &mut mx => (m, None),
        s = &mut said => (mx.await, Some(s)),
    };
    let mx = mx.unwrap_or_default();
    let at = |suffixes: &[&str]| mx.iter().any(|h| suffixes.iter().any(|s| h.ends_with(s)));
    if at(&[".google.com", ".googlemail.com"]) { return Ok(hosted(Provider::Google, false)); }
    if at(&[".outlook.com", ".mx.microsoft"]) { return Ok(hosted(Provider::Microsoft, false)); }
    // These have no servers of the usual kind, so nothing that is published could help.
    if let Some(h) = hosts::by_mx(&mx).filter(|h| h.is_closed() || h.is_bridge()) { return Ok(known(h).await); }
    // us2.mx1.mailhostbox.com → us2.imap.mailhostbox.com
    let cluster = mx.iter().find_map(|h| h.strip_suffix(".mailhostbox.com")?.split_once(".mx").map(|(c, _)| c.to_string()));
    if let Some(c) = cluster.filter(|c| !c.contains('.')) {
        return Ok(own(Endpoint::new(format!("{c}.imap.mailhostbox.com"), 993, Security::Tls), Endpoint::new(format!("{c}.smtp.mailhostbox.com"), 587, Security::StartTls)));
    }

    let (web, dns, jmap, autodiscover) = match early { Some(s) => s, None => said.await };
    let mut found = web.or(dns).or(jmap);
    if !found.complete() {
        // The mail is behind a filter, but Outlook is told where the mailbox is.
        if autodiscover.is_some_and(|c| c == "autodiscover.outlook.com" || c.ends_with(".outlook.com")) { return Ok(hosted(Provider::Microsoft, false)); }
        if let Some(h) = hosts::by_mx(&mx) { return Ok(known(h).await); }
        let mut listed = pin!(directory(net, domain, &mx, &email));
        let mut tried = pin!(timeout(PATIENCE, probe(net, domain, &mx, &email)));
        let (listed, tried) = tokio::select! {
            biased;
            l = &mut listed => { let done = l.complete(); (l, if done { Ok(Finds::default()) } else { tried.await }) }
            t = &mut tried => (listed.await, t),
        };
        found = found.or(listed).or(tried.unwrap_or_default());
    }
    let name = found.name.clone();
    let options = found.options();
    // Reached under a name of its own, it is still a company we know.
    let name = name.or_else(|| hosts::by_server(&options.first()?.settings.incoming.host).map(|h| h.name.into()));
    Ok(Discovery { provider: Provider::Imap, name, options, note: None })
}

/// Bridge takes the next free port when its own is in use, and can be told to encrypt from the start. Whether it was found.
async fn bridge(net: &impl Net, s: &mut ServerSettings) -> bool {
    let find = async |kind, from: u16| {
        let tries: Vec<Endpoint> = [Security::StartTls, Security::Tls].into_iter().flat_map(|e| (from..from + 5).map(move |p| Endpoint::new("127.0.0.1", p, e.clone()))).collect();
        first(tries.into_iter().map(|ep| async move { (timeout(BRIEF, net.answers(kind, &ep)).await.unwrap_or(Answer::None) != Answer::None).then_some(ep) })).await
    };
    let (i, o) = tokio::join!(find(Kind::Imap, s.incoming.port), find(Kind::Smtp, s.outgoing.port));
    let there = i.is_some() && o.is_some();
    if let Some(i) = i { s.incoming = i }
    if let Some(o) = o { s.outgoing = o }
    there
}

/// A server's name as people type or paste it: "https://Bridge.example.com/setup" is one too. A port only counts on this computer.
pub fn server_name(typed: &str) -> Option<(String, Option<u16>)> {
    let s = typed.trim();
    let s = s.split_once("://").map_or(s, |(_, r)| r).split(['/', '?', '#']).next()?;
    let (name, port) = match s.rsplit_once(':') { Some((h, p)) => (h, Some(p.parse().ok().filter(|p| *p != 0)?)), None => (s, None) };
    if hosts::is_here(name) { return Some((name.to_lowercase(), port)) }
    match url::Host::parse(name.trim_end_matches('.')).ok()? { url::Host::Domain(d) if public_name(&d) => Some((d, None)), _ => None }
}
#[derive(serde::Deserialize)]
struct Card { ugot_server: u64, imap: At, smtp: At, #[serde(default)] setup: Option<String>,
    /// The versions of what `server.rs` asks for, and whether the server belongs to somebody. An older one says neither.
    #[serde(default)] api: Vec<u64>, #[serde(default = "yes")] owned: bool }
fn yes() -> bool { true }
/// What is known of a server that runs Bridge. `able`: it takes Ugot in without a password from its page.
#[derive(Debug, Clone)]
pub struct Known { pub mail: BridgeServer, pub able: bool, pub owned: bool }
#[derive(serde::Deserialize)]
struct At { host: String, port: u16 }

/// Asks a server that runs Bridge where its mail is, as `server.rs` does, but over a made-up line. Only its own name goes out, never the address or a password. It may only
/// name itself or what is below it; if it says nothing of use, the usual ports there have to do.
#[cfg(test)]
pub async fn bridge_server(typed: &str, net: &impl Net) -> Result<BridgeServer> {
    let (name, port) = server_name(typed).ok_or_else(|| Error::Invalid(t!("Enter the name of the server, such as bridge.example.com").into()))?;
    let at = match port { Some(p) => format!("http://{name}:{p}"), None => format!("https://{name}") };
    Ok(card(&at, &name, net).await.mail)
}
#[cfg(test)]
async fn card(at: &str, name: &str, net: &impl Net) -> Known {
    let page = soon(net.get(&format!("{at}/.well-known/ugot-server.json"))).await.filter(|p| p.status == 200);
    page.and_then(|p| read_card(&p.body, name)).unwrap_or_else(|| usual(name))
}
/// Of a server that says nothing about itself.
pub fn usual(name: &str) -> Known { Known { mail: BridgeServer { incoming: Endpoint::new(name, 993, Security::Tls), outgoing: Endpoint::new(name, 465, Security::Tls), setup: None }, able: false, owned: true } }
pub fn read_card(body: &[u8], name: &str) -> Option<Known> {
    let c: Card = serde_json::from_slice(body).ok()?;
    let own = |h: &str| h == name || !hosts::is_here(name) && public_name(h) && h.strip_suffix(name).is_some_and(|r| r.ends_with('.'));
    let end = |a: At| { let h = a.host.to_lowercase(); (own(&h) && a.port != 0).then(|| Endpoint::new(h, a.port, Security::Tls)) };
    let (incoming, outgoing) = (end(c.imap)?, end(c.smtp)?);
    let setup = c.setup.and_then(|u| Url::parse(&u).ok()).filter(|u| u.scheme() == "https" && u.username().is_empty() && u.password().is_none() && u.host_str().is_some_and(own));
    (c.ugot_server == 1).then(|| Known { mail: BridgeServer { incoming, outgoing, setup: setup.map(Into::into) }, able: c.api.contains(&1), owned: c.owned })
}

/// The first of these, by place, that has something, however slowly it answers.
async fn first<T>(all: impl IntoIterator<Item = impl Future<Output = Option<T>>>) -> Option<T> { join_all(all).await.into_iter().flatten().next() }
async fn soon<T>(f: impl Future<Output = Option<T>>) -> Option<T> { timeout(PATIENCE, f).await.ok().flatten() }

async fn config(net: &impl Net, url: String, email: &str, source: Source) -> Option<Finds> {
    let page = soon(net.get(&url)).await.filter(|p| p.status == 200)?;
    read_config(std::str::from_utf8(&page.body).ok()?, email, source)
}
async fn published(net: &impl Net, domain: &str, email: &str) -> Finds {
    let urls = [format!("https://autoconfig.{domain}/mail/config-v1.1.xml"), format!("https://{domain}/.well-known/autoconfig/mail/config-v1.1.xml")];
    first(urls.map(|u| config(net, u, email, Source::Published))).await.unwrap_or_default()
}
/// Thunderbird's list, which also knows the hosts of custom domains by where their mail goes.
async fn directory(net: &impl Net, domain: &str, mx: &[String], email: &str) -> Finds {
    let mut names = vec![domain.to_string()];
    if let Some(h) = mx.first() {
        let labels: Vec<&str> = h.split('.').collect();
        // Without a list of public suffixes, ask for both; the longer is right for names such as mail.example.co.uk.
        for n in [3, 2] {
            if labels.len() < n { continue; }
            let name = labels[labels.len() - n..].join(".");
            if public_name(&name) && !names.contains(&name) { names.push(name); }
        }
    }
    first(names.into_iter().map(|n| config(net, format!("https://autoconfig.thunderbird.net/v1.1/{n}"), email, Source::Directory))).await.unwrap_or_default()
}

/// Mozilla's format: https://wiki.mozilla.org/Thunderbird:Autoconfiguration:ConfigFileFormat
fn read_config(xml: &str, email: &str, source: Source) -> Option<Finds> {
    // Also bounds how deep the parser can be led. Real files have about fifty.
    let doc = roxmltree::Document::parse_with_options(xml, roxmltree::ParsingOptions { nodes_limit: 2000, ..Default::default() }).ok()?;
    let provider = doc.root_element().children().find(|n| n.has_tag_name("emailProvider"))?;
    let (local, domain) = email.split_once('@')?;
    let text = |n: roxmltree::Node, tag: &str| n.children().find(|c| c.has_tag_name(tag)).and_then(|c| c.text()).map(|t| t.trim().replace("%EMAILADDRESS%", email).replace("%EMAILLOCALPART%", local).replace("%EMAILDOMAIN%", domain));
    let server = |tag: &str, kind: &str| {
        let sides = provider.children().filter(|n| n.has_tag_name(tag) && n.attribute("type").is_some_and(|t| t.eq_ignore_ascii_case(kind))).filter_map(|n| {
            let security = match text(n, "socketType")?.to_ascii_uppercase().as_str() { "SSL" | "TLS" => Security::Tls, "STARTTLS" => Security::StartTls, _ => return None };
            let mut ways = n.children().filter(|c| c.has_tag_name("authentication")).filter_map(|c| c.text()).peekable();
            if ways.peek().is_some() && !ways.any(|w| ["password-cleartext", "plain", "password-encrypted", "secure"].contains(&w.trim())) { return None; }
            let host = text(n, "hostname")?.to_lowercase();
            let port = text(n, "port")?.parse().ok().filter(|p| *p != 0)?;
            let user = text(n, "username").map(|u| crate::one_line(&u, 320)).filter(|u| !u.is_empty() && !u.contains('%')).unwrap_or_else(|| email.into());
            public_name(&host).then(|| Side { ep: Endpoint::new(host, port, security), user, source })
        });
        sides.min_by_key(|s| s.ep.security != Security::Tls).map(Some)
    };
    let name = text(provider, "displayName").or_else(|| text(provider, "displayShortName")).map(|n| crate::one_line(&n, 60)).filter(|n| !n.is_empty() && !n.contains('@'));
    let f = Finds { name, imap: server("incomingServer", "imap"), pop: server("incomingServer", "pop3"), smtp: server("outgoingServer", "smtp"), ..Finds::default() };
    (f.imap.is_some() || f.pop.is_some() || f.smtp.is_some()).then_some(f)
}

/// RFC 6186 and 8314.
async fn dns_records(net: &impl Net, domain: &str, email: &str) -> Finds {
    let service = async |tls: &str, starttls: &str| {
        let ask = async |name: &str| timeout(PATIENCE, net.srv(&format!("_{name}._tcp.{domain}"))).await.unwrap_or_default();
        let (a, b) = tokio::join!(ask(tls), ask(starttls));
        let pick = |v: &[(String, u16)], security| v.iter().find(|(h, p)| *p != 0 && public_name(h)).map(|(h, p)| Side { ep: Endpoint::new(h, *p, security), user: email.into(), source: Source::Dns });
        let refused = |v: &[(String, u16)]| v.first().is_some_and(|(h, _)| h == ".");
        pick(&a, Security::Tls).or_else(|| pick(&b, Security::StartTls)).map(Some).or((refused(&a) && refused(&b)).then_some(None))
    };
    let (imap, pop, smtp) = tokio::join!(service("imaps", "imap"), service("pop3s", "pop3"), service("submissions", "submission"));
    Finds { imap, pop, smtp, ..Finds::default() }
}

/// RFC 8620, section 2.2.
async fn jmap(net: &impl Net, domain: &str, email: &str) -> Finds {
    let srv = timeout(PATIENCE, net.srv(&format!("_jmap._tcp.{domain}"))).await.unwrap_or_default();
    let (origin, source) = match srv.first() {
        Some((h, _)) if h == "." => return Finds { jmap: Some(None), ..Finds::default() },
        Some((h, port)) if public_name(h) => (if *port == 443 { h.clone() } else { format!("{h}:{port}") }, Source::Dns),
        _ => (domain.to_string(), Source::Published),
    };
    let ask = async |path: &str| soon(net.get(&format!("https://{origin}/.well-known/{path}"))).await;
    // A site that asks everybody for a password says nothing about mail.
    let (Some(page), other) = tokio::join!(ask("jmap"), ask("ugot-check")) else { return Finds::default() };
    let session = page.status == 200 && serde_json::from_slice::<serde_json::Value>(&page.body).is_ok_and(|v| v["capabilities"]["urn:ietf:params:jmap:core"].is_object());
    if !session && (page.status != 401 || other.is_none_or(|o| o.status == 401)) { return Finds::default(); }
    let Some((host, port)) = Url::parse(&page.url).ok().and_then(|u| Some((u.host_str()?.to_string(), u.port_or_known_default()?))) else { return Finds::default() };
    Finds { jmap: Some(Some(Side { ep: Endpoint::new(host, port, Security::Tls), user: email.into(), source })), jmap_url: Some(page.url), ..Finds::default() }
}

/// Usual names and ports, offered only where a mail server really answers.
async fn probe(net: &impl Net, domain: &str, mx: &[String], email: &str) -> Finds {
    let service = async |kind, names: &[&str], ports: [u16; 2]| {
        let mut hosts: Vec<String> = names.iter().map(|n| format!("{n}.{domain}")).collect();
        hosts.extend(mx.first().filter(|h| public_name(h) && !hosts.contains(h)).cloned());
        let tries = hosts.iter().flat_map(|h| ports.map(|p| Endpoint::new(h, p, if matches!(p, 465 | 993 | 995) { Security::Tls } else { Security::StartTls })));
        let mut running: FuturesUnordered<_> = tries.enumerate().map(|(place, ep)| async move { (timeout(PATIENCE - Duration::from_millis(300), net.answers(kind, &ep)).await.unwrap_or(Answer::None), place, ep) }).collect();
        let mut best: Option<(Answer, usize, Endpoint)> = None;
        while let Some(r) = running.next().await {
            if r.0 == Answer::None || best.as_ref().is_some_and(|b| (b.0, b.1) < (r.0, r.1)) { continue; }
            let done = (r.0, r.1) == (Answer::Trusted, 0);
            best = Some(r);
            if done { break; }
        }
        best.map(|(.., ep)| Some(Side { ep, user: email.into(), source: Source::Probed }))
    };
    let (imap, pop, smtp) = tokio::join!(service(Kind::Imap, &["imap", "mail"], [993, 143]), service(Kind::Pop, &["pop", "mail"], [995, 110]), service(Kind::Smtp, &["smtp", "mail"], [465, 587]));
    Finds { imap, pop, smtp, ..Finds::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Fake { mx: Vec<&'static str>, srv: Vec<(&'static str, &'static str, u16)>, cname: Option<&'static str>, pages: Vec<(&'static str, u16, String)>, open: Vec<(&'static str, u16, Answer)>, asked: Mutex<Vec<String>> }
    impl Net for Fake {
        async fn mx(&self, d: &str) -> Vec<String> { self.asked.lock().unwrap().push(d.into()); self.mx.iter().map(|s| s.to_string()).collect() }
        async fn srv(&self, name: &str) -> Vec<(String, u16)> { self.asked.lock().unwrap().push(name.into()); self.srv.iter().filter(|s| s.0 == name).map(|s| (s.1.to_string(), s.2)).collect() }
        async fn cname(&self, _: &str) -> Option<String> { self.cname.map(Into::into) }
        async fn get(&self, url: &str) -> Option<Page> { self.asked.lock().unwrap().push(url.into()); self.pages.iter().find(|p| p.0 == url).map(|p| Page { url: url.into(), status: p.1, body: p.2.clone().into_bytes() }) }
        async fn answers(&self, _: Kind, ep: &Endpoint) -> Answer { self.open.iter().find(|o| (o.0, o.1) == (ep.host.as_str(), ep.port)).map_or(Answer::None, |o| o.2) }
    }
    impl Fake {
        fn find(&self, email: &str) -> Result<Discovery> { tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(discover(email, &Services::default(), self)) }
        fn asked(&self, what: &str) -> bool { self.asked.lock().unwrap().iter().any(|a| a.contains(what)) }
    }
    fn imap(d: &Discovery) -> &Found { d.options.iter().find(|o| o.settings.protocol == Protocol::Imap).unwrap() }
    fn hosts(f: &Found) -> (&str, u16, &str, u16) { (&f.settings.incoming.host, f.settings.incoming.port, &f.settings.outgoing.host, f.settings.outgoing.port) }

    const CONFIG: &str = r#"<?xml version="1.0"?><!-- x --><clientConfig version="1.1"><emailProvider id="b.com"><domain>b.com</domain><displayName>Bee Mail</displayName>
        <incomingServer type="pop3"><hostname>pop.host.net</hostname><port>995</port><socketType>SSL</socketType><username>%EMAILADDRESS%</username><authentication>password-cleartext</authentication></incomingServer>
        <incomingServer type="imap"><hostname>plain.host.net</hostname><port>143</port><socketType>plain</socketType><username>%EMAILADDRESS%</username></incomingServer>
        <incomingServer type="imap"><hostname>start.host.net</hostname><port>143</port><socketType>STARTTLS</socketType><username>%EMAILADDRESS%</username></incomingServer>
        <incomingServer type="imap"><hostname>IMAP.%EMAILDOMAIN%</hostname><port>993</port><socketType>SSL</socketType><username>%EMAILLOCALPART%</username><authentication>OAuth2</authentication><authentication>password-cleartext</authentication></incomingServer>
        <outgoingServer type="smtp"><hostname>oauth.host.net</hostname><port>465</port><socketType>SSL</socketType><username>x</username><authentication>OAuth2</authentication></outgoingServer>
        <outgoingServer type="smtp"><hostname>smtp.host.net</hostname><port>587</port><socketType>STARTTLS</socketType><username>%EMAILADDRESS%</username><authentication>password-cleartext</authentication></outgoingServer>
        </emailProvider></clientConfig>"#;

    #[test]
    fn knows_the_big_providers_by_who_receives_the_mail() {
        let provider = |e: &str, mx: &[&'static str]| Fake { mx: mx.to_vec(), ..Fake::default() }.find(e).unwrap().provider;
        assert_eq!(provider("a@gmail.com", &[]), Provider::Google);
        assert_eq!(provider("a@hotmail.es", &[]), Provider::Microsoft);
        assert_eq!(provider("a@b.com", &["aspmx.l.google.com"]), Provider::Google);
        assert_eq!(provider("a@b.com", &["b-com.mail.protection.outlook.com"]), Provider::Microsoft);
        assert_eq!(provider("a@b.com", &["b-com.x-v1.mx.microsoft"]), Provider::Microsoft);
        // A lookalike host must not be treated as Google.
        assert_eq!(provider("a@b.com", &["mx.evilgoogle.com"]), Provider::Imap);
        assert_eq!(Fake { mx: vec!["mx.filter.net"], cname: Some("autodiscover.outlook.com"), ..Fake::default() }.find("a@b.com").unwrap().provider, Provider::Microsoft);
        let smtp = |e| Fake { mx: vec!["b-com.mail.protection.outlook.com"], ..Fake::default() }.find(e).unwrap().options[0].settings.outgoing.host.clone();
        assert_eq!((smtp("a@outlook.com").as_str(), smtp("a@b.com").as_str()), ("smtp-mail.outlook.com", "smtp.office365.com"));
        let f = Fake { mx: vec!["us2.mx1.mailhostbox.com"], ..Fake::default() }.find("a@b.com").unwrap();
        assert_eq!((hosts(imap(&f)), imap(&f).source), (("us2.imap.mailhostbox.com", 993, "us2.smtp.mailhostbox.com", 587), Source::Known));
        let d = Fake::default().find("a@pm.me").unwrap();
        assert!(d.note.unwrap().contains("Bridge") && d.options[0].settings.incoming == Endpoint::new("127.0.0.1", 1143, Security::StartTls));
        // Its usual port was taken, and it was told to encrypt from the start.
        let f = Fake { mx: vec!["mail.protonmail.ch"], open: vec![("127.0.0.1", 1144, Answer::BadCertificate), ("127.0.0.1", 1025, Answer::BadCertificate)], ..Fake::default() };
        let d = f.find("a@b.com").unwrap();
        assert_eq!((hosts(imap(&d)), d.note.as_deref(), d.name.as_deref()), (("127.0.0.1", 1144, "127.0.0.1", 1025), None, Some("Proton Mail")));
        // Known without asking anyone.
        let f = Fake::default();
        let d = f.find("a@naver.com").unwrap();
        assert_eq!((hosts(imap(&d)), f.asked.lock().unwrap().len()), (("imap.naver.com", 993, "smtp.naver.com", 465), 0));
        let d = Fake { mx: vec!["mxbiz1.qq.com"], ..Fake::default() }.find("a@b.com").unwrap();
        assert_eq!(hosts(imap(&d)), ("imap.exmail.qq.com", 993, "smtp.exmail.qq.com", 465));
        // What the domain itself says still comes first.
        let f = Fake { mx: vec!["mx1.titan.email"], pages: vec![("https://autoconfig.b.com/mail/config-v1.1.xml", 200, CONFIG.into())], ..Fake::default() };
        assert_eq!(imap(&f.find("a@b.com").unwrap()).source, Source::Published);
        // No way in for anyone.
        for (e, mx) in [("a@tuta.com", vec![]), ("a@b.com", vec!["work-mx.app.hey.com"])] { let d = Fake { mx, ..Fake::default() }.find(e).unwrap(); assert!(d.options.is_empty() && d.name.is_some(), "{e}") }
        for bad in ["nobody", "a@127.0.0.1", "a@[::1]", "a@x.local", "a@b/c.com", "a@b.com:1"] { assert!(Fake::default().find(bad).is_err(), "{bad}"); }
    }

    #[test]
    fn believes_what_the_domain_publishes_and_tells_nobody_the_address() {
        let f = Fake { pages: vec![("https://autoconfig.b.com/mail/config-v1.1.xml", 200, CONFIG.into())], open: vec![("mail.b.com", 993, Answer::Trusted)], ..Fake::default() };
        let d = f.find("Someone@B.com").unwrap();
        let s = &imap(&d).settings;
        assert_eq!((hosts(imap(&d)), imap(&d).source, d.name.as_deref()), (("imap.b.com", 993, "smtp.host.net", 587), Source::Published, Some("Bee Mail")));
        assert_eq!((s.username.as_str(), s.outgoing_username.as_deref()), ("someone", Some("someone@b.com")));
        assert!(!f.asked("thunderbird") && !f.asked("someone"));

        let f = Fake { srv: vec![("_imaps._tcp.b.com", "in.b.net", 993), ("_submission._tcp.b.com", "out.b.net", 587), ("_submissions._tcp.b.com", ".", 0)], ..Fake::default() };
        let d = f.find("a@b.com").unwrap();
        assert_eq!((hosts(imap(&d)), imap(&d).source), (("in.b.net", 993, "out.b.net", 587), Source::Dns));
        assert_eq!(imap(&d).settings.outgoing.security, Security::StartTls);
        assert!(!f.asked("thunderbird"));
    }

    #[test]
    fn then_asks_the_directory_and_then_tries_the_usual_names() {
        let mx = vec!["in1.mx.host.co.uk"];
        let f = Fake { mx: mx.clone(), pages: vec![("https://autoconfig.thunderbird.net/v1.1/host.co.uk", 200, CONFIG.into())], ..Fake::default() };
        assert_eq!(imap(&f.find("a@b.com").unwrap()).source, Source::Directory);
        assert!(!f.asked("a@b.com"));

        let open = vec![("imap.b.com", 993, Answer::BadCertificate), ("mail.b.com", 143, Answer::Trusted), ("mail.b.com", 993, Answer::Trusted), ("in1.mx.host.co.uk", 465, Answer::Trusted), ("mail.b.com", 587, Answer::BadCertificate)];
        let f = Fake { mx: mx.clone(), open, ..Fake::default() };
        let d = f.find("a@b.com").unwrap();
        assert_eq!((hosts(imap(&d)), imap(&d).source), (("mail.b.com", 993, "in1.mx.host.co.uk", 465), Source::Probed));
        // Not offered, so not guessed either.
        let f = Fake { srv: vec![("_imaps._tcp.b.com", ".", 0), ("_imap._tcp.b.com", ".", 0)], open: vec![("mail.b.com", 993, Answer::Trusted), ("mail.b.com", 465, Answer::Trusted)], ..Fake::default() };
        assert!(f.find("a@b.com").unwrap().options.is_empty());
        // Nothing answered, so there is nothing to offer.
        assert!(Fake { mx, ..Fake::default() }.find("a@b.com").unwrap().options.is_empty());
    }

    #[test]
    fn recognises_jmap_only_when_it_is_really_there() {
        let session = r#"{"capabilities":{"urn:ietf:params:jmap:core":{}}}"#;
        let ask = |pages: Vec<(&'static str, u16, String)>| tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(jmap(&Fake { pages, ..Fake::default() }, "b.com", "a@b.com"));
        const URL: &str = "https://b.com/.well-known/jmap";
        const OTHER: &str = "https://b.com/.well-known/ugot-check";
        assert_eq!(ask(vec![(URL, 200, session.into())]).jmap_url.as_deref(), Some(URL));
        assert!(ask(vec![(URL, 401, "".into()), (OTHER, 404, "".into())]).jmap.is_some());
        assert!(ask(vec![(URL, 401, "".into()), (OTHER, 401, "".into())]).jmap.is_none());
        assert!(ask(vec![(URL, 200, "<html>".into())]).jmap.is_none());
    }

    fn wait<T>(f: impl Future<Output = T>) -> T { tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f) }
    const CARD: &str = r#"{"ugot_server":1,"imap":{"host":"Imap.bridge.example.com","port":1993},"smtp":{"host":"bridge.example.com","port":465},"setup":"https://bridge.example.com/setup"}"#;

    #[test]
    fn a_bridge_server_says_where_its_mail_is() {
        const AT: &str = "https://bridge.example.com/.well-known/ugot-server.json";
        let find = |status, body: &str| { let f = Fake { pages: vec![(AT, status, body.into())], ..Fake::default() }; let s = wait(bridge_server(" https://Bridge.example.com/setup ", &f)).unwrap(); assert_eq!(*f.asked.lock().unwrap(), [AT]); s };
        let usual = BridgeServer { incoming: Endpoint::new("bridge.example.com", 993, Security::Tls), outgoing: Endpoint::new("bridge.example.com", 465, Security::Tls), setup: None };
        assert_eq!(find(200, CARD), BridgeServer { incoming: Endpoint::new("imap.bridge.example.com", 1993, Security::Tls), setup: Some("https://bridge.example.com/setup".into()), ..usual.clone() });
        assert_eq!(find(200, &CARD.replace("Imap.", "")).incoming.host, "bridge.example.com");
        for (status, body) in [(404, CARD.to_string()), (302, CARD.into()), (200, String::new()), (200, "<html>".into()), (200, "[]".into()), (200, CARD.replace(":1,", ":2,")), (200, CARD.replace(r#""smtp""#, r#""x""#)), (200, "[".repeat(100_000))] { assert_eq!(find(status, &body), usual, "{status}") }
    }

    #[test]
    fn a_bridge_server_can_only_name_itself() {
        let read = |c: &str| read_card(c.as_bytes(), "bridge.example.com").map(|k| k.mail);
        for bad in ["example.com", "evil.com", "bridge.example.com.evil.com", "evilbridge.example.com", "other.example.com", "127.0.0.1", "localhost", "", ".bridge.example.com", "a b.bridge.example.com", "x\r\n.bridge.example.com", "evil.com/.bridge.example.com", "a@bridge.example.com", "bridge.example.com:25"] {
            assert_eq!(read(&CARD.replace("Imap.bridge.example.com", bad)), None, "{bad:?}");
            assert_eq!(read(&CARD.replace(r#""smtp":{"host":"bridge.example.com""#, &format!(r#""smtp":{{"host":"{bad}""#))), None, "{bad:?}");
        }
        for bad in ["0", "-1", "65536", "\"993\"", "9.5"] { assert_eq!(read(&CARD.replace("1993", bad)), None, "{bad}") }
        // A page elsewhere is left out, the servers are still good.
        for bad in ["http://bridge.example.com/setup", "https://evil.com/", "https://bridge.example.com@evil.com/", "https://me@bridge.example.com/", "file:///etc/passwd", "javascript:alert(1)", "x"] { assert_eq!(read(&CARD.replace("https://bridge.example.com/setup", bad)).unwrap().setup, None, "{bad}") }
        // Nobody else gets to point at this computer, and it only at itself.
        assert!(read_card(CARD.replace("Imap.bridge.example.com", "127.0.0.1").replace("bridge.example.com", "127.0.0.1").as_bytes(), "127.0.0.1").is_some());
        assert!(read_card(CARD.as_bytes(), "127.0.0.1").is_none() && read_card(CARD.replace("Imap.bridge.example.com", "a.localhost").as_bytes(), "localhost").is_none());
    }

    #[test]
    fn an_older_server_is_not_asked_for_what_it_cannot_do() {
        let of = |more: &str| read_card(CARD.replace(r#""ugot_server":1"#, &format!(r#""ugot_server":1{more}"#)).as_bytes(), "bridge.example.com").map(|k| (k.able, k.owned));
        assert_eq!([of(""), of(r#","api":[1],"owned":false"#), of(r#","api":[1,2]"#), of(r#","api":[2],"owned":true"#)], [Some((false, true)), Some((true, false)), Some((true, true)), Some((false, true))]);
        assert_eq!(of(r#","api":"x""#), None);
    }

    #[test]
    fn names_of_servers_as_people_type_them() {
        for (typed, name) in [("bridge.example.com", "bridge.example.com"), (" HTTPS://Bridge.Example.com:8443/x?y ", "bridge.example.com"), ("bridge.example.com.", "bridge.example.com"), ("brücke.example.com", "xn--brcke-lva.example.com")] { assert_eq!(server_name(typed), Some((name.into(), None)), "{typed}") }
        assert_eq!((server_name("127.0.0.1:8080"), server_name("LocalHost")), (Some(("127.0.0.1".into(), Some(8080))), Some(("localhost".into(), None))));
        for bad in ["", "bridge", "192.168.1.2", "nas.local", "a b.com", "ana@example.com", "bridge.example.com:x", "http://", "[::1]:x"] { assert_eq!(server_name(bad), None, "{bad}") }
        assert!(matches!(wait(bridge_server("nas.local", &Fake::default())), Err(Error::Invalid(_))));
    }

    /// Over a real line: sent elsewhere, too much, and never an end.
    #[test]
    fn a_server_that_misbehaves_is_not_followed() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
            let good = CARD.replace("Imap.bridge.example.com", "127.0.0.1").replace("bridge.example.com", "127.0.0.1");
            let ok = |body: &str| format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            for (answer, port) in [(ok(&good), 1993), (ok(&format!("{good}{}", " ".repeat(MAX_CARD))), 993), ("HTTP/1.1 302 Found\r\nLocation: /other\r\nContent-Length: 0\r\n\r\n".into(), 993), ("HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n{".into(), 993)] {
                let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let at = l.local_addr().unwrap().to_string();
                let (count, seen) = (std::sync::Arc::new(Mutex::new(0)), std::sync::Arc::new(Mutex::new(String::new())));
                tokio::spawn({ let (count, seen) = (count.clone(), seen.clone()); async move { let mut open = vec![]; while let Ok((mut c, _)) = l.accept().await {
                    let mut b = vec![0; 4096]; let n = c.read(&mut b).await.unwrap_or(0);
                    *seen.lock().unwrap() += &String::from_utf8_lossy(&b[..n]); *count.lock().unwrap() += 1;
                    let _ = c.write_all(answer.as_bytes()).await; open.push(c);
                } } });
                let began = std::time::Instant::now();
                assert_eq!(crate::server::mail_at(&format!("http://{at}"), "127.0.0.1").await.port, port);
                assert!(*count.lock().unwrap() == 1 && began.elapsed() < PATIENCE * 2 && seen.lock().unwrap().starts_with("GET /.well-known/ugot-server.json HTTP/1.1"));
            }
        });
    }

    #[test]
    fn hostile_answers_do_no_harm() {
        let read = |x: &str| read_config(x, "a@b.com", Source::Published);
        let with = |a: &str, b: &str| read(&CONFIG.replace(a, b)).unwrap().imap.flatten().unwrap().ep.host;
        assert_eq!(with("IMAP.%EMAILDOMAIN%", "127.0.0.1"), "start.host.net");
        assert_eq!(with("IMAP.%EMAILDOMAIN%", "router.local"), "start.host.net");
        assert_eq!(with("IMAP.%EMAILDOMAIN%", "a b\r\nc.com"), "start.host.net");
        assert!(read(&"<a>".repeat(80_000)).is_none() && read(&format!("{}{}", "<a>".repeat(1900), "</a>".repeat(1900))).is_none());
        assert!(read(r#"<!DOCTYPE x [<!ENTITY a "aaaa"><!ENTITY b "&a;&a;">]><clientConfig><emailProvider><displayName>&b;</displayName></emailProvider></clientConfig>"#).is_none());
        let go = |n, u: &str| may_follow(n, &Url::parse(u).unwrap());
        assert!(go(1, "https://x.b.com/a") && !go(4, "https://x.b.com/a"));
        for u in ["http://b.com", "https://127.0.0.1/", "https://[::1]/", "https://localhost/", "https://nas.local/", "https://b.com:8443/"] { assert!(!go(1, u), "{u}"); }
    }

    /// Needs the internet, so only on request: real DNS, and certificates the system does and does not trust.
    #[test]
    #[ignore]
    fn the_real_internet() {
        tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap().block_on(async {
            let net = Internet::new().unwrap();
            for (domain, provider) in [("google.com", Provider::Google), ("microsoft.com", Provider::Microsoft), ("fastmail.com", Provider::Imap), ("gmx.net", Provider::Imap)] {
                let started = std::time::Instant::now();
                let d = discover(&format!("someone@{domain}"), &Services::default(), &net).await.unwrap();
                println!("{domain}: {:?} {d:?}", started.elapsed());
                assert!(d.provider == provider && !d.options.is_empty());
            }
            let site = |host| Endpoint::new(host, 443, Security::Tls);
            crate::net::Conn::open(&site("example.com")).await.unwrap();
            for (host, problem) in [("wrong.host.badssl.com", crate::CertificateProblem::OtherName), ("expired.badssl.com", crate::CertificateProblem::Expired), ("self-signed.badssl.com", crate::CertificateProblem::SelfSigned), ("untrusted-root.badssl.com", crate::CertificateProblem::UnknownIssuer)] {
                assert!(matches!(crate::net::Conn::open(&site(host)).await.err(), Some(Error::Certificate(c)) if c.problem == problem), "{host}");
            }
        });
    }
}
