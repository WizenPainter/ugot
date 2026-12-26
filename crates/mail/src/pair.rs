//! Setting up a phone from a computer that has the accounts already: the computer shows a QR code, the phone scans it.
//! Both ends are here. The two talk to each other directly; no server of anybody's is involved.
//!
//! # The code, version 1
//!
//! `ugot://pair?v=1&a=192.168.1.5,100.101.102.103&p=50123#<secret>`
//!
//! - `v`: the version of all that follows. A reader refuses one it does not know.
//! - `a`: where the computer listens: private IPv4 addresses, those of Tailscale (100.64.0.0/10) among them. At most [`MOST_ADDRESSES`].
//! - `p`: the port, the same at every address.
//! - `#`: 256 random bits as base64url without padding, made for this one time.
//!
//! No account, no name and no password is in it. Whoever scans it can knock, and nothing more: see "Both agree".
//!
//! # The connection
//!
//! TCP, then `Noise_NNpsk0_25519_ChaChaPoly_SHA256` (noiseprotocol.org) with the phone as the initiator, the secret as the
//! pre-shared key and `ugot-pair/1` as the prologue. Both prove that way that they know the secret, and what is recorded cannot be
//! read later, not even with the code. Every Noise message goes with its length before it, as two bytes, big end first.
//! The two handshake messages have empty payloads, so they are exactly [`FIRST`] bytes long.
//!
//! After that every Noise message holds one byte, 1 if more of the same text follows and 0 if not, and then a piece of JSON.
//!
//! | from | JSON | |
//! |---|---|---|
//! | computer | `{"Hello":{"name":"Mac","commit":[…32]}}` | SHA-256 of `ugot-pair/1 commit`, the handshake hash and the computer's nonce |
//! | phone | `{"Hello":{"name":"iPhone","nonce":[…32]}}` | |
//! | computer | `{"Open":{"nonce":[…32]}}` | the phone checks it against `commit` |
//! | computer | `"Refused"`, or `{"Accounts":[…]}` with [`Parcel`]s | once the person has decided, on the computer |
//! | phone | `{"Took":{"added":3,"already":1,"refused":0}}` | |
//!
//! Fields a reader does not know are passed over. Anything that changes what is above needs a new version.
//!
//! # Both agree
//!
//! Both show six digits, from SHA-256 of `ugot-pair/1 code`, the handshake hash, the computer's nonce and the phone's. Someone who saw
//! the code and stands between the two would have two connections, and so two different numbers. The computer binds itself to
//! its nonce before it sees the phone's, so nobody can try nonces until the numbers happen to match: one guess in a million.
//! Nothing about any account leaves the computer before the person there has compared the numbers and allowed it.
//!
//! # Limits
//!
//! The computer listens for [`Limits::listen`] at most and for one phone. After [`Limits::wrong`] tries without the right secret it stops.
//! Nothing of this is ever logged.

use crate::{hosts, one_line, Engine, Error, Result, Shared, Task};
use base64::{prelude::BASE64_URL_SAFE_NO_PAD, Engine as _};
use futures_util::{stream::FuturesUnordered, StreamExt};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{net::{IpAddr, Ipv4Addr, SocketAddr}, sync::Arc, time::{Duration, Instant}};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream}, sync::{mpsc, oneshot}, task::JoinSet, time::{sleep, sleep_until, timeout}};
use ugot_core::{actions::valid_email, Account, AuthKind, NewAccount, Protocol, Provider, Security, ServerSettings};
use zeroize::Zeroizing;

/// The version of the code and of all that is said after it.
pub const VERSION: u32 = 1;
pub const MOST_ADDRESSES: usize = 6;
/// The length of either handshake message: a public key and an authenticator.
pub const FIRST: usize = 48;
const NOISE: &str = "Noise_NNpsk0_25519_ChaChaPoly_SHA256";
const PROLOGUE: &[u8] = b"ugot-pair/1";
/// What one Noise message carries at most, and what one text may be: greetings are short, accounts bring signatures.
const PIECE: usize = 16 << 10;
const SMALL: usize = 4 << 10;
const LARGE: usize = 4 << 20;
const MOST_ACCOUNTS: usize = 200;
const LONGEST_SIGNATURE: usize = 256 << 10;
/// Phones being greeted at the same time. One phone comes once per address.
const AT_ONCE: usize = 12;

type Secret = Zeroizing<[u8; 32]>;
type Password = Zeroizing<String>;

/// How long each part may take.
#[derive(Debug, Clone, Copy)]
pub struct Limits { pub listen: Duration, pub greeting: Duration, pub answer: Duration, pub transfer: Duration, pub wrong: usize }
impl Default for Limits {
    fn default() -> Self { Self { listen: Duration::from_secs(120), greeting: Duration::from_secs(5), answer: Duration::from_secs(60), transfer: Duration::from_secs(30), wrong: 5 } }
}

// ---------------------------------------------------------------- what goes over

/// How much of an account the phone can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// All of it, with its password.
    Whole,
    /// All but the sign-in at Google or Microsoft: the phone asks for that. Why, see [`way`].
    SignIn,
    /// On a server with Proton Mail Bridge the password belongs to one device. The phone gets its own if this computer manages the server
    /// ([`Engine::manages`]). Otherwise the one of this computer goes along, but only if the person wants that.
    OwnPassword,
    /// Its server is this computer itself, which the phone cannot reach. `bridge` if that is Proton Mail Bridge, which can also run on a server.
    Stays { bridge: bool },
}
/// A refresh token is not copied. Google wants a registration of its own for every platform, and a token only works with the one it was made for
/// (developers.google.com/identity/protocols/oauth2/policies). Microsoft would take the same one from two devices, since it does not revoke
/// the old one on renewal (learn.microsoft.com/entra/identity-platform/refresh-tokens), but counts a token that
/// turns up in another place as a sign that it was stolen (learn.microsoft.com/entra/id-protection/concept-identity-protection-risks).
/// With a sign-in of its own, a lost phone can also be shut out alone.
pub fn way(a: &Account) -> Way {
    let s = &a.settings;
    if hosts::is_here(&s.incoming.host) || s.protocol != Protocol::Jmap && hosts::is_here(&s.outgoing.host) { return Way::Stays { bridge: s.bridge || hosts::of(&a.email, s).is_some_and(hosts::Host::is_bridge) } }
    if a.auth == AuthKind::OAuth { Way::SignIn } else if s.bridge { Way::OwnPassword } else { Way::Whole }
}
/// Whether its server is only reached from the same network, so that the phone gets no mail elsewhere.
pub fn only_nearby(a: &Account) -> bool {
    let near = |h: &str| h.parse::<IpAddr>().map_or_else(|_| !h.contains('.') || h.to_lowercase().ends_with(".local"), |i| match i { IpAddr::V4(i) => is_near(i), IpAddr::V6(i) => i.is_unique_local() || i.is_unicast_link_local() });
    near(&a.settings.incoming.host) || a.settings.protocol != Protocol::Jmap && near(&a.settings.outgoing.host)
}

/// One account on its way.
#[derive(Serialize, Deserialize)]
pub struct Parcel {
    pub email: String,
    #[serde(default)] pub name: String,
    /// What the person calls it, and the path of its group.
    #[serde(default)] pub label: String,
    #[serde(default)] pub group: String,
    #[serde(default)] pub signature: String,
    pub provider: Provider,
    pub auth: AuthKind,
    pub settings: ServerSettings,
    /// Missing if the phone has to ask for it.
    #[serde(default, skip_serializing_if = "Option::is_none")] password: Option<Password>,
    #[serde(default, skip_serializing_if = "Option::is_none")] outgoing_password: Option<Password>,
}
impl Parcel {
    fn is_sound(&self) -> bool {
        let short = |s: &str| s.len() <= 1000;
        let server = |e: &ugot_core::Endpoint| !e.host.is_empty() && short(&e.host) && e.security != Security::None && !hosts::is_here(&e.host);
        let s = &self.settings;
        valid_email(&self.email) && [&self.email, &self.name, &self.label, &self.group, &s.username].into_iter().all(|t| short(t)) && self.signature.len() <= LONGEST_SIGNATURE
            && server(&s.incoming) && (s.protocol == Protocol::Jmap || server(&s.outgoing)) && (self.auth == AuthKind::Password || self.provider != Provider::Imap)
            && s.jmap_url.as_ref().is_none_or(|u| short(u) && u.starts_with("https://"))
    }
}

#[derive(Serialize, Deserialize)]
enum FromComputer { Hello { name: String, commit: [u8; 32] }, Open { nonce: [u8; 32] }, Refused, Accounts(Vec<Parcel>) }
#[derive(Serialize, Deserialize)]
enum FromPhone { Hello { name: String, nonce: [u8; 32] }, Took(Took) }
/// What the phone did with the accounts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Took { pub added: usize, /// It had these before, and kept them as they were.
    pub already: usize, /// It could not store these.
    pub refused: usize }

// ---------------------------------------------------------------- the code

struct Invitation { addresses: Vec<Ipv4Addr>, port: u16, secret: Secret }

fn is_tailscale(i: Ipv4Addr) -> bool { let [a, b, ..] = i.octets(); a == 100 && (64..128).contains(&b) }
fn is_near(i: Ipv4Addr) -> bool { i.is_private() || is_tailscale(i) }

impl Invitation {
    fn link(&self) -> Zeroizing<String> {
        let at = self.addresses.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(",");
        let secret = Zeroizing::new(BASE64_URL_SAFE_NO_PAD.encode(*self.secret));
        // In one go, so that no shorter piece of it is left behind in memory.
        Zeroizing::new(["ugot://pair?v=1&a=", &at, "&p=", &self.port.to_string(), "#", &secret].concat())
    }
    fn read(link: &str) -> Result<Self> {
        let bad = || Error::Invalid(t!("This is not a code from Ugot. On your computer, open Settings, then Accounts, then “Set up your phone”.").into());
        let rest = link.trim().strip_prefix("ugot://pair").filter(|r| r.len() < 400).ok_or_else(bad)?;
        let (query, secret) = rest.trim_start_matches('/').strip_prefix('?').and_then(|r| r.split_once('#')).ok_or_else(bad)?;
        let of = |key: &str| query.split('&').filter_map(|p| p.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| v);
        match of("v").and_then(|v| v.parse::<u32>().ok()) {
            Some(VERSION) => {}
            Some(v) if v > VERSION => return Err(Error::Invalid(t!("This code comes from a newer Ugot. Update Ugot on this phone, then scan it again.").into())),
            _ => return Err(bad()),
        }
        // A code sends this phone only to its own network, never to a server somewhere.
        let addresses = of("a").ok_or_else(bad)?.split(',').map(|a| a.parse::<Ipv4Addr>().ok().filter(|a| is_near(*a) || a.is_loopback())).collect::<Option<Vec<_>>>().filter(|a| !a.is_empty() && a.len() <= MOST_ADDRESSES).ok_or_else(bad)?;
        let port = of("p").and_then(|p| p.parse().ok()).filter(|p| *p > 0).ok_or_else(bad)?;
        let bytes = Zeroizing::new(BASE64_URL_SAFE_NO_PAD.decode(secret).map_err(|_| bad())?);
        let mut secret = Secret::default();
        if bytes.len() != secret.len() { return Err(bad()) }
        secret.copy_from_slice(&bytes);
        Ok(Self { addresses, port, secret })
    }
}
/// Whether a link the system hands over is such a code.
pub fn is_code(link: &str) -> bool { link.trim().starts_with("ugot://pair") }

/// Where a phone may find this computer, the likely ones first: Wi-Fi and cable, Tailscale, then networks of virtual machines.
fn addresses() -> Vec<Ipv4Addr> {
    let mut all: Vec<(u8, Ipv4Addr)> = if_addrs::get_if_addrs().unwrap_or_default().into_iter().filter_map(|i| match i.ip() {
        IpAddr::V4(a) if is_near(a) => {
            let name = i.name.to_lowercase();
            let made_up = ["bridge", "br-", "docker", "veth", "vmnet", "vboxnet", "virbr", "vethernet"].iter().any(|p| name.starts_with(p));
            Some((if made_up { 2 } else { is_tailscale(a) as u8 }, a))
        }
        _ => None,
    }).collect();
    all.sort();
    all.dedup_by_key(|a| a.1);
    all.into_iter().map(|a| a.1).take(MOST_ADDRESSES).collect()
}

fn random() -> Result<[u8; 32]> { let mut b = [0; 32]; getrandom::fill(&mut b).map_err(|e| Error::Invalid(e.to_string()))?; Ok(b) }

// ---------------------------------------------------------------- the connection

/// Why a greeting led to nothing.
#[derive(Debug)]
enum Failed { /// The other end went away, or was never there.
    Gone, /// It does not know the secret, or does not keep to the rules.
    Wrong }
impl From<std::io::Error> for Failed { fn from(_: std::io::Error) -> Self { Self::Gone } }
impl From<snow::Error> for Failed { fn from(_: snow::Error) -> Self { Self::Wrong } }
type Met<T> = std::result::Result<T, Failed>;

struct Channel { tcp: TcpStream, noise: snow::TransportState, hash: [u8; 32] }

async fn send_frame(tcp: &mut TcpStream, data: &[u8]) -> Met<()> {
    let mut out = (data.len() as u16).to_be_bytes().to_vec();
    out.extend_from_slice(data);
    Ok(tcp.write_all(&out).await?)
}
async fn read_frame(tcp: &mut TcpStream, fits: std::ops::RangeInclusive<usize>) -> Met<Vec<u8>> {
    let n = tcp.read_u16().await? as usize;
    if !fits.contains(&n) { return Err(Failed::Wrong) }
    let mut b = vec![0; n];
    tcp.read_exact(&mut b).await?;
    Ok(b)
}

struct Size(usize);
impl std::io::Write for Size {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> { self.0 += b.len(); Ok(b.len()) }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}

impl Channel {
    async fn open(mut tcp: TcpStream, secret: &Secret, phone: bool) -> Met<Self> {
        let _ = tcp.set_nodelay(true);
        let b = snow::Builder::new(NOISE.parse()?).prologue(PROLOGUE)?.psk(0, secret)?;
        let mut h = if phone { b.build_initiator()? } else { b.build_responder()? };
        let mut out = [0; FIRST];
        // A state that failed is never used again: any error here ends the connection.
        for writes in [phone, !phone] {
            if writes { let n = h.write_message(&[], &mut out)?; send_frame(&mut tcp, &out[..n]).await?; }
            else { let m = read_frame(&mut tcp, FIRST..=FIRST).await?; h.read_message(&m, &mut out)?; }
        }
        let hash = h.get_handshake_hash().try_into().map_err(|_| Failed::Wrong)?;
        Ok(Self { tcp, noise: h.into_transport_mode()?, hash })
    }
    async fn say(&mut self, what: &impl Serialize) -> Met<()> {
        // Measured first, so that growing leaves no copies in memory.
        let mut size = Size(0);
        serde_json::to_writer(&mut size, what).map_err(|_| Failed::Wrong)?;
        let mut text = Zeroizing::new(Vec::with_capacity(size.0));
        serde_json::to_writer(&mut *text, what).map_err(|_| Failed::Wrong)?;
        let mut plain = Zeroizing::new(Vec::with_capacity(PIECE + 1));
        let mut sealed = vec![0; PIECE + 1 + 16];
        let mut rest = text.chunks(PIECE).peekable();
        while let Some(piece) = rest.next() {
            plain.clear();
            plain.push(rest.peek().is_some() as u8);
            plain.extend_from_slice(piece);
            let n = self.noise.write_message(&plain, &mut sealed)?;
            send_frame(&mut self.tcp, &sealed[..n]).await?;
        }
        Ok(())
    }
    async fn hear<T: DeserializeOwned>(&mut self, max: usize) -> Met<T> {
        // Never longer than this, so it never moves.
        let mut text = Zeroizing::new(Vec::with_capacity(max));
        let mut plain = Zeroizing::new(vec![0; PIECE + 1 + 16]);
        loop {
            let sealed = read_frame(&mut self.tcp, 17..=PIECE + 1 + 16).await?;
            let n = self.noise.read_message(&sealed, &mut plain)?;
            if text.len() + n - 1 > max || plain[0] > 1 { return Err(Failed::Wrong) }
            text.extend_from_slice(&plain[1..n]);
            match plain[0] { 0 => break, _ if n == 1 => return Err(Failed::Wrong), _ => {} }
        }
        serde_json::from_slice(&text).map_err(|_| Failed::Wrong)
    }
    fn digest(&self, what: &str, parts: &[&[u8; 32]]) -> [u8; 32] {
        let mut h = Sha256::new();
        for p in [PROLOGUE, b" ", what.as_bytes(), &self.hash] { h.update(p); }
        for p in parts { h.update(p); }
        h.finalize().into()
    }
    fn code(&self, computer: &[u8; 32], phone: &[u8; 32]) -> String {
        let d = self.digest("code", &[computer, phone]);
        let n = u64::from_be_bytes(d[..8].try_into().unwrap_or_default()) % 1_000_000;
        format!("{:03} {:03}", n / 1000, n % 1000)
    }
}

/// A name from the other end, safe to show: one short line that cannot turn the text around it.
pub(crate) fn plain_name(s: &str) -> String {
    let s: String = s.chars().filter(|c| !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')).collect();
    one_line(&s, 40)
}
pub(crate) fn this_computer() -> &'static str { match std::env::consts::OS { "macos" => "Mac", "windows" => "Windows", "linux" => "Linux", _ => "Ugot" } }

// ---------------------------------------------------------------- the computer

/// An account that is to go over. `password` has a say only for [`Way::OwnPassword`], and only if the phone cannot get one of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chosen { pub account: i64, pub password: bool }

/// What happens while the code is on the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// A phone that knows the code is there. Show both and ask; then [`Answer::give`]. The code on the screen is used up.
    Asks { phone: String, code: String },
    /// The server of these addresses did not make a password for the phone, which asks for one now.
    Without(Vec<String>),
    /// The accounts are there.
    Done(Took),
    Ended(End),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End { /// No phone came in time.
    Nobody, /// Too many tries without the right secret.
    Attempts, /// Nobody answered the question on the computer.
    Unanswered, /// The person refused.
    Refused, /// The phone went away before anything was sent.
    Gone, /// The accounts were sent, but the phone never said that it has them.
    Unsure }

/// An open invitation. Once [`Steps`] is dropped the port is closed and everything ends.
pub struct Offer {
    /// What the QR code holds.
    pub link: Zeroizing<String>,
    /// When it stops listening.
    pub until: Instant,
    pub steps: Steps,
    pub answer: Answer,
}
pub struct Steps { from: mpsc::Receiver<Step>, _task: Task<()> }
impl Steps {
    /// The next thing to show. `None` after the last one, which is [`Step::Done`] or [`Step::Ended`].
    pub async fn next(&mut self) -> Option<Step> { self.from.recv().await }
}
/// What the person decides after [`Step::Asks`]. Dropping it refuses.
pub struct Answer(oneshot::Sender<bool>);
impl Answer { pub fn give(self, allow: bool) { let _ = self.0.send(allow); } }

impl Engine {
    /// Listens for a phone. The accounts' passwords stay in the Keychain until the person allows it.
    pub fn offer(&self, chosen: Vec<Chosen>) -> Result<Offer> { self.offer_at(addresses(), chosen, Limits::default()) }

    #[doc(hidden)]
    pub fn offer_at(&self, at: Vec<Ipv4Addr>, chosen: Vec<Chosen>, limits: Limits) -> Result<Offer> {
        if at.is_empty() { return Err(Error::Network(t!("This computer is in no network that a phone could reach it in. Connect it to the same Wi-Fi as your phone, then try again.").into())) }
        let (listeners, port) = bind(&at).map_err(|e| Error::Network(t!("Ugot could not listen for your phone: {e}")))?;
        let secret = Zeroizing::new(random()?);
        let link = Invitation { addresses: at, port, secret: secret.clone() }.link();
        let (tell, from) = mpsc::channel(4);
        let (answer, answered) = oneshot::channel();
        let until = Instant::now() + limits.listen;
        let shared = self.inner.shared.clone();
        let task = self.spawn(async move {
            let last = match host(shared, listeners, secret, chosen, until, limits, &tell, answered).await { Ok(t) => Step::Done(t), Err(e) => Step::Ended(e) };
            let _ = tell.send(last).await;
            Ok(())
        });
        Ok(Offer { link, until, steps: Steps { from, _task: task }, answer: Answer(answer) })
    }
}

/// The same free port at every address. Not at all addresses there are: some may lead to the open internet.
fn bind(at: &[Ipv4Addr]) -> std::io::Result<(Vec<std::net::TcpListener>, u16)> {
    let mut tries = 0;
    loop {
        tries += 1;
        let first = std::net::TcpListener::bind((at[0], 0))?;
        let port = first.local_addr()?.port();
        let rest = at[1..].iter().map(|a| std::net::TcpListener::bind((*a, port))).collect::<std::io::Result<Vec<_>>>();
        match rest {
            Ok(r) => { let all: Vec<_> = std::iter::once(first).chain(r).collect(); for l in &all { l.set_nonblocking(true)?; } return Ok((all, port)) }
            Err(e) if tries >= 20 => return Err(e),
            Err(_) => {}
        }
    }
}

struct Guest { channel: Channel, phone: String, code: String }

async fn greet(tcp: TcpStream, secret: Secret) -> Met<Guest> {
    let mut channel = Channel::open(tcp, &secret, false).await?;
    let nonce = random().map_err(|_| Failed::Gone)?;
    channel.say(&FromComputer::Hello { name: this_computer().into(), commit: channel.digest("commit", &[&nonce]) }).await?;
    // Only who knows the secret gets this far: the first handshake message could be a recording.
    let FromPhone::Hello { name, nonce: theirs } = channel.hear(SMALL).await? else { return Err(Failed::Wrong) };
    channel.say(&FromComputer::Open { nonce }).await?;
    Ok(Guest { code: channel.code(&nonce, &theirs), channel, phone: Some(plain_name(&name)).filter(|n| !n.is_empty()).unwrap_or_else(|| "?".into()) })
}

/// Waits for the first phone that knows the secret. The port is closed when this returns.
async fn wait_for_phone(listeners: Vec<std::net::TcpListener>, secret: Secret, until: Instant, limits: Limits) -> std::result::Result<Guest, End> {
    let (found, mut knocks) = mpsc::channel(AT_ONCE);
    let mut doors = JoinSet::new();
    for l in listeners {
        let Ok(l) = TcpListener::from_std(l) else { continue };
        let found = found.clone();
        doors.spawn(async move { loop { match l.accept().await { Ok((s, _)) => if found.send(s).await.is_err() { return }, Err(_) => sleep(Duration::from_millis(100)).await } } });
    }
    let (mut greeting, mut wrong) = (JoinSet::new(), 0);
    loop {
        tokio::select! {
            _ = sleep_until(until.into()) => return Err(End::Nobody),
            Some(tcp) = knocks.recv(), if greeting.len() < AT_ONCE => { greeting.spawn(timeout(limits.greeting, greet(tcp, secret.clone()))); }
            Some(done) = greeting.join_next(), if !greeting.is_empty() => match done {
                Ok(Ok(Ok(guest))) => return Ok(guest),
                Ok(Ok(Err(Failed::Wrong))) => { wrong += 1; if wrong >= limits.wrong { return Err(End::Attempts) } }
                _ => {}
            },
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn host(shared: Arc<Shared>, listeners: Vec<std::net::TcpListener>, secret: Secret, chosen: Vec<Chosen>, until: Instant, limits: Limits, tell: &mpsc::Sender<Step>, answered: oneshot::Receiver<bool>) -> std::result::Result<Took, End> {
    let Guest { mut channel, phone, code } = wait_for_phone(listeners, secret, until, limits).await?;
    let _ = tell.send(Step::Asks { phone: phone.clone(), code }).await;
    let mut nothing = [0];
    let allowed = tokio::select! {
        a = answered => a.unwrap_or(false),
        _ = sleep(limits.answer) => { let _ = timeout(limits.greeting, channel.say(&FromComputer::Refused)).await; return Err(End::Unanswered) }
        // The phone has nothing to say now, so this is its end.
        _ = channel.tcp.peek(&mut nothing) => return Err(End::Gone),
    };
    if !allowed { let _ = timeout(limits.greeting, channel.say(&FromComputer::Refused)).await; return Err(End::Refused) }
    let own = own_passwords(&shared, &chosen, &phone).await;
    let without: Vec<String> = own.iter().filter(|o| o.2.is_none()).map(|o| o.1.clone()).collect();
    if !without.is_empty() { let _ = tell.send(Step::Without(without)).await; }
    let parcels = tokio::task::block_in_place(|| pack(&shared, &chosen, &own));
    // From the first byte on it can have arrived.
    match timeout(limits.transfer, async { channel.say(&FromComputer::Accounts(parcels)).await?; channel.hear::<FromPhone>(SMALL).await }).await {
        Ok(Ok(FromPhone::Took(t))) => Ok(t),
        _ => Err(End::Unsure),
    }
}

/// For each account on a server that this computer manages, its address and a password that the server made for this phone. One the phone
/// never uses the server forgets after a day, so nothing has to be taken back if the phone goes away now.
async fn own_passwords(shared: &Shared, chosen: &[Chosen], phone: &str) -> Vec<(i64, String, Option<Password>)> {
    let (mut servers, mut all): (Vec<(String, Option<Password>)>, Vec<_>) = Default::default();
    for a in shared.store.accounts().unwrap_or_default() {
        if way(&a) != Way::OwnPassword || !chosen.iter().any(|c| c.account == a.id) { continue }
        let Some(at) = shared.server_at(&a) else { continue };
        // Addresses on one server are one device.
        let password = match servers.iter().find(|s| s.0 == at) { Some(s) => s.1.clone(), None => {
            let p = shared.password_for(&at, phone).await.ok();
            servers.push((at, p.clone()));
            p
        } };
        all.push((a.id, a.email, password));
    }
    all
}

/// The accounts with their passwords. One whose password cannot be read goes without it, and the phone asks for it.
fn pack(shared: &Shared, chosen: &[Chosen], own: &[(i64, String, Option<Password>)]) -> Vec<Parcel> {
    let secret = |key: &str| shared.secrets.get(key).ok().flatten().map(Zeroizing::new);
    // Signatures with pictures in them can be large. One that does not fit stays here.
    let mut room = LARGE / 4;
    let all = shared.store.accounts().unwrap_or_default();
    all.into_iter().filter_map(|a| {
        let c = chosen.iter().find(|c| c.account == a.id)?;
        let with = match way(&a) { Way::Whole => true, Way::OwnPassword => c.password, Way::SignIn => false, Way::Stays { .. } => return None };
        let (password, outgoing_password) = if let Some(o) = own.iter().find(|o| o.0 == a.id) { (o.2.clone(), None) } else if with { (secret(&a.secret_key()), secret(&a.outgoing_secret_key())) } else { (None, None) };
        let signature = if a.signature.len() <= room.min(LONGEST_SIGNATURE) { room -= a.signature.len(); a.signature } else { String::new() };
        // The registration belongs to a sign-in that stays here.
        let settings = ServerSettings { client: None, ..a.settings };
        Some(Parcel { email: a.email, name: a.name, label: a.label, group: a.group, signature, provider: a.provider, auth: a.auth, settings, password, outgoing_password })
    }).take(MOST_ACCOUNTS).collect()
}

// ---------------------------------------------------------------- the phone

/// The phone has reached the computer. Show the number and wait for [`Visit::finish`]. Dropping it hangs up.
pub struct Visit {
    /// Six digits, as `123 456`, that must be the same on the computer.
    pub code: String,
    /// What kind of computer it says it is: `Mac`, `Windows` or `Linux`.
    pub computer: String,
    task: Task<Arrived>,
}
/// What came. The accounts are stored and their passwords are in the Keychain.
#[derive(Debug, Default)]
pub struct Arrived {
    /// These get their mail already.
    pub ready: Vec<Account>,
    /// These wait for a sign-in in the browser: [`Engine::begin_oauth_again`] with each, one after another.
    pub sign_in: Vec<Account>,
    /// These wait for a password: ask for it and hand it to [`Engine::add_account`] with the account's own settings.
    pub password: Vec<Account>,
    /// The phone had these addresses before. Nothing about them was changed.
    pub already: Vec<String>,
    /// These could not be stored.
    pub refused: Vec<String>,
}
impl Visit {
    /// Waits until the person decides on the computer, then stores what comes.
    pub async fn finish(self) -> Result<Arrived> { self.task.await }
}

fn lost() -> Error { Error::Network(t!("The connection to your computer was lost. Show a new code there and scan it.").into()) }

impl Engine {
    /// The phone's part: goes to the computer that shows this code. `phone` is the name the computer shows.
    pub async fn visit(&self, link: &str, phone: &str) -> Result<Visit> { self.visit_within(link, phone, Limits::default()).await }

    #[doc(hidden)]
    pub async fn visit_within(&self, link: &str, phone: &str, limits: Limits) -> Result<Visit> {
        let to = Invitation::read(link)?;
        let me = plain_name(phone);
        let (mut channel, computer, code) = self.spawn(async move { timeout(limits.greeting * 2, arrive(to, me, limits)).await.unwrap_or_else(|_| Err(lost())) }).await?;
        let shared = self.inner.shared.clone();
        let task = self.spawn(async move {
            // The person at the computer needs their time, and the accounts theirs.
            let parcels = match timeout(limits.answer + limits.transfer, channel.hear(LARGE)).await {
                Ok(Ok(FromComputer::Accounts(p))) => p,
                Ok(Ok(FromComputer::Refused)) => return Err(Error::Invalid(t!("It was not allowed on the computer. Nothing was sent.").into())),
                _ => return Err(lost()),
            };
            let mut all = Arrived::default();
            for (n, p) in parcels.into_iter().enumerate() {
                let (email, has_password, oauth) = (one_line(&p.email, 200), p.password.is_some(), p.auth == AuthKind::OAuth);
                match if n < MOST_ACCOUNTS { shared.adopt(p).await } else { Err(lost()) } {
                    Ok(None) => all.already.push(email),
                    Ok(Some(a)) => if oauth { &mut all.sign_in } else if has_password { &mut all.ready } else { &mut all.password }.push(a),
                    Err(_) => all.refused.push(email),
                }
            }
            let took = Took { added: all.ready.len() + all.sign_in.len() + all.password.len(), already: all.already.len(), refused: all.refused.len() };
            // They are here, whether or not the computer hears of it.
            let _ = timeout(limits.greeting, channel.say(&FromPhone::Took(took))).await;
            Ok(all)
        });
        Ok(Visit { code, computer, task })
    }
}

/// Knocks at every address at once and stays with the first computer that knows the secret.
async fn arrive(to: Invitation, me: String, limits: Limits) -> Result<(Channel, String, String)> {
    let mut knocks: FuturesUnordered<_> = to.addresses.iter().map(|a| {
        let (at, secret) = (SocketAddr::from((*a, to.port)), &to.secret);
        async move { timeout(limits.greeting, async { Channel::open(TcpStream::connect(at).await?, secret, true).await }).await.unwrap_or(Err(Failed::Gone)) }
    }).collect();
    let mut channel = loop {
        match knocks.next().await {
            Some(Ok(c)) => break c,
            Some(Err(_)) => {}
            None => return Err(Error::Network(t!("Your computer did not answer. Is the code still on its screen, and are both in the same Wi-Fi? Guest networks often keep devices apart. A firewall on the computer can also be in the way: it has to let Ugot accept connections.").into())),
        }
    };
    drop(knocks);
    let strange = |f| match f { Failed::Gone => lost(), Failed::Wrong => Error::Invalid(t!("The other end did not behave like Ugot on your computer. Nothing was taken over.").into()) };
    let (name, commit) = match channel.hear(SMALL).await.map_err(strange)? { FromComputer::Hello { name, commit } => (name, commit), _ => return Err(strange(Failed::Wrong)) };
    let mine = random()?;
    channel.say(&FromPhone::Hello { name: me, nonce: mine }).await.map_err(strange)?;
    let nonce = match channel.hear(SMALL).await.map_err(strange)? { FromComputer::Open { nonce } if channel.digest("commit", &[&nonce]) == commit => nonce, _ => return Err(strange(Failed::Wrong)) };
    let code = channel.code(&nonce, &mine);
    Ok((channel, plain_name(&name), code))
}

impl Shared {
    /// Stores an account from another device of the same person. `None` if its address is here already.
    async fn adopt(self: &Arc<Self>, mut p: Parcel) -> Result<Option<Account>> {
        p.email = p.email.trim().to_lowercase();
        if !p.is_sound() { return Err(Error::Invalid(t!("That is not an email address").into())) }
        if self.store.accounts()?.iter().any(|a| a.email == p.email) { return Ok(None) }
        hosts::prove_bridge(&mut p.settings);
        p.settings.client = None;
        if p.auth == AuthKind::OAuth { (p.password, p.outgoing_password) = (None, None); }
        let a = self.store.save_account(NewAccount { email: p.email, name: one_line(&p.name, 200), provider: p.provider, auth: p.auth, settings: p.settings })?;
        let kept = (|| {
            self.store.set_account_profile(a.id, &a.name, &p.signature)?;
            self.store.set_account_place(a.id, &p.label, &p.group)?;
            tokio::task::block_in_place(|| {
                // Nothing left from an account that was here once may be taken for its password.
                for (key, secret) in [(a.secret_key(), &p.password), (a.outgoing_secret_key(), &p.outgoing_password)] {
                    match secret { Some(s) => self.secrets.set(&key, s)?, None => self.secrets.delete(&key)? }
                }
                Ok::<_, Error>(())
            })
        })();
        if let Err(e) = kept {
            self.store.delete_account(a.id)?;
            let _ = tokio::task::block_in_place(|| self.secrets.delete(&a.secret_key()).and(self.secrets.delete(&a.outgoing_secret_key())));
            return Err(e);
        }
        self.start_worker(a.id).await;
        Ok(self.store.account(a.id)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;
    use futures_executor::block_on;
    use std::io::{Read, Write};
    use ugot_core::{Endpoint, MemorySecrets, OAuthClient, SecretStore, Store};

    const HOME: Ipv4Addr = Ipv4Addr::LOCALHOST;
    const QUICK: Limits = Limits { listen: Duration::from_secs(20), greeting: Duration::from_secs(3), answer: Duration::from_secs(10), transfer: Duration::from_secs(5), wrong: 5 };

    struct Device { engine: Engine, store: Store, secrets: Arc<MemorySecrets> }
    fn device() -> Device {
        let (store, secrets) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()));
        Device { engine: Engine::start(store.clone(), secrets.clone(), Config::default()).unwrap(), store, secrets }
    }
    fn servers(host: &str) -> ServerSettings { ServerSettings::imap(Endpoint::new(host, 993, Security::Tls), Endpoint::new(host, 465, Security::Tls), "me") }
    impl Device {
        fn has(&self, email: &str, auth: AuthKind, provider: Provider, settings: ServerSettings) -> i64 {
            let a = self.store.save_account(NewAccount { email: email.into(), name: "Alex".into(), provider, auth, settings }).unwrap();
            self.secrets.set(&a.secret_key(), &format!("secret of {email}")).unwrap();
            a.id
        }
        fn simple(&self, email: &str) -> i64 { self.has(email, AuthKind::Password, Provider::Imap, servers("mail.example.invalid")) }
        fn all(&self) -> Vec<Chosen> { self.store.accounts().unwrap().iter().map(|a| Chosen { account: a.id, password: false }).collect() }
        fn offer(&self, limits: Limits) -> Offer { self.engine.offer_at(vec![HOME], self.all(), limits).unwrap() }
        fn secret(&self, key: &str) -> Option<String> { self.secrets.get(key).unwrap() }
    }
    fn asked(s: &mut Steps) -> (String, String) { match block_on(s.next()) { Some(Step::Asks { phone, code }) => (phone, code), other => panic!("{other:?}") } }
    fn at(o: &Offer) -> (std::net::SocketAddr, Secret) { let i = Invitation::read(&o.link).unwrap(); ((HOME, i.port).into(), i.secret) }

    #[test]
    fn the_code_says_where_and_nothing_about_whom() {
        let c = device();
        c.simple("me@example.com");
        let o = c.engine.offer_at(vec![HOME], c.all(), QUICK).unwrap();
        let i = Invitation::read(&o.link).unwrap();
        assert_eq!(i.addresses, [HOME]);
        assert_eq!(*o.link, format!("ugot://pair?v=1&a=127.0.0.1&p={}#{}", i.port, BASE64_URL_SAFE_NO_PAD.encode(*i.secret)));
        assert!(is_code(&o.link) && !is_code("mailto:me@example.com"));
        assert_ne!(*o.link, *c.engine.offer_at(vec![HOME], c.all(), QUICK).unwrap().link);
        assert!(matches!(c.engine.offer_at(vec![], c.all(), QUICK), Err(Error::Network(_))));
    }

    #[test]
    fn only_a_code_from_ugot_is_followed_and_only_into_the_own_network() {
        let key = BASE64_URL_SAFE_NO_PAD.encode([7; 32]);
        let good = format!("ugot://pair?v=1&a=192.168.1.5,100.100.1.2&p=50123#{key}");
        assert_eq!(Invitation::read(&good).unwrap().addresses.len(), 2);
        assert!(Invitation::read(&format!("ugot://pair/?later=x&v=1&a=10.0.0.1&p=1#{key}")).is_ok(), "what is not known is passed over");
        for bad in ["", "ugot://pair", "https://example.com", "ugot://pair?v=1&a=192.168.1.5&p=50123", "ugot://pair?v=1&a=192.168.1.5&p=50123#short"] { assert!(Invitation::read(bad).is_err(), "{bad}"); }
        for bad in ["v=0&a=10.0.0.1&p=1", "a=10.0.0.1&p=1", "v=1&p=1", "v=1&a=10.0.0.1", "v=1&a=10.0.0.1&p=0", "v=1&a=10.0.0.1&p=70000", "v=1&a=&p=1", "v=1&a=mail.example.com&p=1", "v=1&a=93.184.216.34&p=1",
            "v=1&a=10.0.0.1,8.8.8.8&p=1", "v=1&a=169.254.169.254&p=1", "v=1&a=0.0.0.0&p=1", "v=1&a=10.0.0.1,10.0.0.2,10.0.0.3,10.0.0.4,10.0.0.5,10.0.0.6,10.0.0.7&p=1"] {
            assert!(Invitation::read(&format!("ugot://pair?{bad}#{key}")).is_err(), "{bad}");
        }
        assert!(Invitation::read(&format!("ugot://pair?v=1&a={}&p=1#{key}", "10.0.0.1,".repeat(100))).is_err());
        let newer = Invitation::read(&format!("ugot://pair?v=2&a=x#{key}")).err().unwrap().to_string();
        assert!(newer.contains("newer Ugot"), "{newer}");
    }

    #[test]
    fn everything_arrives_that_should_and_nothing_else() {
        let (c, p) = (device(), device());
        let whole = c.simple("whole@example.com");
        c.store.set_account_profile(whole, "Alex Example", "<b>Alex</b>\n\"quoted\"").unwrap();
        c.store.set_account_place(whole, "Studio", "Work/Clients").unwrap();
        c.secrets.set("account:whole@example.com:outgoing", "other password").unwrap();
        c.has("google@example.com", AuthKind::OAuth, Provider::Google, ServerSettings { client: Some(OAuthClient { id: "id".into(), secret: Some("x".into()) }), ..servers("imap.example.invalid") });
        let bridge = ServerSettings { bridge: true, ..servers("bridge.example.invalid") };
        c.has("proton@example.com", AuthKind::Password, Provider::Imap, bridge.clone());
        let sent = c.has("shared@example.com", AuthKind::Password, Provider::Imap, bridge);
        c.has("local@example.com", AuthKind::Password, Provider::Imap, servers("127.0.0.1"));
        c.simple("both@example.com");
        c.simple("unticked@example.com");
        p.has("both@example.com", AuthKind::Password, Provider::Imap, servers("old.example.invalid"));
        // Left over from an account that is gone.
        p.secrets.set("account:proton@example.com", "stale").unwrap();

        let mut chosen = c.all();
        chosen.retain(|x| c.store.account(x.account).unwrap().unwrap().email != "unticked@example.com");
        for x in &mut chosen { x.password = x.account == sent; }
        let mut o = c.engine.offer_at(vec![HOME], chosen, QUICK).unwrap();
        let v = block_on(p.engine.visit(&o.link, "  Alex’s\niPhone\u{202e} ")).unwrap();
        let (phone, code) = asked(&mut o.steps);
        assert_eq!((phone.as_str(), &code, v.computer.as_str()), ("Alex’s iPhone", &v.code, this_computer()));
        assert!(code.len() == 7 && code.chars().enumerate().all(|(i, x)| if i == 3 { x == ' ' } else { x.is_ascii_digit() }), "{code}");
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(p.store.accounts().unwrap().len(), 1, "nothing before it is allowed");
        o.answer.give(true);
        let got = block_on(v.finish()).unwrap();
        assert_eq!(block_on(o.steps.next()), Some(Step::Done(Took { added: 4, already: 1, refused: 0 })));
        assert_eq!(block_on(o.steps.next()), None);

        let emails = |v: &[Account]| v.iter().map(|a| a.email.clone()).collect::<Vec<_>>();
        assert_eq!(emails(&got.ready), ["whole@example.com", "shared@example.com"]);
        assert_eq!((emails(&got.sign_in), emails(&got.password)), (vec!["google@example.com".into()], vec!["proton@example.com".into()]));
        assert_eq!((got.already, got.refused), (vec!["both@example.com".to_string()], vec![]));
        let a = &got.ready[0];
        assert_eq!((a.name.as_str(), a.signature.as_str(), a.label.as_str(), a.group.as_str()), ("Alex Example", "<b>Alex</b>\n\"quoted\"", "Studio", "Work/Clients"));
        assert_eq!(a.settings, c.store.account(whole).unwrap().unwrap().settings);
        assert_eq!(p.secret("account:whole@example.com").as_deref(), Some("secret of whole@example.com"));
        assert_eq!(p.secret("account:whole@example.com:outgoing").as_deref(), Some("other password"));
        assert_eq!(p.secret("account:shared@example.com").as_deref(), Some("secret of shared@example.com"));
        assert_eq!((p.secret("account:google@example.com"), p.secret("account:proton@example.com")), (None, None));
        assert_eq!((got.sign_in[0].provider, got.sign_in[0].auth.clone(), got.sign_in[0].settings.client.as_ref()), (Provider::Google, AuthKind::OAuth, None));
        // The account the phone had is as it was.
        assert_eq!(p.secret("account:both@example.com").as_deref(), Some("secret of both@example.com"));
        assert_eq!(p.store.accounts().unwrap().iter().find(|a| a.email == "both@example.com").unwrap().settings.incoming.host, "old.example.invalid");
        // And the computer still has all of its own.
        assert_eq!((c.store.accounts().unwrap().len(), c.secret("account:google@example.com").as_deref()), (7, Some("secret of google@example.com")));
        // What waits for a sign-in says so, instead of failing somehow.
        let end = Instant::now() + Duration::from_secs(5);
        for id in [got.sign_in[0].id, got.password[0].id] { while p.store.account(id).unwrap().unwrap().status != ugot_core::AccountStatus::SignIn { assert!(Instant::now() < end); std::thread::sleep(Duration::from_millis(20)); } }
    }

    /// A server that manages devices, as far as this needs it: it hears one request and gives this answer.
    fn answers(status: &'static str, body: &'static str, times: usize) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let l = std::net::TcpListener::bind((HOME, 0)).unwrap();
        let at = format!("http://{}", l.local_addr().unwrap());
        (at, std::thread::spawn(move || (0..times).map(|_| {
            let (mut c, _) = l.accept().unwrap();
            let (mut b, mut all) = ([0; 4096], String::new());
            while !all.contains('}') { let n = c.read(&mut b).unwrap(); if n == 0 { break } all += &String::from_utf8_lossy(&b[..n]); }
            write!(c, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            all
        }).collect()))
    }
    #[test]
    fn a_phone_gets_a_password_of_its_own_from_the_server() {
        for works in [true, false] {
            let (c, p) = (device(), device());
            let bridge = ServerSettings { bridge: true, ..servers("bridge.example.invalid") };
            for e in ["me@example.com", "other@example.com"] { c.has(e, AuthKind::Password, Provider::Imap, bridge.clone()); }
            let (at, heard) = if works { answers("200 OK", r#"{"id":"abcd","password":"for-the-phone"}"#, 1) } else { answers("500 Oh", "", 1) };
            c.store.set_setting("own_servers", &serde_json::json!([{ "at": at, "id": "mine", "host": "bridge.example.invalid", "manages": true }])).unwrap();
            c.secrets.set(&format!("server:{at}"), "the-key").unwrap();
            // Even if the person had once chosen to lend the computer's: there is no need.
            let chosen = c.all().into_iter().map(|x| Chosen { password: true, ..x }).collect();
            let mut o = c.engine.offer_at(vec![HOME], chosen, QUICK).unwrap();
            let v = block_on(p.engine.visit(&o.link, "Alex’s iPhone")).unwrap();
            asked(&mut o.steps);
            o.answer.give(true);
            let got = block_on(v.finish()).unwrap();
            let heard = heard.join().unwrap();
            assert!(heard[0].starts_with("POST /api/v1/devices HTTP/1.1") && heard[0].to_lowercase().contains("authorization: bearer the-key") && heard[0].contains("Alex’s iPhone"), "{heard:?}");
            if works {
                assert_eq!(got.ready.len(), 2, "one device, however many addresses");
                assert_eq!(p.secret("account:me@example.com").as_deref(), Some("for-the-phone"));
            } else {
                assert_eq!((got.password.len(), p.secret("account:me@example.com")), (2, None));
                assert_eq!(block_on(o.steps.next()), Some(Step::Without(vec!["me@example.com".into(), "other@example.com".into()])));
            }
            assert!(matches!(block_on(o.steps.next()), Some(Step::Done(Took { added: 2, .. }))));
            assert!(p.secrets.get(&format!("server:{at}")).unwrap().is_none() && p.store.setting::<serde_json::Value>("own_servers").unwrap().is_none(), "the key stays here");
        }
    }

    /// Opens a port to the network for a moment, so it only runs when asked for: `cargo test -p ugot-mail --lib real_addresses -- --ignored`.
    #[test]
    #[ignore]
    fn it_works_at_the_real_addresses_of_this_computer() {
        let (c, p) = (device(), device());
        c.simple("me@example.com");
        let mut o = c.engine.offer(c.all()).unwrap();
        for a in Invitation::read(&o.link).unwrap().addresses {
            println!("listening at {}", if is_tailscale(a) { "Tailscale" } else { "the local network" });
        }
        let v = block_on(p.engine.visit(&o.link, "iPhone")).unwrap();
        assert_eq!(asked(&mut o.steps).1, v.code);
        o.answer.give(true);
        assert_eq!(block_on(v.finish()).unwrap().ready.len(), 1);
    }

    #[test]
    fn a_refusal_sends_nothing() {
        let (c, p) = (device(), device());
        c.simple("me@example.com");
        let mut o = c.offer(QUICK);
        let v = block_on(p.engine.visit(&o.link, "iPhone")).unwrap();
        asked(&mut o.steps);
        o.answer.give(false);
        assert!(block_on(v.finish()).unwrap_err().to_string().contains("not allowed"));
        assert_eq!(block_on(o.steps.next()), Some(Step::Ended(End::Refused)));
        assert!(p.store.accounts().unwrap().is_empty());
    }

    #[test]
    fn time_runs_out_with_nobody_there_and_with_nobody_answering() {
        let (c, p) = (device(), device());
        c.simple("me@example.com");
        let mut o = c.offer(Limits { listen: Duration::from_millis(200), ..QUICK });
        let link = o.link.clone();
        assert_eq!(block_on(o.steps.next()), Some(Step::Ended(End::Nobody)));
        assert!(matches!(block_on(p.engine.visit(&link, "iPhone")), Err(Error::Network(_))), "the port is closed");

        let mut o = c.offer(Limits { answer: Duration::from_millis(200), ..QUICK });
        let v = block_on(p.engine.visit(&o.link, "iPhone")).unwrap();
        asked(&mut o.steps);
        assert_eq!(block_on(o.steps.next()), Some(Step::Ended(End::Unanswered)));
        assert!(block_on(v.finish()).is_err() && p.store.accounts().unwrap().is_empty());
    }

    #[test]
    fn one_phone_only_and_closing_the_page_hangs_up() {
        let (c, p) = (device(), device());
        c.simple("me@example.com");
        let mut o = c.offer(QUICK);
        let v = block_on(p.engine.visit(&o.link, "iPhone")).unwrap();
        asked(&mut o.steps);
        assert!(block_on(p.engine.visit(&o.link, "Second")).is_err());
        drop(o);
        assert!(block_on(v.finish()).is_err() && p.store.accounts().unwrap().is_empty());

        let mut o = c.offer(QUICK);
        let v = block_on(p.engine.visit(&o.link, "iPhone")).unwrap();
        asked(&mut o.steps);
        drop(v);
        assert_eq!(block_on(o.steps.next()), Some(Step::Ended(End::Gone)));

        let o = c.offer(QUICK);
        let (at, _) = at(&o);
        drop(o);
        let end = Instant::now() + Duration::from_secs(3);
        while std::net::TcpStream::connect(at).is_ok() { assert!(Instant::now() < end, "still listening"); std::thread::sleep(Duration::from_millis(20)); }
    }

    #[test]
    fn a_few_tries_without_the_secret_end_it() {
        let (c, p) = (device(), device());
        c.simple("me@example.com");
        let mut o = c.offer(QUICK);
        let i = Invitation::read(&o.link).unwrap();
        // Who only looks whether anything is there does not count.
        for _ in 0..10 { drop(std::net::TcpStream::connect((HOME, i.port)).unwrap()); }
        let wrong = Invitation { addresses: i.addresses.clone(), port: i.port, secret: Zeroizing::new([1; 32]) }.link();
        for _ in 0..2 { assert!(matches!(block_on(p.engine.visit(&wrong, "x")), Err(Error::Network(_)))); }
        for junk in [&b"GET / HTTP/1.1\r\n\r\n"[..], &[0, 48, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48], &[0, 0]] {
            let mut s = std::net::TcpStream::connect((HOME, i.port)).unwrap();
            s.write_all(junk).unwrap();
            assert_eq!(s.read(&mut [0; 8]).unwrap_or(0), 0, "no answer to that");
        }
        assert_eq!(block_on(o.steps.next()), Some(Step::Ended(End::Attempts)));
        assert!(block_on(p.engine.visit(&o.link, "too late")).is_err());
    }

    #[test]
    fn who_keeps_silent_does_not_keep_the_phone_out() {
        let (c, p) = (device(), device());
        c.simple("me@example.com");
        let mut o = c.offer(Limits { greeting: Duration::from_millis(300), ..QUICK });
        let (to, _) = at(&o);
        let silent: Vec<_> = (0..AT_ONCE + 3).map(|_| std::net::TcpStream::connect(to).unwrap()).collect();
        let v = block_on(p.engine.visit(&o.link, "iPhone")).unwrap();
        o.answer.give(true);
        assert_eq!(asked(&mut o.steps).1, v.code);
        assert_eq!(block_on(v.finish()).unwrap().ready.len(), 1);
        drop(silent);
    }

    #[test]
    fn nothing_can_be_read_on_the_way_and_nothing_changed() {
        for spoil in [false, true] {
            let (c, p) = (device(), device());
            c.simple("me@example.com");
            let mut o = c.offer(QUICK);
            let mut i = Invitation::read(&o.link).unwrap();
            let (inside, door) = (i.port, std::net::TcpListener::bind((HOME, 0)).unwrap());
            i.port = door.local_addr().unwrap().port();
            let seen = Arc::new(std::sync::Mutex::new(vec![]));
            let log = seen.clone();
            std::thread::spawn(move || {
                let (a, _) = door.accept().unwrap();
                let b = std::net::TcpStream::connect((HOME, inside)).unwrap();
                let relay = |mut from: std::net::TcpStream, mut to: std::net::TcpStream, log: Arc<std::sync::Mutex<Vec<u8>>>, spoil: bool| std::thread::spawn(move || {
                    let mut b = [0; 4096];
                    while let Ok(n @ 1..) = from.read(&mut b) {
                        // The accounts are the first long thing that comes this way.
                        if spoil && n > 300 { b[n - 1] ^= 1; }
                        log.lock().unwrap().extend_from_slice(&b[..n]);
                        if to.write_all(&b[..n]).is_err() { break }
                    }
                    let _ = to.shutdown(std::net::Shutdown::Both);
                });
                relay(a.try_clone().unwrap(), b.try_clone().unwrap(), log.clone(), false);
                relay(b, a, log, spoil);
            });
            let v = block_on(p.engine.visit(&i.link(), "iPhone")).unwrap();
            asked(&mut o.steps);
            o.answer.give(true);
            let got = block_on(v.finish());
            assert_eq!(got.is_err(), spoil);
            assert_eq!(p.store.accounts().unwrap().len(), !spoil as usize);
            assert_eq!(matches!(block_on(o.steps.next()), Some(Step::Ended(End::Unsure))), spoil);
            let seen = seen.lock().unwrap();
            for word in ["me@example.com", "secret of", "iPhone", "Accounts", "example.invalid"] { assert!(!seen.windows(word.len()).any(|w| w == word.as_bytes()), "{word} in the clear"); }
        }
    }

    /// Somebody who saw the code, on both sides at once.
    #[test]
    fn who_stands_in_between_gives_two_numbers_and_cannot_choose_them() {
        let (c, p) = (device(), device());
        c.simple("me@example.com");
        let mut o = c.offer(QUICK);
        let mut i = Invitation::read(&o.link).unwrap();
        let (inside, secret) = (i.port, i.secret.clone());
        let middle = |lie: bool| {
            let door = std::net::TcpListener::bind((HOME, 0)).unwrap();
            door.set_nonblocking(true).unwrap();
            let (port, secret) = (door.local_addr().unwrap().port(), secret.clone());
            p.engine.inner.handle.spawn(async move {
                let (tcp, _) = TcpListener::from_std(door).unwrap().accept().await.unwrap();
                let mut to_phone = Channel::open(tcp, &secret, false).await.unwrap();
                let nonce = [9; 32];
                to_phone.say(&FromComputer::Hello { name: "Mac".into(), commit: to_phone.digest("commit", &[&nonce]) }).await.unwrap();
                let FromPhone::Hello { .. } = to_phone.hear(SMALL).await.unwrap() else { panic!() };
                // Now that the phone's nonce is known, another one of its own would do.
                to_phone.say(&FromComputer::Open { nonce: if lie { [8; 32] } else { nonce } }).await.unwrap();
                sleep(Duration::from_secs(5)).await;
            });
            port
        };
        i.port = middle(true);
        assert!(block_on(p.engine.visit(&i.link(), "iPhone")).err().unwrap().to_string().contains("did not behave"));
        i.port = middle(false);
        let v = block_on(p.engine.visit(&i.link(), "iPhone")).unwrap();
        i.port = inside;
        let other = block_on(device().engine.visit(&i.link(), "iPhone")).map(|v| v.code).unwrap();
        assert_ne!(asked(&mut o.steps).1, v.code);
        assert_ne!(other, v.code);
    }

    fn parcel(email: &str, settings: ServerSettings) -> Parcel {
        Parcel { email: email.into(), name: String::new(), label: String::new(), group: String::new(), signature: String::new(), provider: Provider::Imap, auth: AuthKind::Password, settings, password: Some(Zeroizing::new("p".into())), outgoing_password: None }
    }
    /// A computer that says what the test wants after the phone was allowed.
    fn odd_computer(p: &Device, say: impl AsyncFnOnce(&mut Channel) + Send + 'static) -> Result<Arrived> where {
        let door = std::net::TcpListener::bind((HOME, 0)).unwrap();
        door.set_nonblocking(true).unwrap();
        let i = Invitation { addresses: vec![HOME], port: door.local_addr().unwrap().port(), secret: Zeroizing::new([3; 32]) };
        let link = i.link();
        std::thread::spawn(move || tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async move {
            let mut g = greet(TcpListener::from_std(door).unwrap().accept().await.unwrap().0, i.secret).await.unwrap();
            say(&mut g.channel).await;
            let _ = timeout(Duration::from_secs(3), g.channel.hear::<FromPhone>(SMALL)).await;
        }));
        block_on(async { p.engine.visit_within(&link, "iPhone", Limits { answer: Duration::from_secs(3), transfer: Duration::from_secs(1), ..QUICK }).await?.finish().await })
    }

    #[test]
    fn a_hostile_computer_gets_nothing_strange_into_the_phone() {
        let p = device();
        let good = || servers("mail.example.invalid");
        let got = odd_computer(&p, async move |c| {
            let plain = |mut s: ServerSettings| { s.incoming.security = Security::None; s };
            let mut all = vec![
                parcel("good@example.com", good()), parcel("GOOD@example.com", good()), parcel("not an address", good()), parcel("here@example.com", servers("127.0.0.1")), parcel("here2@example.com", servers("localhost")),
                parcel("open@example.com", plain(good())), parcel("empty@example.com", servers("")), parcel("http@example.com", ServerSettings { jmap_url: Some("http://example.com".into()), protocol: Protocol::Jmap, ..good() }),
                Parcel { signature: "x".repeat(LONGEST_SIGNATURE + 1), ..parcel("long@example.com", good()) }, Parcel { label: "x".repeat(2000), ..parcel("label@example.com", good()) },
                Parcel { auth: AuthKind::OAuth, ..parcel("oauth@example.com", good()) },
                Parcel { auth: AuthKind::OAuth, provider: Provider::Google, ..parcel("token@example.com", good()) },
            ];
            all.push(parcel("two\nlines@example.com", good()));
            c.say(&FromComputer::Accounts(all)).await.unwrap();
        }).unwrap();
        assert_eq!((got.ready.len(), got.sign_in.len(), got.password.len(), got.already.len(), got.refused.len()), (1, 1, 0, 1, 10), "{:?}", got.refused);
        assert_eq!(p.secret("account:token@example.com"), None, "a token is never taken from elsewhere");
        assert!(got.refused.iter().all(|e| !e.contains('\n')));

        let p = device();
        let many = odd_computer(&p, async |c| c.say(&FromComputer::Accounts((0..MOST_ACCOUNTS + 5).map(|n| Parcel { password: None, ..parcel(&format!("a{n}@example.com"), servers("mail.example.invalid")) }).collect())).await.unwrap()).unwrap();
        assert_eq!((many.password.len(), many.refused.len()), (MOST_ACCOUNTS, 5));
    }

    #[test]
    fn what_is_too_long_endless_or_no_json_ends_the_visit() {
        let p = device();
        assert!(odd_computer(&p, async |c| { let _ = c.say(&FromComputer::Accounts(vec![Parcel { signature: "x".repeat(LARGE + 1), ..parcel("a@example.com", servers("mail.example.invalid")) }])).await; }).is_err());
        let raw = |pieces: Vec<Vec<u8>>| async move |c: &mut Channel| for m in pieces {
            let mut out = vec![0; m.len() + 16];
            let n = c.noise.write_message(&m, &mut out).unwrap();
            if send_frame(&mut c.tcp, &out[..n]).await.is_err() { return }
        };
        for pieces in [vec![b"\0not json".to_vec()], vec![b"\x02{}".to_vec()], vec![vec![1]; 3], vec![b"\0{\"Accounts\":[{\"email\":7}]}".to_vec()], vec![b"\0{\"Hello\":{\"name\":\"\",\"commit\":[]}}".to_vec()], vec![b"\0".iter().copied().chain(b"[".iter().copied().cycle().take(9000)).collect()]] {
            assert!(odd_computer(&p, raw(pieces.clone())).is_err(), "{pieces:?}");
        }
        assert!(odd_computer(&p, async |c| { let _ = c.tcp.write_all(&[0xff; 70_000]).await; }).is_err());
        assert!(p.store.accounts().unwrap().is_empty());
    }

    #[test]
    fn a_hostile_phone_with_the_code_learns_nothing() {
        let c = device();
        c.simple("me@example.com");
        // It talks out of turn, instead of waiting for the person.
        let mut o = c.offer(QUICK);
        let (to, secret) = at(&o);
        let end = c.engine.inner.handle.block_on(async {
            let mut ch = Channel::open(TcpStream::connect(to).await.unwrap(), &secret, true).await.unwrap();
            let FromComputer::Hello { .. } = ch.hear(SMALL).await.unwrap() else { panic!() };
            ch.say(&FromPhone::Hello { name: "x".repeat(300), nonce: [0; 32] }).await.unwrap();
            ch.say(&FromPhone::Took(Took::default())).await.unwrap();
            let (first, second) = (o.steps.next().await, o.steps.next().await);
            assert!(matches!(first, Some(Step::Asks { phone, .. }) if phone.chars().count() == 40));
            second
        });
        assert_eq!(end, Some(Step::Ended(End::Gone)));
        // It greets with something too long.
        let o = c.offer(QUICK);
        let (to, secret) = at(&o);
        c.engine.inner.handle.block_on(async {
            let mut ch = Channel::open(TcpStream::connect(to).await.unwrap(), &secret, true).await.unwrap();
            let FromComputer::Hello { .. } = ch.hear(SMALL).await.unwrap() else { panic!() };
            ch.say(&FromPhone::Hello { name: "x".repeat(SMALL), nonce: [0; 32] }).await.unwrap();
            assert!(ch.hear::<FromComputer>(SMALL).await.is_err());
        });
    }

    #[test]
    fn what_stays_on_the_computer_and_what_works_only_at_home() {
        let c = device();
        let of = |s: ServerSettings, auth| { let id = c.has("x@example.com", auth, Provider::Imap, s); c.store.account(id).unwrap().unwrap() };
        assert_eq!(way(&of(servers("127.0.0.1"), AuthKind::Password)), Way::Stays { bridge: false });
        assert_eq!(way(&of(ServerSettings { bridge: true, ..servers("127.0.0.1") }, AuthKind::Password)), Way::Stays { bridge: true });
        assert_eq!(way(&of(ServerSettings { bridge: true, ..servers("bridge.example.com") }, AuthKind::Password)), Way::OwnPassword);
        assert_eq!(way(&of(servers("mail.example.com"), AuthKind::OAuth)), Way::SignIn);
        // The outgoing server of a JMAP account is not used.
        assert_eq!(way(&of(ServerSettings { protocol: Protocol::Jmap, outgoing: Endpoint::new("localhost", 1, Security::Tls), ..servers("mail.example.com") }, AuthKind::Password)), Way::Whole);
        for (host, near) in [("mail.example.com", false), ("192.168.1.9", true), ("nas.local", true), ("nas", true), ("fd00::1", true), ("100.90.1.1", true), ("93.184.216.34", false)] { assert_eq!(only_nearby(&of(servers(host), AuthKind::Password)), near, "{host}"); }
        assert!(addresses().iter().all(|a| is_near(*a)) && addresses().len() <= MOST_ADDRESSES);
    }

    #[test]
    fn a_camera_reads_the_code() {
        let link = Invitation { addresses: vec![Ipv4Addr::new(192, 168, 178, 201); MOST_ADDRESSES], port: 65000, secret: Zeroizing::new([0xa5; 32]) }.link();
        let q = qrcodegen::QrCode::encode_text(&link, qrcodegen::QrCodeEcc::Medium).unwrap();
        let (n, dot) = (q.size(), 4);
        let side = ((n + 8) * dot) as usize;
        let mut image = rqrr::PreparedImage::prepare_from_greyscale(side, side, |x, y| if q.get_module(x as i32 / dot - 4, y as i32 / dot - 4) { 0 } else { 255 });
        assert_eq!(image.detect_grids()[0].decode().unwrap().1, *link);
    }
}
