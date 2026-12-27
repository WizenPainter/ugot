//! Adding an account, in a window of its own: an address, then one page that
//! fits whoever runs its mail. Also retyping a password and changing servers.

use super::tick::yes_no;
use crate::services::{registration_key, Registration, Services};
use ugot_core::{Account, AuthKind, Endpoint, Protocol, Provider, Security, ServerSettings};
use ugot_mail::hosts::{self, is_here as is_local, Host, Policy, Secret, HOSTS};
use ugot_mail::{BridgeServer, Certificate, Discovery, Login, Refused, Source};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, Selectable, Sizable};
use ugot_core::lang::{mark, tr};
use gpui_kit::prelude::FluentBuilder;
use crate::theme::px;
use gpui_kit::*;

mod server;

actions!(connect, [Back, Forward]);
const PASSWORDS: &str = if cfg!(target_os = "macos") { mark("Passwords stay in your Mac’s Keychain and go only to your mail server.") } else if cfg!(windows) { mark("Passwords stay in Windows Credential Manager and go only to your mail server.") } else { mark("Passwords stay in your keyring and go only to your mail server.") };

pub fn bind(cx: &mut App) { cx.bind_keys([KeyBinding::new("escape", Back, Some("Connect")), KeyBinding::new("enter", Forward, Some("Connect"))]) }

pub enum ConnectEvent { Close, RestartEngine }

/// What the window was opened for.
#[derive(Clone)]
pub enum Purpose { Add, SignIn(Account), Servers(Account),
    /// From Bridge on this computer to Bridge on a server.
    ToServer(Account) }

#[derive(Clone, Copy, PartialEq)]
enum Page { Address, Looking, Login, Google, Microsoft, Register(Provider), Browser(Provider), Closed(&'static Host),
    /// Getting into a server of one's own.
    Server, Done }

/// One half of the connection check.
enum Half { Waiting, Fine, Bad(String),
    /// The server did not accept the name or password.
    Refused(String), Untrusted(Certificate) }

/// The servers as typed. Only turned into settings when connecting.
#[derive(Clone, Copy, PartialEq)]
enum Side { In, Out }

struct Fields {
    email: Entity<InputState>, name: Entity<InputState>, password: Entity<InputState>,
    in_host: Entity<InputState>, in_port: Entity<InputState>, out_host: Entity<InputState>, out_port: Entity<InputState>,
    username: Entity<InputState>, out_username: Entity<InputState>, out_password: Entity<InputState>, jmap: Entity<InputState>,
    client_id: Entity<InputState>, client_secret: Entity<InputState>,
    /// The name of a server that runs Bridge.
    server: Entity<InputState>,
    /// A code from there, or Proton's two-factor code, and the second password that some Proton accounts have.
    code: Entity<InputState>, mailbox: Entity<InputState>,
    /// What the new account is called here, and its group.
    title: Entity<InputState>, group: Entity<InputState>,
}

pub struct Connect {
    services: Services,
    purpose: Purpose,
    page: Page,
    f: Fields,
    protocol: Protocol,
    security: [Security; 2],
    trusted: [Option<String>; 2],
    own_login: bool,
    /// The servers in the form are Bridge.
    bridge: bool,
    /// Bridge runs on a server and not on this computer.
    remote: bool,
    /// What that server, by its name as typed, says of itself.
    reached: Option<(String, BridgeServer)>,
    /// That server cannot take Ugot in by itself, or the person has a device password anyway.
    old: bool,
    own: Option<server::Own>,
    /// Gmail with an app password, although signing in with Google is possible.
    by_password: bool,
    /// The page that is open in the browser.
    browser: Option<String>,
    /// The server fields are open.
    manual: bool,
    found: Option<Discovery>,
    /// All providers are listed, not only the usual ones.
    all: bool,
    check: Option<[Half; 2]>,
    busy: bool,
    added: Vec<String>,
    /// The account the last page asks about.
    placing: Option<i64>,
    /// Sign in as soon as the engine knows the new registration.
    resume: Option<Provider>,
    note: Option<(SharedString, bool)>,
    work: Option<Task<()>>,
    focus: FocusHandle,
    /// The page changed: put the cursor where it belongs.
    refocus: bool,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}
impl EventEmitter<ConnectEvent> for Connect {}

fn default_port(side: Side, p: Protocol, s: &Security) -> u16 {
    match (side, p, s) {
        (Side::Out, _, Security::Tls) => 465, (Side::Out, ..) => 587,
        (_, Protocol::Pop, Security::Tls) => 995, (_, Protocol::Pop, _) => 110,
        (_, _, Security::Tls) => 993, _ => 143,
    }
}
/// The encryption a well-known port implies.
fn implied(port: u16) -> Option<Security> {
    match port { 993 | 995 | 465 => Some(Security::Tls), 143 | 110 | 587 => Some(Security::StartTls), _ => None }
}
fn is_name(s: &str) -> bool { s.contains('.') && s.parse::<std::net::IpAddr>().is_err() && s.split('.').all(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')) }

/// A server name as people paste it: "imaps://imap.x.com:993/" holds a port too.
fn split_host(s: &str) -> (String, Option<u16>) {
    let s = s.trim();
    let s = s.split_once("://").map_or(s, |(_, r)| r).trim_end_matches('/');
    match s.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => match p.parse() { Ok(p) => (h.into(), Some(p)), Err(_) => (s.into(), None) },
        _ => (s.into(), None),
    }
}

/// Google shows an app password as four groups of four letters; the spaces are not part of it.
fn app_password(host: &str, p: &str) -> String {
    let bare: String = p.split_whitespace().collect();
    let google = host.ends_with(".gmail.com") || host.ends_with(".googlemail.com");
    if google && bare.len() == 16 && bare.chars().all(|c| c.is_ascii_alphanumeric()) { bare } else { p.into() }
}

/// What a provider accepts as the password, for whoever just had one refused.
fn accepts(h: &Host) -> Option<String> {
    let name = h.name;
    let first = match h.secret {
        Secret::App => t!("{name} only takes an app password here, not your normal password."),
        Secret::Code => t!("{name} only takes an authorization code here, not your normal password."),
        Secret::Either => t!("With two-step verification, {name} only takes an app password here."),
        Secret::Normal | Secret::Bridge => String::new(),
    };
    let all = [first, tr(h.hint).to_string()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" ");
    (!all.is_empty()).then_some(all)
}
fn known(p: Provider) -> ServerSettings {
    let (i, o) = if p == Provider::Google { ("imap.gmail.com", ("smtp.gmail.com", 465, Security::Tls)) } else { ("outlook.office365.com", ("smtp.office365.com", 587, Security::StartTls)) };
    ServerSettings::imap(Endpoint::new(i, 993, Security::Tls), Endpoint::new(o.0, o.1, o.2), "")
}
fn is_microsoft(host: &str) -> bool {
    let h = host.to_lowercase();
    ["office365.com", "outlook.com"].iter().any(|d| h == *d || h.ends_with(&format!(".{d}")))
}
/// Opens Google's pages for the address being added, when several are signed in.
fn for_address(url: &str, email: &str) -> String {
    if url.starts_with("https://myaccount.google.com/") && email.contains('@') { format!("{url}?authuser={}", email.replace('%', "%25").replace('+', "%2B").replace('&', "%26").replace('#', "%23")) } else { url.into() }
}
/// Opens a sign-in page. A test takes the address from the file `UGOT_TEST_BROWSER` and is the browser itself.
pub(super) fn browse(url: &str, cx: &App) {
    #[cfg(feature = "driver")]
    if let Some(file) = std::env::var_os("UGOT_TEST_BROWSER") { return std::fs::write(file, url).unwrap_or_default() }
    cx.open_url(url)
}
fn label(p: Provider) -> &'static str { if p == Provider::Google { "Google" } else { "Microsoft" } }
fn protocol_name(p: Protocol) -> &'static str { match p { Protocol::Imap => "IMAP", Protocol::Pop => "POP", Protocol::Jmap => "JMAP" } }

/// The buttons of the first page: the ones used everywhere, then those of the user's own part of the world, or all of them.
fn offered(language: &str, all: bool) -> Vec<&'static str> {
    let mut v = vec!["Google", "Outlook", "iCloud", "Yahoo", "Proton Mail", "Fastmail"];
    v.extend(HOSTS.iter().filter(|h| !h.home.is_empty() && language.starts_with(h.home)).take(6).map(|h| h.name));
    if all { for h in HOSTS { if !h.domains.is_empty() && !v.contains(&h.name) { v.push(h.name) } } }
    v.push("Other");
    v
}

/// What most people would call the account: "Gmail" for a big provider, else the company in the domain.
fn suggested_title(email: &str) -> String {
    let domain = email.rsplit('@').next().unwrap_or_default().to_lowercase();
    let mut parts: Vec<&str> = domain.split('.').filter(|p| !p.is_empty()).collect();
    if parts.len() > 1 { parts.pop(); }
    // The "co" of example.co.uk.
    if parts.len() > 1 && matches!(parts.last(), Some(&("co" | "com" | "org" | "net" | "edu" | "gob" | "gov" | "ac"))) { parts.pop(); }
    let stem = parts.last().copied().unwrap_or_default();
    match stem {
        "gmail" | "googlemail" => "Gmail".into(), "icloud" | "me" | "mac" if domain.ends_with(".com") => "iCloud".into(), "aol" => "AOL".into(), "gmx" => "GMX".into(), "msn" => "MSN".into(),
        _ => { let mut c = stem.chars(); c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default() }
    }
}
/// "Gmail 2" when there is a "Gmail" already.
fn free_title(title: &str, accounts: &[Account]) -> String {
    let taken = |t: &str| accounts.iter().any(|a| a.label.eq_ignore_ascii_case(t));
    if title.is_empty() || !taken(title) { return title.into() }
    (2..).map(|n| format!("{title} {n}")).find(|t| !taken(t)).unwrap_or_default()
}

impl Connect {
    pub fn new(services: Services, purpose: Purpose, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut field = |hint: &'static str, secret: bool, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).placeholder(hint).masked(secret));
        let f = Fields {
            email: field(t!("you@example.com"), false, cx), name: field(t!("As others see it"), false, cx), password: field(t!("Password"), true, cx),
            in_host: field("imap.example.com", false, cx), in_port: field("993", false, cx), out_host: field("smtp.example.com", false, cx), out_port: field("465", false, cx),
            username: field(t!("Usually your address"), false, cx), out_username: field(t!("User name"), false, cx), out_password: field(t!("The same password"), true, cx),
            jmap: field("https://mail.example.com/.well-known/jmap", false, cx),
            client_id: field("00000000-0000-0000-0000-000000000000", false, cx), client_secret: field(t!("Client secret"), true, cx), server: field("bridge.example.com", false, cx), code: field("", false, cx), mailbox: field(t!("Password"), true, cx),
            title: field(t!("Its address"), false, cx), group: field(t!("None"), false, cx),
        };
        let enter = |e: &InputEvent| matches!(e, InputEvent::PressEnter { .. });
        let mut subs = vec![
            cx.subscribe_in(&f.email, window, move |this, _, e: &InputEvent, window, cx| if enter(e) { this.forward(window, cx) }),
            cx.subscribe_in(&f.code, window, move |this, _, e: &InputEvent, window, cx| if enter(e) { this.go_on(window, cx) }),
            cx.subscribe_in(&f.mailbox, window, move |this, _, e: &InputEvent, window, cx| if enter(e) { this.go_on(window, cx) }),
            cx.subscribe_in(&f.server, window, move |this, _, e: &InputEvent, window, cx| if enter(e) { this.on_enter(window, cx) }),
            cx.subscribe_in(&f.client_id, window, move |this, _, e: &InputEvent, _, cx| if enter(e) { this.register(cx) }),
        ];
        for x in [&f.password, &f.name, &f.username, &f.jmap, &f.in_host, &f.out_host, &f.out_password] {
            subs.push(cx.subscribe_in(x, window, move |this, _, e: &InputEvent, window, cx| if enter(e) { this.on_enter(window, cx) }));
        }
        for x in [&f.title, &f.group] {
            // Kept while typing, so that no way of leaving loses it.
            subs.push(cx.subscribe(x, move |this, _, e: &InputEvent, cx| match e {
                InputEvent::Change => this.keep_place(cx),
                InputEvent::PressEnter { .. } => cx.emit(ConnectEvent::Close),
                _ => {}
            }));
        }
        for (side, host, port) in [(Side::In, &f.in_host, &f.in_port), (Side::Out, &f.out_host, &f.out_port)] {
            // A pasted "imap.x.com:993" fills both fields.
            subs.push(cx.subscribe_in(host, window, move |this, h, e: &InputEvent, window, cx| {
                let (name, _) = split_host(&h.read(cx).value());
                // "None" is only for this Mac, and must not linger when the server changes.
                if this.security[side as usize] == Security::None && !name.is_empty() && !is_local(&name) { this.set_kind(side, this.protocol, Security::Tls, window, cx) }
                // At once for a usual port, otherwise when the field is left: "host:10" may become "host:1025".
                let done = |p: u16| matches!(e, InputEvent::Blur) || (matches!(e, InputEvent::Change) && implied(p).is_some());
                if let (host, Some(p)) = split_host(&h.read(cx).value()) { if done(p) {
                    h.update(cx, |s, cx| s.set_value(host, window, cx));
                    this.port(side).clone().update(cx, |s, cx| s.set_value(p.to_string(), window, cx));
                    this.port_changed(side, cx);
                } }
            }));
            subs.push(cx.subscribe(port, move |this, _, e: &InputEvent, cx| if matches!(e, InputEvent::Change) { this.port_changed(side, cx) }));
        }
        let me = services.store.accounts().ok().and_then(|a| a.first().map(|a| a.name.clone())).filter(|n| !n.is_empty())
            .unwrap_or_else(crate::words::person);
        f.name.update(cx, |s, cx| s.set_value(me, window, cx));
        let mut this = Self { services, purpose: purpose.clone(), page: Page::Address, f, protocol: Protocol::Imap, security: [Security::Tls, Security::Tls], trusted: [None, None], own_login: false, bridge: false, remote: false, reached: None, old: false, own: None, by_password: false, browser: None,
            manual: false, found: None, all: false, check: None, busy: false, added: vec![], placing: None, resume: None, note: None, work: None, focus: cx.focus_handle(), refocus: true, scroll: ScrollHandle::new(), _subs: subs };
        match purpose {
            Purpose::Add => {}
            Purpose::SignIn(a) | Purpose::Servers(a) | Purpose::ToServer(a) => {
                this.f.email.update(cx, |s, cx| s.set_value(a.email.clone(), window, cx));
                this.f.name.update(cx, |s, cx| s.set_value(a.name.clone(), window, cx));
                this.fill(&a.settings, window, cx);
                this.bridge = hosts::of(&a.email, &a.settings).is_some_and(Host::is_bridge);
                // Known already, so it is only asked again when another name is typed.
                if this.remote {
                    let name = a.settings.incoming.host.clone();
                    this.f.server.update(cx, |s, cx| s.set_value(name.clone(), window, cx));
                    this.reached = Some((name, BridgeServer { incoming: a.settings.incoming.clone(), outgoing: a.settings.outgoing.clone(), setup: None }));
                }
                if matches!(this.purpose, Purpose::ToServer(_)) { (this.remote, this.bridge) = (true, true); }
                this.manual = matches!(this.purpose, Purpose::Servers(_));
                this.page = match (&a.auth, a.provider) { (AuthKind::OAuth, Provider::Microsoft) => Page::Microsoft, (_, Provider::Google) if !this.manual => Page::Google, _ => Page::Login };
                if matches!(this.purpose, Purpose::SignIn(_)) && this.known_server(&a, window, cx) { (this.remote, this.bridge, this.page) = (true, true, Page::Login) }
            }
        }
        this
    }

    /// The engine was restarted with a new registration.
    pub fn refresh(&mut self, services: Services, cx: &mut Context<Self>) {
        self.services = services;
        if let Some(p) = self.resume.take() { self.sign_in(p, cx) }
    }

    fn text(&self, f: &Entity<InputState>, cx: &App) -> String { f.read(cx).value().trim().to_string() }
    fn port(&self, side: Side) -> &Entity<InputState> { if side == Side::In { &self.f.in_port } else { &self.f.out_port } }
    fn say(&mut self, t: impl Into<SharedString>, bad: bool, cx: &mut Context<Self>) { self.note = Some((t.into(), bad)); cx.notify() }
    fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        (self.page, self.note, self.check, self.busy, self.work, self.refocus) = (page, None, None, false, None, true);
        cx.notify();
    }
    fn port_changed(&mut self, side: Side, cx: &mut Context<Self>) {
        if let Some(s) = self.text(self.port(side), cx).parse().ok().and_then(implied) { self.security[side as usize] = s }
        cx.notify();
    }
    /// A new protocol or encryption moves the port, unless the user chose an unusual one.
    fn set_kind(&mut self, side: Side, protocol: Protocol, security: Security, window: &mut Window, cx: &mut Context<Self>) {
        let usual = self.text(self.port(side), cx).parse::<u16>().map_or(true, |p| implied(p).is_some());
        (self.protocol, self.security[side as usize]) = (protocol, security.clone());
        if usual { self.port(side).clone().update(cx, |s, cx| s.set_value(default_port(side, protocol, &security).to_string(), window, cx)) }
        // Setting the text may have applied what the port implies.
        self.security[side as usize] = security;
        cx.notify();
    }

    fn fill(&mut self, s: &ServerSettings, window: &mut Window, cx: &mut Context<Self>) {
        let port = |e: &Endpoint| if e.host.is_empty() { String::new() } else { e.port.to_string() };
        for (f, v) in [(&self.f.in_host, s.incoming.host.clone()), (&self.f.in_port, port(&s.incoming)), (&self.f.out_host, s.outgoing.host.clone()), (&self.f.out_port, port(&s.outgoing)),
            (&self.f.username, s.username.clone()), (&self.f.out_username, s.outgoing_username.clone().unwrap_or_default()), (&self.f.jmap, s.jmap_url.clone().unwrap_or_default())] {
            f.update(cx, |f, cx| f.set_value(v, window, cx));
        }
        self.protocol = s.protocol;
        self.security = [s.incoming.security.clone(), s.outgoing.security.clone()];
        self.trusted = [s.incoming.trusted.clone(), s.outgoing.trusted.clone()];
        self.own_login = s.outgoing_username.is_some();
        (self.bridge, self.remote) = (s.bridge, s.bridge && !is_local(&s.incoming.host));
    }
    /// Whether the page asks for a server with Bridge by its name, instead of showing all servers.
    fn by_name(&self) -> bool { self.remote && !matches!(self.purpose, Purpose::Servers(_)) }

    /// The typed servers, or what is missing.
    fn settings(&self, cx: &App) -> std::result::Result<ServerSettings, &'static str> {
        let email = self.text(&self.f.email, cx);
        if self.by_name() {
            let (_, s) = self.reached.as_ref().ok_or(t!("Enter the name of the server, such as bridge.example.com"))?;
            let end = |i: usize, e: &Endpoint| Endpoint { trusted: self.trusted[i].clone().filter(|_| is_local(&e.host)), ..e.clone() };
            return Ok(ServerSettings { bridge: true, ..ServerSettings::imap(end(0, &s.incoming), end(1, &s.outgoing), email) })
        }
        // Left empty, it is what this provider wants, which is usually the address.
        let usual = self.host(cx).map(|h| h.settings(&email)).unwrap_or_else(|| known(Provider::Google));
        let typed = Some(self.text(&self.f.username, cx)).filter(|u| !u.is_empty());
        let usual_out = usual.outgoing_username.filter(|_| typed.is_none());
        let username = typed.or(Some(usual.username).filter(|u| !u.is_empty())).unwrap_or(email);
        let end = |side: Side, host: &Entity<InputState>, missing| {
            let (host, port) = split_host(&host.read(cx).value());
            if host.is_empty() || host.contains(char::is_whitespace) { return Err(missing) }
            let security = self.security[side as usize].clone();
            let port = match port { Some(p) => p, None => match self.text(self.port(side), cx).as_str() { "" => default_port(side, self.protocol, &security), p => p.parse().map_err(|_| t!("A port is a number, such as 993"))? } };
            Ok(Endpoint { trusted: self.trusted[side as usize].clone(), ..Endpoint::new(host, port, security) })
        };
        if self.protocol == Protocol::Jmap {
            let url = self.text(&self.f.jmap, cx);
            let url = if url.contains("://") { url } else { format!("https://{url}") };
            let host = url.strip_prefix("https://").and_then(|r| r.split(['/', ':']).next()).filter(|h| h.contains('.') || is_local(h)).ok_or("Enter the JMAP address, starting with https://")?;
            let e = Endpoint { trusted: self.trusted[0].clone(), ..Endpoint::new(host, 443, Security::Tls) };
            return Ok(ServerSettings { protocol: Protocol::Jmap, jmap_url: Some(url.clone()), ..ServerSettings::imap(e.clone(), e, username) });
        }
        let out = Some(self.text(&self.f.out_username, cx)).filter(|u| self.own_login && !u.is_empty()).or(usual_out);
        if self.own_login && out.is_none() { return Err(t!("Enter the user name for the outgoing server")) }
        Ok(ServerSettings { protocol: self.protocol, outgoing_username: out, bridge: self.host(cx).is_some_and(Host::is_bridge),
            ..ServerSettings::imap(end(Side::In, &self.f.in_host, t!("Enter the incoming server"))?, end(Side::Out, &self.f.out_host, t!("Enter the outgoing server"))?, username) })
    }

    // ------------------------------------------------------------- steps

    /// Enter in the address field: whatever this page's main button does.
    fn forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.page { Page::Address => self.look_up(window, cx), Page::Google if self.at_google() => self.sign_in(Provider::Google, cx), Page::Login | Page::Google => self.on_enter(window, cx), Page::Server => self.go_on(window, cx), Page::Microsoft => self.sign_in(Provider::Microsoft, cx), _ => {} }
    }

    /// Whether Gmail opens with a sign-in at Google, as nearly everybody expects, instead of the form for an app password.
    fn at_google(&self) -> bool { !self.by_password && self.services.google().is_some() }
    fn use_password(&mut self, yes: bool, cx: &mut Context<Self>) { self.by_password = yes; self.go(Page::Google, cx) }

    fn look_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let email = self.text(&self.f.email, cx);
        if !ugot_core::actions::valid_email(&email) { return self.say(t!("Enter a full address, such as you@example.com"), true, cx) }
        self.look_up_for(email, window, cx)
    }
    fn look_up_for(&mut self, email: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(engine) = self.services.engine.clone() else { return self.say(t!("The demo mailbox cannot connect to real accounts"), true, cx) };
        self.go(Page::Looking, cx);
        self.work = Some(cx.spawn_in(window, async move |this, cx| {
            let r = engine.discover(email).await;
            let _ = this.update_in(cx, |this, window, cx| match r {
                Ok(d) => this.found(d, window, cx),
                Err(e) => { this.go(Page::Address, cx); this.say(e.to_string(), true, cx) }
            });
        }));
    }

    fn found(&mut self, d: Discovery, window: &mut Window, cx: &mut Context<Self>) {
        self.by_password = false;
        let host = d.name.as_deref().and_then(|n| HOSTS.iter().find(|h| h.name == n));
        if let Some(h) = host.filter(|h| h.is_closed()) { return self.go(Page::Closed(h), cx) }
        let mut best = d.options.first().map(|f| f.settings.clone());
        // Looked up for nobody in particular: the name follows from the address that is typed next.
        if self.text(&self.f.email, cx).is_empty() { if let Some(b) = &mut best { b.username.clear() } }
        if d.provider != Provider::Imap {
            self.fill(&best.unwrap_or_else(|| known(d.provider)), window, cx);
            self.go(if d.provider == Provider::Google { Page::Google } else { Page::Microsoft }, cx);
        } else {
            self.manual = best.is_none();
            let blank = ServerSettings::imap(Endpoint::new("", 993, Security::Tls), Endpoint::new("", 465, Security::Tls), "");
            self.fill(&best.unwrap_or(blank), window, cx);
            self.go(Page::Login, cx);
            if self.manual { self.say(t!("This domain does not publish its mail servers. Your mail host lists them, often under “email client setup”."), false, cx) }
        }
        self.found = Some(d);
    }

    /// A provider's button on the first page. An address typed already is kept.
    fn choose(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        (self.found, self.by_password) = (None, false);
        self.manual = name == "Other";
        let host = HOSTS.iter().find(|h| h.name == name);
        // Where Bridge listens has to be looked for, on this computer.
        if let Some(h) = host.filter(|h| h.is_bridge()) {
            // A test must not knock at the Bridge of whoever runs it.
            #[cfg(feature = "driver")]
            if std::env::var_os("UGOT_TEST_NO_BRIDGE").is_some() { self.fill(&h.settings(""), window, cx); return self.go(Page::Login, cx) }
            let typed = self.text(&self.f.email, cx);
            return self.look_up_for(if hosts::by_domain(typed.rsplit('@').next().unwrap_or_default()) == Some(h) { typed } else { format!("someone@{}", h.domains[0]) }, window, cx)
        }
        if let Some(h) = host.filter(|h| h.is_closed()) { return self.go(Page::Closed(h), cx) }
        let page = match name { "Google" => Page::Google, "Outlook" => Page::Microsoft, _ => Page::Login };
        let settings = match host {
            Some(h) => h.settings(""),
            None if self.manual => ServerSettings::imap(Endpoint::new("", 993, Security::Tls), Endpoint::new("", 465, Security::Tls), ""),
            None => known(Provider::Microsoft),
        };
        self.fill(&settings, window, cx);
        self.go(page, cx);
    }
    /// Who runs the server in the form. A server on this computer is Bridge only when the address says so.
    fn host(&self, cx: &App) -> Option<&'static Host> {
        if self.protocol == Protocol::Jmap { return None }
        if self.remote { return HOSTS.iter().find(|h| h.is_bridge()) }
        let h = hosts::by_server(&split_host(&self.f.in_host.read(cx).value()).0)?;
        let named = self.bridge || self.found.as_ref().is_some_and(|d| d.name.as_deref() == Some(h.name)) || hosts::by_domain(self.text(&self.f.email, cx).rsplit('@').next().unwrap_or_default()) == Some(h);
        (!h.is_bridge() || named).then_some(h)
    }

    /// Enter in a field that several pages have.
    fn on_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.page { Page::Server => self.go_on(window, cx), Page::Login if self.by_name() && !self.old => self.find(window, cx), _ => self.connect(cx) }
    }
    fn connect(&mut self, cx: &mut Context<Self>) {
        // A server is asked where its mail is each time, unless the account has it already.
        let asked = self.text(&self.f.server, cx);
        let known = !matches!(self.purpose, Purpose::Add) && self.reached.as_ref().is_some_and(|r| r.0 == asked);
        if !self.by_name() || known { return self.begin(cx) }
        if self.busy || self.page != Page::Login { return }
        let bad = if !ugot_core::actions::valid_email(&self.text(&self.f.email, cx)) { Some(t!("Enter a full address, such as you@example.com")) } else if asked.is_empty() { Some(t!("Enter the name of the server, such as bridge.example.com")) } else if self.f.password.read(cx).value().is_empty() { Some(t!("Enter the password")) } else { None };
        if let Some(t) = bad { return self.say(t, true, cx) }
        let Some(engine) = self.services.engine.clone() else { return self.say(t!("The demo mailbox cannot connect to real accounts"), true, cx) };
        (self.note, self.busy, self.check) = (None, true, Some([Half::Waiting, Half::Waiting]));
        self.work = Some(cx.spawn(async move |this, cx| {
            let r = engine.bridge_server(asked.clone()).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match r { Ok(s) => { this.reached = Some((asked, s)); this.begin(cx) } Err(e) => { this.check = None; this.say(e.to_string(), true, cx) } }
            });
        }));
        cx.notify();
    }
    /// Signs in with what the page has now.
    fn begin(&mut self, cx: &mut Context<Self>) {
        if self.busy || !matches!(self.page, Page::Login | Page::Google) { return }
        let email = self.text(&self.f.email, cx);
        if !ugot_core::actions::valid_email(&email) { return self.say(t!("Enter a full address, such as you@example.com"), true, cx) }
        let settings = match self.settings(cx) { Ok(s) => s, Err(e) => { self.manual = true; return self.say(e, true, cx) } };
        if is_microsoft(&settings.incoming.host) {
            self.go(Page::Microsoft, cx);
            return self.say(t!("Microsoft no longer accepts passwords from mail apps. Sign in on its own page instead."), false, cx)
        }
        let password = app_password(&settings.incoming.host, &self.f.password.read(cx).value());
        if password.is_empty() { return self.say(t!("Enter the password"), true, cx) }
        // Often only the name differs.
        let outgoing_password = Some(self.f.out_password.read(cx).value().to_string()).filter(|p| self.own_login && !p.is_empty());
        let Some(engine) = self.services.engine.clone() else { return self.say(t!("The demo mailbox cannot connect to real accounts"), true, cx) };
        (self.note, self.busy, self.check) = (None, true, Some([Half::Waiting, Half::Waiting]));
        let login = Login { email, name: self.text(&self.f.name, cx), password, outgoing_password, settings };
        self.work = Some(cx.spawn(async move |this, cx| {
            let r = engine.add_account(login).await;
            let _ = this.update(cx, |this, cx| match r { Ok(a) => this.done(a, cx), Err(e) => this.refused(e, cx) });
        }));
        cx.notify();
    }
    fn refused(&mut self, r: Refused, cx: &mut Context<Self>) {
        let half = |e: Option<ugot_mail::Error>| match e {
            None => Half::Fine,
            Some(ugot_mail::Error::Certificate(c)) => Half::Untrusted(*c),
            Some(e @ ugot_mail::Error::SignIn(_)) => Half::Refused(e.to_string()),
            Some(e) => Half::Bad(e.to_string()),
        };
        self.busy = false;
        // Something else went wrong before or after the servers were asked.
        self.check = match r.other { Some(e) => { self.say(e.to_string(), true, cx); None } None => Some([half(r.incoming), half(r.outgoing)]) };
        // Both servers answered, so only the login is wrong: fold them away.
        if self.check.iter().flatten().all(|h| matches!(h, Half::Fine | Half::Refused(_))) && self.check.is_some() { self.manual = false }
        self.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }
    /// The user trusts exactly this certificate, for this server only.
    fn trust(&mut self, side: usize, cx: &mut Context<Self>) {
        let Some(check) = &self.check else { return };
        let Half::Untrusted(c) = &check[side] else { return };
        let print = c.sha256.clone();
        // Often both servers are one machine with one certificate, and one question is enough.
        for (i, h) in check.iter().enumerate() { if matches!(h, Half::Untrusted(o) if o.sha256 == print && o.host == c.host) { self.trusted[i] = Some(print.clone()) } }
        if self.page == Page::Server { self.add_again(cx) } else { self.connect(cx) }
    }
    /// Connect under the name the certificate was issued to, which is then checked in full.
    fn rename(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let hosts: Vec<_> = self.check.iter().flatten().map(|h| if let Half::Untrusted(c) = h { (c.issued_to == name).then(|| c.host.clone()) } else { None }).collect();
        for (host, f) in hosts.into_iter().zip([self.f.in_host.clone(), self.f.out_host.clone()]) {
            let (typed, port) = split_host(&f.read(cx).value());
            if host.is_some_and(|h| h.eq_ignore_ascii_case(&typed)) { f.update(cx, |s, cx| s.set_value(port.map_or(name.clone(), |p| format!("{name}:{p}")), window, cx)) }
        }
        self.connect(cx);
    }
    fn done(&mut self, a: Account, cx: &mut Context<Self>) {
        if !matches!(self.purpose, Purpose::Add) { return cx.emit(ConnectEvent::Close) }
        self.added.push(a.email);
        self.placing = Some(a.id);
        self.go(Page::Done, cx);
    }
    fn keep_place(&mut self, cx: &mut Context<Self>) {
        let (Page::Done, Some(id)) = (self.page, self.placing) else { return };
        if let Err(e) = self.services.store.set_account_place(id, &self.text(&self.f.title, cx), &self.text(&self.f.group, cx)) { self.say(e.to_string(), true, cx) }
        cx.notify();
    }
    fn another(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for f in [&self.f.email, &self.f.password, &self.f.out_password, &self.f.username] { f.update(cx, |s, cx| s.set_value("", window, cx)) }
        (self.found, self.manual, self.by_password, self.remote, self.old, self.own) = (None, false, false, false, false, None);
        self.go(Page::Address, cx);
    }

    fn sign_in(&mut self, p: Provider, cx: &mut Context<Self>) {
        if p == Provider::Google && self.services.google().is_none() { return self.go(Page::Register(p), cx) }
        let Some(engine) = self.services.engine.clone() else { return self.say(t!("The demo mailbox cannot connect to real accounts"), true, cx) };
        let hint = Some(self.text(&self.f.email, cx)).filter(|e| ugot_core::actions::valid_email(e));
        let back = if p == Provider::Google { Page::Google } else { Page::Microsoft };
        // Who signs in again has to end up in the same mailbox.
        let flow = match &self.purpose { Purpose::SignIn(a) if a.provider == p => engine.begin_oauth_again(a), _ => engine.begin_oauth(p, hint) };
        match flow {
            Ok(flow) => {
                browse(&flow.url, cx);
                self.browser = Some(flow.url.clone());
                self.go(Page::Browser(p), cx);
                self.work = Some(cx.spawn(async move |this, cx| {
                    let r = flow.finish().await;
                    let _ = this.update(cx, |this, cx| match r {
                        Ok(a) => { cx.activate(true); this.done(a, cx) }
                        Err(e) => { this.go(back, cx); this.say(e.to_string(), true, cx) }
                    });
                }));
            }
            Err(e) => self.say(e.to_string(), true, cx),
        }
    }
    fn register(&mut self, cx: &mut Context<Self>) {
        let Page::Register(p) = self.page else { return };
        let r = Registration { id: self.text(&self.f.client_id, cx), secret: self.text(&self.f.client_secret, cx) };
        let good = if p == Provider::Google { r.id.ends_with(".apps.googleusercontent.com") } else { r.id.len() == 36 && r.id.chars().all(|c| c == '-' || c.is_ascii_hexdigit()) };
        if !good { return self.say(if p == Provider::Google { t!("A Google client ID ends in .apps.googleusercontent.com") } else { t!("The application ID looks like 00000000-0000-0000-0000-000000000000") }, true, cx) }
        if p == Provider::Google && r.secret.is_empty() { return self.say(t!("Paste the client secret too"), true, cx) }
        if let Err(e) = self.services.store.set_setting(registration_key(p), &r) { return self.say(e.to_string(), true, cx) }
        self.resume = Some(p);
        cx.emit(ConnectEvent::RestartEngine);
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        let adding = matches!(self.purpose, Purpose::Add);
        match self.page {
            Page::Register(p) | Page::Browser(p) => self.go(if p == Provider::Google { Page::Google } else { Page::Microsoft }, cx),
            Page::Google if self.by_password && self.services.google().is_some() => self.use_password(false, cx),
            Page::Address | Page::Done => self.leave(cx),
            Page::Server => { self.leave_server(); if adding { self.go(Page::Login, cx) } else { self.leave(cx) } }
            Page::Login if self.old && self.by_name() => { (self.old, self.reached) = (false, None); self.go(Page::Login, cx) }
            _ if !adding => self.leave(cx),
            _ => self.go(Page::Address, cx),
        }
    }
    /// Without any account there is nothing behind this window to go back to.
    fn leave(&mut self, cx: &mut Context<Self>) { if !self.services.store.accounts().unwrap_or_default().is_empty() { cx.emit(ConnectEvent::Close) } }

    fn place_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refocus = false;
        let no_address = self.text(&self.f.email, cx).is_empty();
        let field = match self.page {
            // Nothing to fill in: Enter goes on.
            Page::Google if self.at_google() => return self.focus.focus(window, cx),
            Page::Address | Page::Microsoft => &self.f.email,
            Page::Server => match self.server_cursor() { Some(f) => f, None => return self.focus.focus(window, cx) },
            Page::Login if self.by_name() && !self.old => &self.f.server,
            Page::Login | Page::Google if no_address => &self.f.email,
            Page::Login if self.by_name() && self.text(&self.f.server, cx).is_empty() => &self.f.server,
            Page::Login if self.manual && self.text(&self.f.in_host, cx).is_empty() => &self.f.in_host,
            Page::Login | Page::Google => &self.f.password,
            Page::Register(_) => &self.f.client_id,
            Page::Done => {
                let accounts = self.services.store.accounts().unwrap_or_default();
                if let Some(a) = accounts.iter().find(|a| Some(a.id) == self.placing) {
                    let title = if a.label.is_empty() { free_title(&suggested_title(&a.email), &accounts) } else { a.label.clone() };
                    let group = a.group.clone();
                    self.f.title.update(cx, |s, cx| s.set_value(title, window, cx));
                    self.f.group.update(cx, |s, cx| s.set_value(group, window, cx));
                    self.keep_place(cx);
                }
                &self.f.title
            }
            // Escape has to reach a page without fields too.
            _ => return self.focus.focus(window, cx),
        };
        field.clone().update(cx, |s, cx| s.focus(window, cx));
    }

    // ----------------------------------------------------------- drawing

    fn row(&self, label: &'static str, f: &Entity<InputState>, cx: &App) -> Div {
        v_flex().gap_1().flex_1().child(div().text_xs().text_color(cx.theme().muted_foreground).child(label)).child(Input::new(f).aria_label(label))
    }
    fn secret(&self, label: &'static str, f: &Entity<InputState>, cx: &App) -> Div {
        v_flex().gap_1().flex_1().child(div().text_xs().text_color(cx.theme().muted_foreground).child(label)).child(Input::new(f).mask_toggle().aria_label(label))
    }
    /// A few exclusive choices side by side.
    fn choice<T: Copy + 'static>(&self, id: &'static str, options: Vec<(T, &'static str, bool)>, cx: &mut Context<Self>, pick: impl Fn(&mut Self, T, &mut Window, &mut Context<Self>) + Copy + 'static) -> Div {
        let c = cx.theme().colors;
        h_flex().flex_wrap().p(px(2.)).gap(px(2.)).rounded_md().bg(c.muted).children(options.into_iter().map(|(v, text, on)| {
            Button::new(SharedString::from(format!("{id}-{text}"))).xsmall().map(|b| if on { b.primary() } else { b.ghost() }).selected(on).label(text).accessibility_label(format!("{id}: {text}"))
                .on_click(cx.listener(move |this, _, window, cx| pick(this, v, window, cx)))
        }))
    }
    fn step(&self, n: usize, text: &str, button: Option<(&'static str, &'static str, String)>, cx: &App) -> Div {
        let c = cx.theme().colors;
        h_flex().gap_3().items_center()
            .child(div().size(px(22.)).flex_none().flex().items_center().justify_center().rounded_full().bg(c.muted).text_xs().font_weight(FontWeight::SEMIBOLD).child(n.to_string()))
            .child(div().flex_1().min_w_0().child(text.to_string()))
            .children(button.map(|(id, label, url)| Button::new(id).small().outline().label(label).on_click(move |_, _, cx| cx.open_url(&url))))
    }
    /// What the company asks of its customers, in a frame of its own, so that nobody takes it for a whim of Ugot's.
    fn notice(&self, name: &'static str, text: String, url: &'static str, cx: &App) -> impl IntoElement {
        let c = cx.theme().colors;
        let title = t!("This is {name}’s rule, not Ugot’s");
        h_flex().id("policy").role(Role::Alert).aria_label(format!("{title}. {text}")).items_start().gap_3().p_4().rounded_lg().border_1().border_color(c.warning).bg(c.warning.opacity(0.08))
            .child(div().flex_none().pt(px(2.)).child(Icon::new(IconName::Info).text_color(c.warning)))
            .child(v_flex().flex_1().min_w_0().gap_2().child(div().font_weight(FontWeight::SEMIBOLD).child(title)).child(text)
                .child(h_flex().child(Button::new("policy-page").small().outline().label(t!("What {} says", name)).on_click(move |_, _, cx| cx.open_url(url)))))
            .test_support()
    }
    fn policy(&self, name: &'static str, (text, url): Policy, cx: &App) -> Option<impl IntoElement> {
        // Whoever only changes servers has done all that.
        (!text.is_empty() && !matches!(self.purpose, Purpose::Servers(_))).then(|| self.notice(name, ugot_core::lang::fill(text, &[("name", name.into())]), url, cx))
    }
    /// Proton Mail on all devices: Bridge on a server, and what that means.
    fn by_server(&self, cx: &mut Context<Self>) -> Div {
        let refused = self.check.iter().flatten().any(|h| matches!(h, Half::Refused(_)));
        let page = self.reached.as_ref().and_then(|r| r.1.setup.clone());
        let c = cx.theme().colors;
        v_flex().gap_4()
            .child(div().child(t!("The server has to be on all the time, and then Proton Mail works on all your devices. Use one of your own. Whoever runs it can read your mail, because Bridge decrypts it there.")))
            .child(self.checks(cx))
            .when(refused, |d| d.child(v_flex().gap_3().p_4().rounded_lg().bg(c.muted).child(div().font_weight(FontWeight::SEMIBOLD).child(t!("Did you use the device password?")))
                .children(page.map(|url| h_flex().child(Button::new("server-page").small().outline().label(t!("Open the server’s page")).on_click(move |_, _, cx| cx.open_url(&url)))))))
            .child(self.row(t!("Server with Bridge"), &self.f.server, cx))
            .child(self.secret(t!("Device password"), &self.f.password, cx))
            .child(div().text_xs().text_color(c.muted_foreground).child(t!("You get the device password from that server. Your Proton password does not work here.")))
    }

    /// Each server's answer, then how to get the password this provider wants. It
    /// stands above the password field, because that is what has to change.
    fn guidance(&self, cx: &mut Context<Self>) -> Option<Div> {
        let c = cx.theme().colors;
        let refused = self.check.iter().flatten().any(|h| matches!(h, Half::Refused(_)));
        let email = self.text(&self.f.email, cx);
        // JMAP wants a token, not the password the steps are about.
        let preset = self.host(cx);
        if self.check.is_none() && preset.is_none() { return None }
        let frame = || v_flex().gap_3().p_4().rounded_lg().bg(c.muted);
        let title = |t: &'static str| div().font_weight(FontWeight::SEMIBOLD).child(t);
        let steps = preset.filter(|p| !p.steps.is_empty()).map(|p| v_flex().gap_3().children(p.steps.iter().enumerate().map(|(i, (text, button, url))| self.step(i + 1, tr(text), (!url.is_empty()).then(|| (tr(button), tr(button), for_address(url, &email))), cx))));
        Some(v_flex().gap_4().child(self.checks(cx)).map(|d| match (preset, refused) {
            (Some(p), true) if accepts(p).is_some() || steps.is_some() => d.child(frame().child(title(match p.secret { Secret::App => t!("Did you use an app password?"), Secret::Code => t!("Did you use an authorization code?"), Secret::Bridge => t!("Did you use the password from Bridge?"), _ => t!("Are other mail apps allowed in?") })).children(accepts(p)).children(steps)
                .when(!p.help.is_empty(), |d| d.child(h_flex().child(Button::new("help").small().ghost().label(t!("{} help", p.name)).on_click(|_, _, cx| cx.open_url(p.help)))))),
            (Some(_), false) => d.children(steps),
            (_, true) => d.child(frame().child(title(t!("Does this account use two-step verification?")))
                .child(t!("Then your mail host probably wants an app password instead of the normal one. You create it on the host’s website, usually under Security."))
                .child(t!("Some hosts also want a different user name. Press Change next to the servers to set it."))),
            (None, false) => d,
        }))
    }
    fn heading(&self, title: &str, text: Option<String>, cx: &App) -> Div {
        v_flex().gap_1().child(div().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
            .children(text.map(|t| div().text_color(cx.theme().muted_foreground).child(t)))
    }

    fn address_page(&mut self, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let first = self.services.store.accounts().unwrap_or_default().is_empty();
        let tile = |name: &'static str, cx: &mut Context<Self>| Button::new(name).outline().w(px(145.)).h(px(44.)).label(if name == "Other" { t!("Other") } else { name }).on_click(cx.listener(move |this, _, window, cx| this.choose(name, window, cx)));
        v_flex().gap_5()
            .child(self.heading(if first { t!("All your mail in one place") } else { t!("Add an account") }, Some(t!("Type your address. Ugot finds the servers itself.").into()), cx))
            .child(v_flex().gap_3().child(Input::new(&self.f.email).large().aria_label(t!("Email address")))
                .child(Button::new("continue").primary().w_full().label(t!("Continue")).on_click(cx.listener(|this, _, window, cx| this.look_up(window, cx)))))
            .child(h_flex().gap_3().child(div().flex_1().h(px(1.)).bg(c.border)).child(div().text_xs().text_color(c.muted_foreground).child(t!("or choose"))).child(div().flex_1().h(px(1.)).bg(c.border)))
            .child(h_flex().flex_wrap().gap(px(10.)).children(offered(ugot_core::lang::now().code, self.all).into_iter().map(|n| tile(n, cx)))
                .when(!self.all, |d| d.child(Button::new("more-hosts").ghost().w(px(145.)).h(px(44.)).label(t!("More…")).accessibility_label(t!("More providers")).on_click(cx.listener(|this, _, _, cx| { this.all = true; cx.notify() })))))
            .child(div().text_xs().text_color(c.muted_foreground).child(ugot_core::lang::tr(PASSWORDS)))
    }

    /// Said plainly, instead of a form that can never work.
    fn closed_page(&mut self, h: &'static Host, cx: &mut Context<Self>) -> Div {
        v_flex().gap_5()
            .child(self.heading(&t!("{} does not let other mail apps in", h.name), None, cx))
            .child(self.notice(h.name, tr(h.closed).into(), h.help, cx))
            .child(h_flex().child(Button::new("other-address").primary().label(t!("Use another address")).on_click(cx.listener(|this, _, _, cx| this.go(Page::Address, cx)))))
    }

    fn google_page(&mut self, cx: &mut Context<Self>) -> Div {
        if self.at_google() { return self.at_google_page(cx) }
        let ready = self.services.google().is_some();
        v_flex().gap_5()
            .child(self.heading(if matches!(self.purpose, Purpose::Add) { t!("Connect Google") } else { t!("Sign in again") }, Some(t!("Gmail and Google Workspace").into()), cx))
            .children(self.policy("Google", HOSTS.iter().find(|h| h.name == "Google").map_or(("", ""), |h| h.policy), cx))
            .child(self.row(t!("Address"), &self.f.email, cx))
            .children(self.guidance(cx))
            .child(h_flex().gap_3().child(self.row(t!("Your name"), &self.f.name, cx)).child(self.secret(t!("App password"), &self.f.password, cx)))
            .child(self.connect_button(true, cx))
            .when(ready, |d| d.child(h_flex().child(Button::new("google").small().ghost().label(t!("Sign in with Google instead")).on_click(cx.listener(|this, _, _, cx| this.use_password(false, cx))))))
            .when(!ready, |d| d.child(h_flex().child(Button::new("google-oauth").small().ghost().label(t!("No app passwords in your account? Set up Google sign-in")).on_click(cx.listener(|this, _, _, cx| this.go(Page::Register(Provider::Google), cx))))))
    }

    /// One button. The address and the name come from Google.
    fn at_google_page(&mut self, cx: &mut Context<Self>) -> Div {
        let typed = Some(self.text(&self.f.email, cx)).filter(|e| !e.is_empty());
        let (title, text) = match &self.purpose {
            Purpose::SignIn(a) => (t!("Sign in again"), a.error.clone().or(typed)),
            _ => (t!("Connect Google"), typed),
        };
        let failed = self.note.as_ref().is_some_and(|n| n.1);
        v_flex().gap_5()
            .child(self.heading(title, Some(text.unwrap_or_else(|| t!("Gmail and Google Workspace").into())), cx))
            .child(Button::new("google").primary().large().w_full().label(t!("Sign in with Google")).on_click(cx.listener(|this, _, _, cx| this.sign_in(Provider::Google, cx))))
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(t!("Your browser opens. Allow Ugot to use Gmail on Google’s page, and you come back here.")))
            .child(self.password_instead(failed, cx))
    }
    /// The other way into Gmail. It is quiet until the first one failed.
    fn password_instead(&self, needed: bool, cx: &mut Context<Self>) -> Div {
        h_flex().child(Button::new("google-password").small().map(|b| if needed { b.outline() } else { b.ghost() }).label(t!("Use an app password instead")).on_click(cx.listener(|this, _, _, cx| this.use_password(true, cx))))
    }

    fn microsoft_page(&mut self, cx: &mut Context<Self>) -> Div {
        v_flex().gap_5()
            .child(self.heading(t!("Connect Outlook"), Some(t!("Outlook.com, Hotmail, Live and Microsoft 365. Microsoft asks for your password on its own page, and Ugot never sees it.").into()), cx))
            .children(self.policy("Microsoft", hosts::MICROSOFT, cx))
            .child(self.row(t!("Address"), &self.f.email, cx))
            .child(Button::new("microsoft").primary().w_full().label(t!("Sign in with Microsoft")).on_click(cx.listener(|this, _, _, cx| this.sign_in(Provider::Microsoft, cx))))
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(t!("Your browser opens. Allow Ugot on Microsoft’s page, and you come back here.")))
            .child(v_flex().gap_2().text_xs().text_color(cx.theme().muted_foreground)
                .child(div().child(t!("Signed in, but the mailbox stays closed? Outlook.com keeps IMAP off until you turn on “Let devices and apps use IMAP”.")))
                .child(h_flex().child(Button::new("ms-imap").small().outline().label(t!("Open Outlook settings")).on_click(|_, _, cx| cx.open_url("https://outlook.live.com/mail/0/options/mail/forwarding")))))
    }

    fn register_page(&mut self, p: Provider, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let head = self.heading(&t!("Register with {}", label(p)), Some(t!("{} lets only registered apps read mail. Do this once, for free, and it covers all your {} accounts.", label(p), if p == Provider::Google { "Google" } else { "Outlook" })), cx);
        let steps =
            v_flex().gap_3()
                .child(self.step(1, t!("Create a project, or pick one"), Some(("g-project", t!("Open"), "https://console.cloud.google.com/projectcreate".into())), cx))
                .child(self.step(2, t!("Turn on the Gmail API"), Some(("g-api", t!("Open"), "https://console.cloud.google.com/apis/library/gmail.googleapis.com".into())), cx))
                .child(self.step(3, t!("Fill in the app’s name, choose “External” and then “Publish app”, or Google ends the sign-in every 7 days"), Some(("g-consent", t!("Open"), "https://console.cloud.google.com/auth/overview".into())), cx))
                .child(self.step(4, t!("Create a client of type “Desktop app”"), Some(("g-client", t!("Open"), "https://console.cloud.google.com/auth/clients/create".into())), cx))
                .child(self.step(5, t!("Paste its ID and secret here"), None, cx));
        v_flex().gap_5().child(head).child(steps)
            .child(self.row(if p == Provider::Google { t!("Client ID") } else { t!("Application (client) ID") }, &self.f.client_id, cx))
            .when(p == Provider::Google, |d| d.child(self.secret(t!("Client secret"), &self.f.client_secret, cx)))
            .child(Button::new("register").primary().w_full().label(t!("Save and sign in with {}", label(p))).on_click(cx.listener(|this, _, _, cx| this.register(cx))))
            .when(p == Provider::Google, |d| d.child(div().text_xs().text_color(c.muted_foreground).child(t!("Google will warn that it has not verified the app. That is expected: the app is your own. Choose Advanced, then continue."))))
    }

    fn login_page(&mut self, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let (title, text) = match &self.purpose {
            Purpose::Add => (t!("Connect your account").to_string(), self.found.as_ref().and_then(|d| d.name.clone()).map(|n| t!("{n} runs the mail for this address."))),
            Purpose::SignIn(a) => (t!("Sign in again").into(), Some(a.error.clone().unwrap_or_else(|| t!("Type the current password. Your mail stays as it is.").into()))),
            Purpose::ToServer(_) => (t!("Use a server with Bridge").into(), None),
            Purpose::Servers(_) => (t!("Change servers").into(), Some(t!("Your mail stays as it is. The password is needed to check the new servers.").into())),
        };
        let options: Vec<_> = self.found.iter().flat_map(|d| &d.options).map(|f| f.settings.protocol).collect();
        let host = if self.protocol == Protocol::Jmap { self.text(&self.f.jmap, cx).trim_start_matches("https://").split('/').next().unwrap_or_default().to_string() } else { self.text(&self.f.in_host, cx) };
        let (help, adding) = (self.host(cx), matches!(self.purpose, Purpose::Add));
        let token = self.protocol == Protocol::Jmap && host.ends_with("fastmail.com");
        v_flex().gap_5()
            .child(self.heading(&title, text, cx))
            // Read already by now, and what the server said has to be in sight.
            .children(help.filter(|_| !self.manual && !self.old).and_then(|h| self.policy(h.name, h.policy, cx)))
            .when(help.is_some_and(Host::is_bridge) && adding, |d| {
                let on = self.remote;
                d.child(v_flex().gap_2().child(div().font_weight(FontWeight::MEDIUM).child(t!("Where does Bridge run?"))).child(h_flex().child(self.choice("Bridge", vec![(false, t!("On this computer"), !on), (true, t!("On a server"), on)], cx, |this, on, _, cx| {
                    if this.busy || this.remote == on { return }
                    // Either way it is Bridge.
                    (this.remote, this.bridge, this.check, this.note, this.manual, this.refocus) = (on, true, None, None, false, true);
                    cx.notify()
                }))))
            })
            .children(self.found.as_ref().filter(|_| !self.by_name()).and_then(|d| d.note.clone()).map(|n| div().p_3().rounded_lg().bg(c.muted).child(n)))
            .when(adding && (!self.by_name() || self.old), |d| d.child(h_flex().gap_3().child(self.row(t!("Address"), &self.f.email, cx)).child(self.row(t!("Your name"), &self.f.name, cx))))
            .map(|d| if self.by_name() && !self.old { d.child(self.ask_server(cx)) } else if self.by_name() { d.child(self.by_server(cx)) } else { d.children(self.guidance(cx))
            .when(token, |d| d.child(self.step(1, t!("Under Connected apps & API tokens, create an API token for JMAP with access to email"), Some(("token", t!("Create API token"), "https://app.fastmail.com/settings/security".into())), cx)))
            .child(self.secret(if self.remote { t!("Device password") } else { match (self.protocol, help.map(|h| h.secret)) { (Protocol::Jmap, _) => t!("Password or API token"), (_, Some(Secret::App)) => t!("App password"), (_, Some(Secret::Code)) => t!("Authorization code"), (_, Some(Secret::Either)) => t!("Password or app password"), (_, Some(Secret::Bridge)) => t!("Password from Bridge"), _ => t!("Password") } }, &self.f.password, cx))
            .child(if self.manual { self.servers(cx) } else { self.summary(&options, cx) }) })
            // It follows the server that is typed, so it must not push that field away.
            .children(help.filter(|_| self.manual).and_then(|h| self.policy(h.name, h.policy, cx)))
            .when(!self.by_name() || self.old, |d| d.child(self.connect_button(true, cx)))
    }

    /// What was found, in two lines.
    fn summary(&mut self, options: &[Protocol], cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let line = |what: &'static str, side: Side, host: &Entity<InputState>| h_flex().gap_3().child(div().w(px(70.)).flex_none().text_color(c.muted_foreground).child(what))
            .child(div().flex_1().min_w_0().truncate().child(self.text(host, cx)))
            .child(div().text_xs().text_color(c.muted_foreground).child(if self.security[side as usize] == Security::None { t!("On {here}", here = crate::words::here()) } else { t!("Encrypted").into() }));
        let source = self.found.as_ref().and_then(|d| d.options.iter().find(|o| o.settings.protocol == self.protocol)).map(|f| match f.source {
            Source::Known => t!("Known settings"), Source::Published => t!("Published by the domain"), Source::Dns => t!("From the domain’s DNS"), Source::Directory => t!("From Thunderbird’s directory"), Source::Probed => t!("These servers answered"),
        });
        let current = self.protocol;
        v_flex().gap_3().p_4().rounded_lg().border_1().border_color(c.border)
            .child(h_flex().gap_2().child(div().flex_1().text_xs().text_color(c.muted_foreground).child(source.unwrap_or(t!("Servers"))))
                .child(Button::new("edit-servers").small().ghost().label(t!("Change")).on_click(cx.listener(|this, _, _, cx| { this.manual = true; cx.notify() }))))
            .map(|d| if self.protocol == Protocol::Jmap { d.child(line("JMAP", Side::In, &self.f.jmap)) } else { d.child(line(t!("Incoming"), Side::In, &self.f.in_host)).child(line(t!("Outgoing"), Side::Out, &self.f.out_host)) })
            .when(options.len() > 1, |d| d.child(h_flex().child(self.choice(t!("Use"), options.iter().map(|p| (*p, protocol_name(*p), *p == current)).collect(), cx, |this, p, window, cx| {
                let s = this.found.as_ref().and_then(|d| d.options.iter().find(|o| o.settings.protocol == p)).map(|o| o.settings.clone());
                if let Some(s) = s { this.fill(&s, window, cx); this.check = None; cx.notify() }
            }))))
            .when(self.protocol == Protocol::Pop, |d| d.child(self.pop_note(cx)))
    }
    fn pop_note(&self, cx: &App) -> Div {
        div().text_xs().text_color(cx.theme().muted_foreground).child(t!("POP only downloads. Mail stays on the server, and what you read, archive or delete here changes only on {here}. Choose IMAP if your host has it.", here = crate::words::here()))
    }

    fn servers(&mut self, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let now = self.protocol;
        let encryption = |this: &Self, side: Side, host: &Entity<InputState>, cx: &mut Context<Self>| {
            let s = this.security[side as usize].clone();
            // Without encryption only on this Mac, as with a bridge.
            let mut v = vec![(0u8, "SSL/TLS", s == Security::Tls), (1, "STARTTLS", s == Security::StartTls)];
            if is_local(&split_host(&host.read(cx).value()).0) { v.push((2, t!("None"), s == Security::None)) }
            this.choice(if side == Side::In { t!("Incoming encryption") } else { t!("Outgoing encryption") }, v, cx, move |this, v, window, cx| this.set_kind(side, this.protocol, [Security::Tls, Security::StartTls, Security::None][v as usize].clone(), window, cx))
        };
        let server = |this: &Self, title: &'static str, side: Side, labels: [&'static str; 2], host: &Entity<InputState>, cx: &mut Context<Self>| v_flex().gap_2()
            .child(h_flex().child(div().flex_1().font_weight(FontWeight::MEDIUM).child(title)).child(encryption(this, side, host, cx)))
            .child(h_flex().gap_3().child(this.row(labels[0], host, cx)).child(this.row(labels[1], this.port(side), cx).flex_none().w(px(90.))));
        v_flex().gap_4().p_4().rounded_lg().border_1().border_color(c.border)
            .child(h_flex().gap_3().child(div().flex_1().font_weight(FontWeight::MEDIUM).child(t!("Protocol"))).child(self.choice(t!("Protocol"), [Protocol::Imap, Protocol::Jmap, Protocol::Pop].map(|p| (p, protocol_name(p), p == now)).into(), cx, |this, p, window, cx| {
                this.set_kind(Side::In, p, this.security[0].clone(), window, cx); this.check = None;
            })))
            .when(now == Protocol::Pop, |d| d.child(self.pop_note(cx)))
            .map(|d| if now == Protocol::Jmap { d.child(self.row(t!("JMAP address"), &self.f.jmap, cx)).child(self.row(t!("User name"), &self.f.username, cx)) } else {
                let (i, o) = (self.f.in_host.clone(), self.f.out_host.clone());
                d.child(server(self, t!("Incoming mail"), Side::In, [t!("Incoming server"), t!("Incoming port")], &i, cx)).child(self.row(t!("User name"), &self.f.username, cx))
                    .child(server(self, t!("Outgoing mail"), Side::Out, [t!("Outgoing server"), t!("Outgoing port")], &o, cx))
                    .child(yes_no("own-login", self.own_login, t!("Outgoing mail has its own login"), cx.listener(|this, v: &bool, _, cx| { this.own_login = *v; cx.notify() })))
                    .when(self.own_login, |d| d.child(h_flex().gap_3().child(self.row(t!("Outgoing user name"), &self.f.out_username, cx)).child(self.secret(t!("Outgoing password"), &self.f.out_password, cx))))
            })
    }

    fn connect_button(&self, main: bool, cx: &mut Context<Self>) -> Button {
        let label = match (self.busy, &self.purpose) { (true, _) => t!("Checking…"), (_, Purpose::Add) => t!("Connect"), _ => t!("Save and sign in") };
        Button::new("connect").map(|b| if main { b.primary() } else { b.outline() }).w_full().loading(self.busy).label(label).on_click(cx.listener(|this, _, _, cx| this.connect(cx)))
    }

    /// Each server's answer, so that it is clear which half needs work.
    fn checks(&self, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        let Some(check) = &self.check else { return div() };
        let names = if self.protocol == Protocol::Jmap { [t!("Mail server"), ""] } else { [t!("Incoming mail"), t!("Outgoing mail")] };
        v_flex().gap_3().children(check.iter().enumerate().filter(|(i, h)| !names[*i].is_empty()
            // One certificate for both servers is one question.
            && !(*i == 1 && matches!((&check[0], *h), (Half::Untrusted(a), Half::Untrusted(b)) if a.sha256 == b.sha256 && a.host == b.host))).map(|(i, h)| {
            let line = |icon: AnyElement, text: String| h_flex().gap_2().items_start().child(div().pt(px(2.)).child(icon)).child(div().flex_1().min_w_0().child(text));
            match h {
                Half::Waiting => line(Spinner::new().small().into_any_element(), t!("{}: signing in…", names[i])).text_color(c.muted_foreground),
                Half::Fine => line(Icon::new(IconName::Check).small().text_color(c.success).into_any_element(), t!("{}: works", names[i])),
                Half::Bad(e) | Half::Refused(e) => line(Icon::new(IconName::CircleAlert).small().text_color(c.danger).into_any_element(), if e.starts_with(names[i]) { e.clone() } else { format!("{}: {e}", names[i]) }).text_color(c.danger),
                Half::Untrusted(x) => self.certificate(i, x, cx),
            }
        }))
    }
    fn certificate(&self, side: usize, x: &Certificate, cx: &mut Context<Self>) -> Div {
        use ugot_mail::CertificateProblem as P;
        let c = cx.theme().colors;
        let local = is_local(&x.host);
        // Nothing but a valid certificate will do for a server that many devices reach.
        let strict = self.remote && !local;
        let why = match x.problem {
            P::SelfSigned | P::UnknownIssuer if local => if cfg!(target_os = "macos") { t!("No authority vouches for this certificate. That is normal for a server on your own Mac, such as Proton Mail Bridge.") } else { t!("No authority vouches for this certificate. That is normal for a server on your own computer, such as Proton Mail Bridge.") },
            P::SelfSigned | P::UnknownIssuer => t!("No authority vouches for this certificate. That is common with your own server, but someone could also be intercepting the connection."),
            P::OtherName => t!("The certificate belongs to another server name. If that is the company that hosts your mail, use its name. If you do not know it, stop here."),
            P::Changed => t!("This is not the certificate you trusted before. Expected if it was renewed; otherwise someone may be intercepting the connection."),
            P::Expired => t!("The certificate has expired. Whoever runs the server has to renew it."),
            P::NotYetValid => if cfg!(target_os = "macos") { t!("The certificate is not valid yet. Check the date on your Mac.") } else { t!("The certificate is not valid yet. Check the date on your computer.") },
        };
        let fact = |k: &'static str, v: String| h_flex().gap_3().items_start().text_xs().child(div().w(px(80.)).flex_none().text_color(c.muted_foreground).child(k)).child(div().flex_1().min_w_0().child(v));
        let print = x.sha256.to_uppercase().as_bytes().chunks(4).map(|b| String::from_utf8_lossy(b).into_owned()).collect::<Vec<_>>().join(" ");
        v_flex().gap_2().p_4().rounded_lg().border_1().border_color(c.danger)
            .child(div().font_weight(FontWeight::MEDIUM).child(if strict { t!("{} cannot prove who it is", x.host) } else { t!("Do you trust {}?", x.host) })).child(why)
            .child(fact(t!("Issued to"), x.issued_to.clone())).child(fact(t!("Issued by"), x.issued_by.clone())).child(fact("SHA-256", print))
            .child(div().text_xs().text_color(c.muted_foreground).child(t!("Your password has not been sent.")))
            .when(strict, |d| d.child(t!("A server with Bridge needs a valid certificate. Whoever runs it has to set that up.")))
            .when(!strict && x.problem.may_be_trusted(), |d| d.child(h_flex().gap_2()
                // Shared hosting: the server is the host's, under the customer's name. The user decides, since anyone
                // in between could hold a valid certificate for a name of their own.
                .when(x.problem == P::OtherName && is_name(&x.issued_to), |d| { let name = x.issued_to.clone();
                    d.child(Button::new(("rename", side)).small().primary().label(t!("Use {name} instead")).on_click(cx.listener(move |this, _, window, cx| this.rename(name.clone(), window, cx)))) })
                .child(Button::new(("trust", side)).small().outline().label(t!("Trust this certificate")).on_click(cx.listener(move |this, _, _, cx| this.trust(side, cx))))))
    }

    fn waiting(&self, title: String, text: &str, cx: &mut Context<Self>) -> Div {
        v_flex().gap_4().child(self.heading(&title, Some(text.into()), cx)).child(Spinner::new())
            .child(h_flex().child(Button::new("cancel").small().outline().label(t!("Cancel")).on_click(cx.listener(|this, _, _, cx| this.back(cx)))))
    }
    fn browser_page(&self, p: Provider, cx: &mut Context<Self>) -> Div {
        v_flex().gap_4().child(self.heading(t!("Continue in your browser"), Some(t!("Sign in to {} there. This page continues by itself.", label(p))), cx)).child(Spinner::new())
            .child(h_flex().gap_2().child(Button::new("cancel").small().outline().label(t!("Cancel")).on_click(cx.listener(|this, _, _, cx| this.back(cx))))
                .children(self.browser.clone().map(|url| Button::new("open-again").small().ghost().label(t!("Open the page again")).on_click(move |_, _, cx| browse(&url, cx)))))
            // Google says so on its own page and never sends the browser back.
            .when(p == Provider::Google, |d| d.child(div().text_xs().text_color(cx.theme().muted_foreground).child(t!("Does Google say that Ugot is blocked? At work or school, the administrator has to allow Ugot first. Otherwise Google is not letting new people in at the moment. An app password works without this page.")))
                .child(self.password_instead(false, cx)))
    }
    fn done_page(&mut self, cx: &mut Context<Self>) -> Div {
        let c = cx.theme().colors;
        v_flex().gap_5().child(self.heading(t!("Connected"), Some(t!("Your mail is on its way. The newest arrives first.").into()), cx))
            .child(v_flex().gap_2().children(self.added.iter().map(|e| h_flex().gap_2().child(Icon::new(IconName::Check).small().text_color(c.success)).child(e.clone()))))
            .children(self.fetching(cx))
            .when(self.placing.is_some(), |d| {
                let now = self.text(&self.f.group, cx).to_lowercase();
                let groups: Vec<String> = self.services.store.groups().map(|g| g.iter().map(|x| ugot_core::groups::path(&g, Some(x.id))).collect()).unwrap_or_default();
                d.child(h_flex().gap_3().items_start().child(self.row(t!("Name in Ugot"), &self.f.title, cx)).child(self.row(t!("Group"), &self.f.group, cx)))
                    .when(!groups.is_empty(), |d| d.child(h_flex().gap_2().flex_wrap().children(groups.into_iter().map(|g| {
                        let on = g.to_lowercase() == now;
                        Button::new(SharedString::from(format!("group-{g}"))).small().map(|b| if on { b.primary() } else { b.outline() }).selected(on).label(g.clone()).accessibility_label(t!("Group: {g}"))
                            // A second press takes it out again.
                            .on_click(cx.listener(move |this, _, window, cx| this.f.group.clone().update(cx, |s, cx| s.set_value(if on { String::new() } else { g.clone() }, window, cx))))
                    }))))
                    .child(div().text_xs().text_color(c.muted_foreground).child(t!("Accounts in the same group, such as “Work”, share one inbox in the sidebar. You can change this later in Settings.")))
            })
            .child(Button::new("open-inbox").primary().w_full().label(t!("Open inbox")).on_click(cx.listener(|_, _, _, cx| cx.emit(ConnectEvent::Close))))
            .child(Button::new("another").w_full().outline().label(t!("Add another account")).on_click(cx.listener(|this, _, window, cx| this.another(window, cx))))
    }
}

impl Render for Connect {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.refocus { self.place_cursor(window, cx) }
        let domain = self.text(&self.f.email, cx).rsplit('@').next().unwrap_or_default().to_string();
        let body = match self.page {
            Page::Address => self.address_page(cx),
            Page::Looking => self.waiting(t!("Finding your mail servers").into(), &t!("Ugot asks {domain} and, if it does not say, Thunderbird’s public directory. Only the domain is sent, never your address."), cx),
            Page::Login => self.login_page(cx),
            Page::Google => self.google_page(cx),
            Page::Microsoft => self.microsoft_page(cx),
            Page::Register(p) => self.register_page(p, cx),
            Page::Closed(h) => self.closed_page(h, cx),
            Page::Browser(p) => self.browser_page(p, cx),
            Page::Server => self.server_page(cx),
            Page::Done => self.done_page(cx),
        };
        let c = cx.theme().colors;
        let nowhere = matches!(self.page, Page::Address | Page::Done) && self.services.store.accounts().unwrap_or_default().is_empty();
        v_flex().size_full().bg(c.background).key_context("Connect").track_focus(&self.focus).on_action(cx.listener(|this, _: &Back, _, cx| this.back(cx)))
            // Only while nothing else has the focus: a field or button does its own.
            .on_action(cx.listener(|this, _: &Forward, window, cx| if this.page == Page::Google && this.at_google() && this.focus.is_focused(window) { this.forward(window, cx) } else { cx.propagate() }))
            .child(h_flex().h(px(52.)).flex_none().pl(px(if cfg!(target_os = "macos") { 84. } else { 16. })).map(crate::window::strip)
                .when(!nowhere, |d| d.child(Button::new("back").ghost().small().icon(IconName::ArrowLeft).tooltip(t!("Back  ESC")).accessibility_label(t!("Back")).on_click(cx.listener(|this, _, _, cx| this.back(cx))))))
            .child(div().id("connect-body").test_support().track_scroll(&self.scroll).flex_1().min_h_0().overflow_y_scroll().child(v_flex().w_full().items_center().pt(px(56.)).pb(px(48.))
                .child(v_flex().id("connect-page").test_support().w(px(456.)).gap_4().child(body)
                    .children(self.note.clone().map(|(t, bad)| div().id("note").role(Role::Alert).aria_label(t.clone()).text_color(if bad { c.danger } else { c.muted_foreground }).child(t).test_support())))))
    }
}

#[cfg(test)]
mod tests {
    use super::{free_title, suggested_title, app_password, default_port, for_address, implied, is_microsoft, is_name, is_local, offered, split_host, Protocol, Security, Side};
    #[test]
    fn pasted_servers() {
        assert_eq!(split_host(" imaps://imap.x.com:993/ "), ("imap.x.com".into(), Some(993)));
        assert_eq!(split_host("imap.x.com"), ("imap.x.com".into(), None));
        assert_eq!(split_host("imap.x.com:abc"), ("imap.x.com:abc".into(), None));
        assert_eq!(split_host("::1"), ("::1".into(), None));
    }
    #[test]
    fn accounts_get_the_name_people_use() {
        for (email, title) in [("me@harbour.com", "Harbour"), ("a@luma.mx", "Luma"), ("a@mail.luma.com.mx", "Luma"), ("a@shop.co.uk", "Shop"), ("a@gmail.com", "Gmail"), ("a@hotmail.com", "Hotmail"), ("a@hotmail.co.uk", "Hotmail"),
            ("a@outlook.es", "Outlook"), ("a@icloud.com", "iCloud"), ("a@me.com", "iCloud"), ("a@me.dev", "Me"), ("a@élan.fr", "Élan"), ("a@localhost", "Localhost"), ("", "")] { assert_eq!(suggested_title(email), title, "{email}") }
        assert_eq!(free_title("Gmail", &[]), "Gmail");
    }
    #[test]
    fn ports_and_encryption_agree() {
        for p in [Protocol::Imap, Protocol::Pop] { for side in [Side::In, Side::Out] { for s in [Security::Tls, Security::StartTls] {
            assert_eq!(implied(default_port(side, p, &s)), Some(s));
        } } }
        assert!(implied(1143).is_none());
    }
    #[test]
    fn only_google_app_passwords_lose_their_spaces() {
        assert_eq!(app_password("imap.gmail.com", " abcd efgh ijkl mnop "), "abcdefghijklmnop");
        assert_eq!(app_password("imap.gmail.com", "my own pass"), "my own pass");
        assert_eq!(app_password("imap.x.com", "abcd efgh ijkl mnop"), "abcd efgh ijkl mnop");
        assert_eq!(app_password("evilgmail.com", "abcd efgh ijkl mnop"), "abcd efgh ijkl mnop");
    }
    #[test]
    fn help_fits_the_host() {
        assert!(offered("ko", false).contains(&"네이버 메일") && !offered("en", false).contains(&"네이버 메일") && offered("en", true).contains(&"네이버 메일") && offered("en", true).contains(&"Tuta"));
        // Nobody is there twice.
        for l in ugot_core::lang::ALL { let mut v = offered(l.code, true); let n = v.len(); v.sort(); v.dedup(); assert_eq!(v.len(), n) }
        assert_eq!(for_address("https://myaccount.google.com/apppasswords", "a+b@x.com"), "https://myaccount.google.com/apppasswords?authuser=a%2Bb@x.com");
        assert!(is_microsoft("outlook.office365.com") && !is_microsoft("notoutlook.com"));
        assert!(is_name("activosvirtuales.mx") && !is_name("*.x.com") && !is_name("127.0.0.1") && !is_name("My Bridge"));
        assert!(is_local("127.0.0.1") && is_local("LocalHost") && !is_local("localhost.evil.com"));
    }
}
