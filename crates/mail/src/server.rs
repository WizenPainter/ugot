//! A person's own Ugot Server, which runs Proton Mail Bridge: getting in, signing in to Proton there, and its devices.
//! `server/src/api.rs` has the other end. Nobody sees or types a password for a device: the server makes one for each and Ugot keeps it.
//!
//! In the Keychain, apart from each other: the key that manages the server, and the password that only gets mail.
//! What the settings know of a server is no secret: where it is, and which of its devices this is.

use crate::{discover, hosts, one_line, trust::Judge, BridgeServer, Engine, Error, Login, Refused, Result, Shared};
use futures_util::{stream::FuturesUnordered, StreamExt};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
use ugot_core::{Account, Endpoint, ServerSettings};
use url::Url;
use zeroize::Zeroizing;

const SERVERS: &str = "own_servers";
/// Where the page of each server was found last, by its name.
const PAGES: &str = "own_pages";
const MOST: usize = 256 << 10;
/// For most of what is asked.
const BRIEF: Duration = Duration::from_secs(20);
/// Proton takes its time over a sign-in, and the server waits a minute for it.
const LONG: Duration = Duration::from_secs(90);

/// A server that was asked who it is.
#[derive(Clone, Debug)]
pub struct Found {
    /// As a person says it: `bridge.example.com`.
    pub name: String,
    /// Where it is asked: `https://bridge.example.com`.
    pub at: String,
    pub mail: BridgeServer,
    /// Whether it can do all this. If not, `why` says what is there instead, and only a device password from its page helps.
    pub able: bool,
    pub why: String,
    /// Whether somebody manages it already. If not, it wants its setup code.
    pub owned: bool,
    /// From the link that was pasted.
    pub code: Option<Zeroizing<String>>,
    /// Ugot has a key for it.
    pub known: bool,
}

/// What the settings keep of a server.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Kept { at: String, /// Which of its devices this is.
    id: String, /// Where its mail is, by which an account is known to be on it.
    host: String, manages: bool }

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Device { pub id: String, pub name: String, #[serde(default)] pub created: i64, #[serde(default)] pub used: Option<i64>, /// This one here.
    #[serde(default)] pub you: bool, #[serde(default)] pub manages: bool,
    /// Cut off, but the server could not write that down yet.
    #[serde(default)] pub removing: bool }

/// Where the sign-in to Proton is.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Step { #[default] Start, Working, Code, Mailbox,
    /// Proton wants to see a person, on this page of its own.
    Human(String) }

/// How a server is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Now {
    /// Bridge runs there.
    pub up: bool,
    pub bridge: String,
    /// A newer Bridge, and whether Proton insists on it.
    pub update: Option<(String, bool)>,
    pub step: Step,
    pub user: String,
    pub trouble: Option<String>,
    pub offline: bool,
    pub signed_in: bool,
    /// The account is there, but Proton has signed it out.
    pub signed_out: bool,
    pub addresses: Vec<String>,
    /// How much of the mail has come from Proton, from 0 to 1, while it comes for the first time.
    pub sync: Option<f64>,
    pub devices: Vec<Device>,
    /// Somebody else could manage it too.
    pub others: bool,
}

/// What the person does for the sign-in to Proton.
pub enum Do { Login { user: String, password: Zeroizing<String>, /// After Proton's check.
        human: bool }, Code(String), Mailbox(Zeroizing<String>), Cancel, SignOut }

/// A way in for another device.
#[derive(Clone, Debug, Deserialize)]
pub struct Invitation { pub code: String, pub link: String, pub seconds: u64 }

/// What this computer is called, by which the server lists it.
pub fn computer_name() -> String {
    #[cfg(target_os = "macos")]
    let name = {
        use system_configuration::{core_foundation::{base::TCFType, string::{CFString, CFStringRef}}, sys::dynamic_store_copy_specific::SCDynamicStoreCopyComputerName};
        // SAFETY: both may be null, and what comes back is ours to release.
        let s = unsafe { SCDynamicStoreCopyComputerName(std::ptr::null(), std::ptr::null_mut()) } as CFStringRef;
        // SAFETY: not null, and nobody else releases it.
        (!s.is_null()).then(|| unsafe { CFString::wrap_under_create_rule(s) }.to_string()).unwrap_or_default()
    };
    #[cfg(windows)]
    let name = std::env::var("COMPUTERNAME").unwrap_or_default();
    #[cfg(not(any(target_os = "macos", windows)))]
    let name = std::fs::read_to_string("/etc/hostname").unwrap_or_default();
    Some(crate::pair::plain_name(&name)).filter(|n| !n.is_empty()).unwrap_or_else(|| crate::pair::this_computer().into())
}

fn key_of(at: &str) -> String { format!("server:{at}") }
/// The password for mail, until an account has it.
fn waiting(at: &str) -> String { format!("server:{at}:mail") }

/// Where a server is, without the way to talk to it.
pub fn place(at: &str) -> &str { at.split_once("://").map_or(at, |a| a.1) }

/// As `read` writes it.
fn at_port(scheme: &str, name: &str, port: u16) -> String { if scheme == "https" && port == 443 { format!("https://{name}") } else { format!("{scheme}://{name}:{port}") } }

/// Ports of mail, which people know better than that of a page.
const MAIL: [u16; 8] = [25, 143, 465, 587, 993, 995, 1025, 1143];
/// What a person types or pastes: a name, or the link from the server with its code. The address, the name and the code.
fn read(typed: &str) -> Option<(String, String, Option<Zeroizing<String>>)> {
    let typed = typed.trim();
    let (place, code) = match typed.split_once('#') { Some((p, c)) => (p, Some(c)), None => (typed, None) };
    let (name, near) = discover::server_name(place)?;
    let code = code.map(|c| c.trim().to_string()).filter(|c| (8..=64).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')).map(Zeroizing::new);
    // A link says a port on purpose. In what people paste otherwise it can be that of the mail, where nobody answers this.
    let web = if place.contains("://") { place.to_string() } else { format!("https://{place}") };
    let port = Url::parse(&web).ok().filter(|u| u.scheme() == "https").and_then(|u| u.port()).filter(|p| code.is_some() || !MAIL.contains(p));
    let at = match (near, port) { (Some(p), _) => format!("http://{name}:{p}"), (_, Some(p)) => format!("https://{name}:{p}"), _ => format!("https://{name}") };
    Some((at, name, code))
}
/// Whether a link the system hands over, or a code on a screen, is that of a server.
pub fn is_link(s: &str) -> bool { s.trim().starts_with("https://") && read(s).is_some_and(|r| r.2.is_some()) }

/// In the person's language. A word this Ugot does not know comes with the server's own sentence.
fn explain(kind: &str, text: &str) -> String {
    match kind {
        "blocked" => t!("Too many failed tries. The server lets nobody in from here for 15 minutes.").into(),
        "wrong_code" => t!("That code is not right, or it was used already. Each code works once.").into(),
        "wrong_password" | "no_key" => t!("The server does not know this device any more. Connect it again with a new code.").into(),
        "not_saved" => t!("The device is cut off now, but the server could not write that down, so it would come back after a restart. Is the server’s disk full?").into(),
        "full" => t!("There are 50 devices on this server already. Remove one first.").into(),
        "bridge_down" => t!("Proton Mail Bridge is not running on the server. It starts again by itself, so try again in a minute.").into(),
        "key_store" => t!("The server cannot keep Proton’s keys safe, so it does not sign in. Its README says what to do.").into(),
        "other_account" => t!("Another Proton account is on this server. One server is for one account.").into(),
        "busy" => t!("The step before is still running. Wait a moment.").into(),
        "strange_check" => t!("Proton asked for a check that Ugot does not know.").into(),
        "security_key" => t!("This account only takes a security key as the second step. Add an authenticator app in Proton’s settings, then try again.").into(),
        "password" => t!("Proton did not accept this name and password.").into(),
        "free" => t!("Proton Mail Bridge only works with a paid Proton plan.").into(),
        "connection" => t!("The server cannot reach Proton right now. Try again in a few minutes.").into(),
        "code" => t!("That code was not right. Try the next one.").into(),
        "mailbox" => t!("That was not the mailbox password.").into(),
        "check" => t!("Proton did not accept the check. Sign in again to get a new one.").into(),
        "unfinished" => t!("The sign-in was not finished. Start again.").into(),
        "signed_out" => t!("Proton ended the sign-in on the server. Sign in again.").into(),
        "lost_track" => t!("Bridge lost track of your mailbox. Sign out of Proton on the server, then sign in again.").into(),
        _ if text.is_empty() => t!("The server did not do it.").into(),
        _ => t!("The server says: {}", one_line(text, 300)),
    }
}

/// Proton's own page and nothing else: it is opened in the browser.
fn proton_page(u: &str) -> Option<String> {
    let u = Url::parse(u).ok().filter(|u| u.scheme() == "https" && u.port().is_none() && u.username().is_empty() && u.password().is_none())?;
    u.host_str().is_some_and(|h| h == "proton.me" || h.ends_with(".proton.me")).then(|| u.to_string())
}

fn read_now(v: &Value) -> Now {
    let text = |v: &Value, max| v.as_str().map(|s| one_line(s, max)).unwrap_or_default();
    let (b, p) = (&v["bridge"], &v["proton"]);
    let mut trouble = p["trouble"]["kind"].as_str().map(|k| explain(k, p["trouble"]["text"].as_str().unwrap_or_default()));
    let step = match p["step"].as_str() {
        Some("working") => Step::Working, Some("code") => Step::Code, Some("mailbox") => Step::Mailbox,
        Some("human") => match p["check"].as_str().and_then(proton_page) { Some(u) => Step::Human(u), None => { trouble = Some(explain("strange_check", "")); Step::Start } },
        _ => Step::Start,
    };
    let signed_in = p["signed_in"] == true;
    let mut devices: Vec<Device> = v["devices"].as_array().into_iter().flatten().take(200).filter_map(|d| Device::deserialize(d).ok()).collect();
    for d in &mut devices { d.name = crate::pair::plain_name(&d.name) }
    Now {
        up: b["up"] == true, bridge: text(&b["version"], 40), update: b["update"]["version"].as_str().map(|n| (one_line(n, 40), b["update"]["needed"] == true)),
        step, user: text(&p["user"], 200), trouble, offline: p["offline"] == true, signed_in, signed_out: !signed_in && p["known"] == true,
        addresses: p["addresses"].as_array().into_iter().flatten().take(200).filter_map(|a| a.as_str()).map(str::to_lowercase).filter(|a| ugot_core::actions::valid_email(a)).collect(),
        sync: p["sync"].as_f64().filter(|s| (0. ..=1.).contains(s)), devices, others: v["others"] == true,
    }
}

/// One question. The certificate has to be valid, and the server cannot send Ugot elsewhere with its password.
async fn ask<T: DeserializeOwned>(at: &str, key: Option<&str>, path: &str, body: Option<Value>, patience: Duration) -> Result<T> {
    let here = Url::parse(at).ok().and_then(|u| u.host_str().map(hosts::is_here)).unwrap_or(false);
    let judge = Judge::new(at.trim_start_matches("https://"), None)?;
    let http = reqwest::Client::builder().tls_backend_preconfigured(judge.config()?).https_only(!here).redirect(reqwest::redirect::Policy::none()).no_proxy().connect_timeout(Duration::from_secs(10)).timeout(patience).build().map_err(|e| Error::Server(e.to_string()))?;
    let url = format!("{at}/api/v1/{path}");
    let mut r = match body { Some(b) => http.post(url).header("Content-Type", "application/json").body(b.to_string()), None => http.get(url) };
    if let Some(k) = key { r = r.bearer_auth(k) }
    let away = || Error::Network(t!("The server does not answer. Is it running, and is this computer in the same network, such as Tailscale?").into());
    let mut a = r.send().await.map_err(|_| judge.objection().unwrap_or_else(away))?;
    let (status, mut all) = (a.status().as_u16(), Zeroizing::new(vec![]));
    while let Some(c) = a.chunk().await.map_err(|_| away())? {
        all.extend_from_slice(&c);
        if all.len() > MOST { return Err(Error::Server(t!("the server sent more than Ugot accepts").into())) }
    }
    let strange = || Error::Server(t!("The server gave an answer that Ugot does not understand. One of the two may need an update.").into());
    if status == 200 { return serde_json::from_slice(&all).map_err(|_| strange()) }
    let v: Value = serde_json::from_slice(&all).map_err(|_| if status >= 500 { away() } else { strange() })?;
    let kind = v["error"].as_str().unwrap_or_default();
    let said = explain(kind, v["text"].as_str().unwrap_or_default());
    Err(match kind { "no_key" | "wrong_password" | "wrong_code" => Error::SignIn(said), "blocked" | "busy" => Error::Busy(said), _ => Error::Server(said) })
}

/// What answers where the page of a server could be.
#[derive(Debug)]
enum There { Card(discover::Known), Other,
    /// Its certificate does not count, so it can be anybody.
    Unproven, Nobody }

/// Asks for the card of a server at one place. Nothing but the name goes out, and nobody can send Ugot elsewhere.
async fn look(at: &str, name: &str) -> There {
    let ask = async {
        let judge = Judge::new(name, None).ok()?;
        let http = reqwest::Client::builder().tls_backend_preconfigured(judge.config().ok()?).https_only(!hosts::is_here(name)).redirect(reqwest::redirect::Policy::none()).no_proxy().timeout(discover::PATIENCE).build().ok()?;
        let mut a = match http.get(format!("{at}/.well-known/ugot-server.json")).send().await {
            Ok(a) => a,
            Err(_) if judge.objection().is_some() => return Some(There::Unproven),
            Err(_) => {
                // Something may be there that speaks otherwise.
                let u = Url::parse(at).ok()?;
                let there = tokio::time::timeout(Duration::from_secs(1), tokio::net::TcpStream::connect((u.host_str()?.trim_matches(['[', ']']), u.port_or_known_default()?))).await;
                return Some(if matches!(there, Ok(Ok(_))) { There::Other } else { There::Nobody })
            }
        };
        let (fine, mut all) = (a.status() == 200, vec![]);
        while let Ok(Some(c)) = a.chunk().await {
            all.extend_from_slice(&c);
            if all.len() > discover::MAX_CARD { return Some(There::Other) }
        }
        Some(if fine { discover::read_card(&all, name).map_or(There::Other, There::Card) } else { There::Other })
    };
    ask.await.unwrap_or(There::Nobody)
}
#[cfg(test)]
pub(crate) async fn mail_at(at: &str, name: &str) -> Endpoint { match look(at, name).await { There::Card(k) => k, _ => discover::usual(name) }.mail.incoming }

/// The place where the server is, or else the one that says most about why it is not found.
struct Place { at: String, there: There }
impl Place {
    fn able(&self) -> bool { matches!(&self.there, There::Card(k) if k.able) }
    fn weight(&self) -> u8 { match &self.there { There::Card(k) if k.able => 4, There::Card(_) => 3, There::Other => 2, There::Unproven => 1, There::Nobody => 0 } }
    fn why(&self) -> String {
        let place = place(&self.at);
        match self.there {
            There::Card(_) => t!("The Ugot Server at {place} is an older version that cannot do this yet. Update it first."),
            There::Other => t!("Something else answers at {place}, not a Ugot Server. If the server’s page is at another port, paste its whole link here."),
            There::Unproven => t!("Ugot cannot tell whether your server is at {place}, because the certificate there is not valid. If its page is at another port, paste its whole link here."),
            There::Nobody => t!("The server does not answer. Is it running, and is this computer in the same network, such as Tailscale?").into(),
        }
    }
}
/// Looks at all these places at once. An earlier one counts more, but nobody waits long for it once a later one has the server.
async fn search(places: Vec<String>, name: &str, right: impl Fn(&discover::Known) -> bool) -> Place {
    const GRACE: Duration = Duration::from_millis(700);
    let mut open: FuturesUnordered<_> = places.iter().enumerate().map(|(i, at)| async move { (i, look(at, name).await) }).collect();
    let mut best: Option<(usize, Place)> = None;
    let mut end = None;
    loop {
        let next = match end { Some(e) => tokio::time::timeout_at(e, open.next()).await.unwrap_or(None), None => open.next().await };
        let Some((i, mut there)) = next else { break };
        // Another server at the same name, with other mail.
        if matches!(&there, There::Card(k) if !right(k)) { there = There::Other }
        let p = Place { at: places[i].clone(), there };
        if best.as_ref().is_none_or(|(j, b)| (p.weight(), *j) > (b.weight(), i)) { best = Some((i, p)) }
        if let Some((0, b)) = &best { if b.able() { break } }
        if end.is_none() && best.as_ref().is_some_and(|b| b.1.able()) { end = Some(tokio::time::Instant::now() + GRACE) }
    }
    best.map_or_else(|| Place { at: format!("https://{name}"), there: There::Nobody }, |b| b.1)
}
/// Asks the mail server, whose certificate counts as it does for mail, at which port the page is. It needs no sign-in for that.
async fn told(mail: &Endpoint) -> Option<u16> {
    tokio::time::timeout(discover::PATIENCE, async { crate::imap::Imap::reach(mail).await.ok()?.page_port().await }).await.ok()?
}

#[derive(Deserialize)]
struct Joined { id: String, #[serde(default)] password: Option<Zeroizing<String>>, #[serde(default)] key: Option<Zeroizing<String>>, #[serde(default)] addresses: Vec<String> }
#[derive(Deserialize)]
struct Made { password: Zeroizing<String> }

impl Shared {
    fn servers(&self) -> Vec<Kept> { self.store.setting(SERVERS).ok().flatten().unwrap_or_default() }
    fn keep_server(&self, k: Kept) -> Result<()> {
        let mut all = self.servers();
        all.retain(|o| o.at != k.at);
        all.push(k);
        Ok(self.store.set_setting(SERVERS, &all)?)
    }
    fn pages(&self) -> std::collections::BTreeMap<String, String> { self.store.setting(PAGES).ok().flatten().unwrap_or_default() }
    /// Finds the page of the server at `name`: at the places that somebody named, where it was last time, and at the usual ports.
    async fn find_page(&self, name: &str, named: Vec<String>, right: impl Fn(&discover::Known) -> bool) -> Place {
        let scheme = if hosts::is_here(name) { "http" } else { "https" };
        let mut places = named;
        places.extend(self.pages().remove(name));
        places.extend(self.config.pages.iter().map(|p| at_port(scheme, name, *p)));
        let mut seen = std::collections::HashSet::new();
        places.retain(|p| seen.insert(p.clone()));
        let p = search(places, name, right).await;
        self.keep_page(name, &p);
        p
    }
    fn keep_page(&self, name: &str, p: &Place) {
        let mut all = self.pages();
        if p.able() && all.get(name) != Some(&p.at) { all.insert(name.into(), p.at.clone()); let _ = self.store.set_setting(PAGES, &all); }
    }
    fn server_of(&self, a: &Account) -> Option<Kept> { self.servers().into_iter().find(|k| a.settings.bridge && k.host == a.settings.incoming.host) }
    fn server_key(&self, at: &str) -> Result<Zeroizing<String>> {
        tokio::task::block_in_place(|| self.secrets.get(&key_of(at)))?.map(Zeroizing::new).ok_or_else(|| Error::SignIn(explain("no_key", "")))
    }

    /// Asks a server for a password for another device.
    pub(crate) async fn password_for(&self, at: &str, device: &str) -> Result<Zeroizing<String>> {
        ask::<Made>(at, Some(&self.server_key(at)?), "devices", Some(json!({ "name": device })), Duration::from_secs(10)).await.map(|m| m.password)
    }
    /// Where the server of this account is asked, if this computer may manage it.
    pub(crate) fn server_at(&self, a: &Account) -> Option<String> { self.server_of(a).filter(|k| k.manages).map(|k| k.at) }

    /// The last account on a server is gone, and with it all that Ugot has of the server. The server forgets this device too, unless
    /// nobody else could manage it then, or it may not ask for that, or the server does not answer. The name of a server that still has it.
    pub(crate) async fn leave_server(&self, a: &Account) -> Option<String> {
        let kin = |o: &Account| o.id != a.id && o.settings.bridge && o.settings.incoming.host == a.settings.incoming.host;
        let mut pages = self.pages();
        if a.settings.bridge && !self.store.accounts().unwrap_or_default().iter().any(kin) && pages.remove(&a.settings.incoming.host).is_some() { let _ = self.store.set_setting(PAGES, &pages); }
        let k = self.server_of(a)?;
        if self.store.accounts().unwrap_or_default().iter().any(|o| o.id != a.id && o.settings.bridge && o.settings.incoming.host == k.host) { return None }
        let mut gone = false;
        if let (true, Ok(key)) = (k.manages, self.server_key(&k.at)) {
            let now = ask::<Value>(&k.at, Some(&key), "server", None, Duration::from_secs(5)).await.map(|v| read_now(&v));
            if now.is_ok_and(|n| n.others) { gone = ask::<Value>(&k.at, Some(&key), "devices/remove", Some(json!({ "id": k.id })), Duration::from_secs(5)).await.is_ok() }
        }
        let mut all = self.servers();
        all.retain(|o| o.at != k.at);
        let _ = self.store.set_setting(SERVERS, &all);
        let _ = tokio::task::block_in_place(|| self.secrets.delete(&key_of(&k.at)).and(self.secrets.delete(&waiting(&k.at))));
        (!gone).then(|| place(&k.at).to_string())
    }
}

impl Engine {
    /// Asks a server who it is. Only its own name goes out.
    pub async fn find_server(&self, typed: String) -> Result<Found> {
        let shared = self.inner.shared.clone();
        self.spawn(async move {
            let (at, name, code) = read(&typed).ok_or_else(|| Error::Invalid(t!("Enter the name of the server, such as bridge.example.com, or paste its link").into()))?;
            let place = if code.is_some() {
                // The link says where it is, and its code is for nobody else.
                let there = look(&at, &name).await;
                Place { at, there }
            } else {
                let mut named: Vec<String> = shared.servers().into_iter().map(|k| k.at).filter(|k| place(k).split(':').next() == Some(&name)).collect();
                // What was typed, unless that is only the usual place.
                if at != format!("https://{name}") { named.insert(0, at) }
                let p = shared.find_page(&name, named, |_| true).await;
                // Its page can be at any port. The mail server knows.
                let kin = shared.store.accounts()?.into_iter().find(|a| a.settings.bridge && a.settings.incoming.host == name).map(|a| a.settings.incoming);
                let mail = kin.or_else(|| (!hosts::is_here(&name)).then(|| discover::usual(&name).mail.incoming));
                match mail { Some(m) if !p.able() => match told(&m).await {
                    Some(port) => { let q = search(vec![at_port(if hosts::is_here(&name) { "http" } else { "https" }, &name, port)], &name, |_| true).await; shared.keep_page(&name, &q); if q.weight() > p.weight() { q } else { p } }
                    None => p,
                }, _ => p }
            };
            let (able, why) = (place.able(), if place.able() { String::new() } else { place.why() });
            let card = match place.there { There::Card(k) => k, _ => discover::usual(&name) };
            let known = shared.servers().iter().any(|k| k.at == place.at && k.manages) && shared.server_key(&place.at).is_ok();
            Ok(Found { mail: card.mail, able, why, owned: card.owned, name, at: place.at, code, known })
        }).await
    }

    /// Makes this computer a device of the server, with a code from it. Says which addresses are there. Runs to completion even if the
    /// future is dropped, because the code works only once.
    /// Says too whether this computer may manage the server from now on.
    pub async fn join_server(&self, to: &Found, code: String, device: String) -> Result<(Vec<String>, bool)> {
        let (shared, to) = (self.inner.shared.clone(), to.clone());
        let mut task = self.spawn(async move { join(&shared, &to, &code, &device, None).await });
        task.keep = true;
        task.await
    }

    /// Lets a computer that gets its mail there already manage the server too. Its password for mail stays the same.
    pub async fn manage_server(&self, a: &Account, code: String, device: String) -> Result<()> {
        let (shared, a) = (self.inner.shared.clone(), a.clone());
        let mut task = self.spawn(async move {
            let mail = &a.settings.incoming;
            // A pasted link says where the server is. Otherwise the mail server says it, or it is looked for. The code goes only to a
            // server that says it has this very mail.
            let (name, code, found) = match read(&code) {
                Some((at, name, Some(c))) if code.contains("://") => { let there = look(&at, &name).await; (name, c, Place { at, there }) }
                _ => {
                    let (_, name, _) = read(&mail.host).ok_or_else(|| Error::Invalid(explain("", "")))?;
                    let scheme = if hosts::is_here(&name) { "http" } else { "https" };
                    let named = told(mail).await.map(|p| at_port(scheme, &name, p)).into_iter().collect();
                    let found = shared.find_page(&name, named, |k| k.mail.incoming.host == mail.host && k.mail.incoming.port == mail.port).await;
                    (name, Zeroizing::new(code), found)
                }
            };
            let (able, why) = (found.able(), found.why());
            let There::Card(card) = found.there else { return Err(Error::Server(why)) };
            if !able { return Err(Error::Server(why)) }
            if card.mail.incoming.host != mail.host { return Err(Error::Invalid(t!("That is the link of another server.").into())) }
            let to = Found { name, at: found.at, mail: card.mail, able, why: String::new(), owned: card.owned, code: None, known: false };
            let password = Zeroizing::new(shared.password(&a)?);
            join(&shared, &to, &code, &device, Some(password)).await.map(drop)
        });
        task.keep = true;
        task.await
    }

    /// Where the server of this account is asked, if this computer may manage it.
    pub fn manages(&self, a: &Account) -> Option<String> { self.inner.shared.server_at(a) }

    /// Whether this computer is a device of a Ugot Server for this account, also of one on this very computer.
    pub fn is_device(&self, a: &Account) -> bool { self.inner.shared.server_of(a).is_some() }

    pub async fn server_now(&self, at: String) -> Result<Now> {
        let shared = self.inner.shared.clone();
        self.spawn(async move { ask::<Value>(&at, Some(&shared.server_key(&at)?), "server", None, BRIEF).await.map(|v| read_now(&v)) }).await
    }

    /// A step of the sign-in to Proton. The password goes to the server and is neither stored nor logged here.
    pub async fn server_do(&self, at: String, what: Do) -> Result<Now> {
        let shared = self.inner.shared.clone();
        let mut task = self.spawn(async move {
            let body = match &what {
                Do::Login { user, password, human } => json!({ "step": "login", "user": user, "secret": password.as_str(), "human": human }),
                Do::Code(c) => json!({ "step": "code", "secret": c }),
                Do::Mailbox(p) => json!({ "step": "mailbox", "secret": p.as_str() }),
                Do::Cancel => json!({ "step": "cancel" }),
                Do::SignOut => json!({ "step": "remove" }),
            };
            ask::<Value>(&at, Some(&shared.server_key(&at)?), "proton", Some(body), LONG).await.map(|v| read_now(&v))
        });
        // Whoever closes the window still wants to have cancelled.
        task.keep = true;
        task.await
    }

    /// The account on this server, with the password that this device got.
    pub async fn add_from_server(&self, to: &Found, email: String, name: String, trusted: [Option<String>; 2]) -> Result<Account, Refused> {
        let other = |e| Refused { other: Some(e), ..Refused::default() };
        let (shared, at, address) = (self.inner.shared.clone(), to.at.clone(), email.trim().to_lowercase());
        let password = self.spawn(async move {
            if let Some(p) = tokio::task::block_in_place(|| shared.secrets.get(&waiting(&at)))? { return Ok(p) }
            // Another address on a server that is here already, or a second try.
            let host = shared.servers().into_iter().find(|k| k.at == at).map(|k| k.host);
            let kin = shared.store.accounts()?.into_iter().filter(|a| a.settings.bridge && Some(&a.settings.incoming.host) == host.as_ref()).min_by_key(|a| a.email != address);
            if let Some(Ok(p)) = kin.map(|a| shared.password(&a)) { return Ok(p) }
            let made = shared.password_for(&at, &computer_name()).await?;
            tokio::task::block_in_place(|| shared.secrets.set(&waiting(&at), &made))?;
            Ok(made.to_string())
        }).await.map_err(other)?;
        let [i, o] = trusted;
        let end = |e: &ugot_core::Endpoint, t: Option<String>| ugot_core::Endpoint { trusted: t.filter(|_| hosts::is_here(&e.host)), ..e.clone() };
        let settings = ServerSettings { bridge: true, ..ServerSettings::imap(end(&to.mail.incoming, i), end(&to.mail.outgoing, o), email.trim()) };
        let a = self.add_account(Login { email, name, password, outgoing_password: None, settings }).await?;
        let (shared, at) = (self.inner.shared.clone(), to.at.clone());
        let _ = self.spawn(async move { Ok(tokio::task::block_in_place(|| shared.secrets.delete(&waiting(&at)))?) }).await;
        Ok(a)
    }

    /// A code for a device that is not at hand, or whose camera cannot see this screen.
    pub async fn invite_device(&self, at: String, manages: bool) -> Result<Invitation> {
        let shared = self.inner.shared.clone();
        self.spawn(async move {
            let i: Invitation = ask(&at, Some(&shared.server_key(&at)?), "invites", Some(json!({ "manages": manages })), BRIEF).await?;
            // It goes on the screen as text and as a picture.
            if i.link.len() > 300 || !i.link.is_ascii() || i.code.len() > 40 || !i.code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') { return Err(Error::Server(explain("", ""))) }
            Ok(Invitation { seconds: i.seconds.min(3600), ..i })
        }).await
    }

    /// It gets no mail from then on, and neither sees nor changes the server.
    pub async fn remove_device(&self, at: String, id: String) -> Result<()> {
        let shared = self.inner.shared.clone();
        self.spawn(async move { ask::<Value>(&at, Some(&shared.server_key(&at)?), "devices/remove", Some(json!({ "id": id })), BRIEF).await.map(drop) }).await
    }
}

async fn join(shared: &Arc<Shared>, to: &Found, code: &str, device: &str, password: Option<Zeroizing<String>>) -> Result<(Vec<String>, bool)> {
    let device = Some(crate::pair::plain_name(device)).filter(|n| !n.is_empty()).unwrap_or_else(|| crate::pair::this_computer().into());
    let here = password.is_some();
    let j: Joined = ask(&to.at, None, "join", Some(json!({ "code": code, "name": device, "password": password.as_ref().map(|p| p.as_str()) })), Duration::from_secs(45)).await?;
    if here && j.key.is_none() { return Err(Error::Invalid(t!("That code only lets a device get mail. Make one that also lets it manage the server.").into())) }
    if !here && j.password.is_none() { return Err(Error::Server(explain("", ""))) }
    tokio::task::block_in_place(|| {
        match &j.key { Some(k) => shared.secrets.set(&key_of(&to.at), k)?, None => shared.secrets.delete(&key_of(&to.at))? }
        if let Some(p) = &j.password { shared.secrets.set(&waiting(&to.at), p)? }
        Ok::<_, Error>(())
    })?;
    shared.keep_server(Kept { at: to.at.clone(), id: j.id, host: to.mail.incoming.host.clone(), manages: j.key.is_some() })?;
    // The server counts on a key only once it was used. That it hears of it is enough.
    if let Some(k) = &j.key { let _ = ask::<Value>(&to.at, Some(k), "server", None, Duration::from_secs(3)).await; }
    Ok((j.addresses.iter().take(200).map(|a| a.to_lowercase()).filter(|a| ugot_core::actions::valid_email(a)).collect(), j.key.is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers each connection with this, over plain HTTP, and keeps what it was asked.
    async fn page(status: &str, body: String) -> (u16, Arc<std::sync::Mutex<String>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (port, seen, answer) = (l.local_addr().unwrap().port(), Arc::new(std::sync::Mutex::new(String::new())), format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()));
        let kept = seen.clone();
        tokio::spawn(async move { while let Ok((mut c, _)) = l.accept().await { let mut b = vec![0; 4096]; let n = c.read(&mut b).await.unwrap_or(0); *kept.lock().unwrap() += &String::from_utf8_lossy(&b[..n]); let _ = c.write_all(answer.as_bytes()).await; } });
        (port, seen)
    }
    fn free() -> u16 { std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port() }
    fn card(mail: u16, api: &str) -> String { format!(r#"{{"ugot_server":1,"imap":{{"host":"127.0.0.1","port":{mail}}},"smtp":{{"host":"127.0.0.1","port":2}},"api":{api},"owned":true}}"#) }

    #[test]
    fn the_page_is_found_at_another_port_and_nothing_is_called_old_that_is_not() {
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap().block_on(async {
            let at = |p: u16| format!("http://127.0.0.1:{p}");
            let (other, _) = page("404 Not Found", "404 page not found".into()).await;
            let (wrong, _) = page("200 OK", card(7, "[1]")).await;
            let (old, _) = page("200 OK", card(1, "[]")).await;
            let (right, seen) = page("200 OK", card(1, "[1]")).await;
            // Takes connections and says nothing.
            let mute = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mute = mute.local_addr().map(|a| (mute, a.port())).unwrap();
            let nobody = free();
            let mine = |k: &discover::Known| k.mail.incoming.port == 1;
            let go = async |ports: &[u16]| search(ports.iter().map(|p| at(*p)).collect(), "127.0.0.1", mine).await;
            let began = std::time::Instant::now();
            let p = go(&[other, mute.1, nobody, wrong, old, right]).await;
            assert!(p.able() && p.at == at(right) && began.elapsed() < Duration::from_secs(3), "{} {:?}", p.at, began.elapsed());
            assert!(seen.lock().unwrap().starts_with("GET /.well-known/ugot-server.json"));
            let why = async |ports: &[u16]| go(ports).await.why();
            assert!(why(&[other, nobody]).await.starts_with(&format!("Something else answers at 127.0.0.1:{other}")));
            assert!(why(&[nobody, wrong]).await.starts_with(&format!("Something else answers at 127.0.0.1:{wrong}")), "a server with other mail is not this one");
            assert!(why(&[nobody]).await.starts_with("The server does not answer"));
            assert!(why(&[other, old, nobody]).await.starts_with(&format!("The Ugot Server at 127.0.0.1:{old} is an older version")));
        });
    }

    #[test]
    fn a_name_or_a_link() {
        let r = |s: &str| read(s).map(|(at, name, code)| (at, name, code.map(|c| c.to_string())));
        let s = String::from;
        assert_eq!(r(" bridge.example.com "), Some((s("https://bridge.example.com"), s("bridge.example.com"), None)));
        assert_eq!(r("https://Bridge.example.com/#abcd-efgh"), Some((s("https://bridge.example.com"), s("bridge.example.com"), Some(s("abcd-efgh")))));
        assert_eq!(r("https://bridge.example.com:8443/#abcd-efgh").unwrap().0, "https://bridge.example.com:8443");
        for own in ["https://bridge.example.com:8443/", "bridge.example.com:8443"] { assert_eq!(r(own).unwrap().0, "https://bridge.example.com:8443") }
        for mail in ["bridge.example.com:993", "https://bridge.example.com:465/", "http://bridge.example.com:8080/", "bridge.example.com:443"] { assert_eq!(r(mail).unwrap().0, "https://bridge.example.com", "{mail}") }
        assert_eq!(r("http://127.0.0.1:8080/#abcd-efgh").unwrap().0, "http://127.0.0.1:8080");
        // Never without encryption to another computer.
        assert_eq!(r("http://bridge.example.com/#abcd-efgh").unwrap().0, "https://bridge.example.com");
        for bad in ["https://bridge.example.com/#<script>", "https://bridge.example.com/#", "bridge.example.com/#short"] { assert_eq!(r(bad).unwrap().2, None, "{bad}") }
        for bad in ["", "#abcd-efgh", "192.168.1.2", "me@example.com"] { assert!(r(bad).is_none(), "{bad}") }
        assert!(is_link("https://bridge.example.com/#abcd-efgh") && !is_link("https://bridge.example.com") && !is_link("http://bridge.example.com/#abcd-efgh") && !is_link("ugot://pair?v=1#abcd-efgh"));
    }

    #[test]
    fn only_protons_own_page_is_opened() {
        assert!(proton_page("https://verify.proton.me/?methods=captcha&token=x").is_some());
        for bad in ["http://verify.proton.me/", "https://proton.me.example.com/", "https://notproton.me/", "https://verify.proton.me:8443/", "https://a@verify.proton.me/", "file:///etc/passwd", "javascript:1", ""] { assert_eq!(proton_page(bad), None, "{bad}") }
    }

    #[test]
    fn what_a_server_says_is_only_text() {
        let all = json!({ "bridge": { "up": true, "version": "3\n1", "update": { "version": "4", "needed": true } }, "devices": [{ "id": "a", "name": "Al\u{202e}ex\nPhone", "you": true }, { "id": 5 }, "x"], "others": true,
            "proton": { "step": "human", "check": "https://evil.example/", "user": "me", "trouble": { "kind": "new_word", "text": "a\r\nb" }, "signed_in": false, "known": true, "addresses": ["ME@example.com", "nonsense", 3], "sync": 7 } });
        let n = read_now(&all);
        assert_eq!((n.up, n.bridge.as_str(), n.update), (true, "3 1", Some(("4".into(), true))));
        assert_eq!((n.step, n.sync, n.signed_out, n.addresses), (Step::Start, None, true, vec!["me@example.com".to_string()]));
        assert_eq!((n.devices.len(), n.devices[0].name.as_str(), n.devices[0].you), (1, "Alex Phone", true));
        assert!(n.trouble.unwrap().contains("a check"));
        for odd in [json!(null), json!([]), json!({ "proton": 1, "devices": {} })] { assert_eq!(read_now(&odd), Now::default()) }
        assert_eq!(explain("new_word", "a\r\nb"), "The server says: a b");
    }
}
