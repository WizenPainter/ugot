//! The setup page. Plain forms without any script.

use crate::{
    api,
    bridge::{Bridge, Step},
    bridge_pb::UserState,
    config::Config,
    invite::{link, Invites},
    limit::{neighbourhood, Failures, Slots},
    qr, random, random_word, say,
    state::{For, Right, State},
    tls::Tls,
    unix_now, Result,
};
use axum::{
    extract::{ConnectInfo, DefaultBodyLimit, FromRequest, Request, State as Ax},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
    Form, Router,
};
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::{
    net::TcpListener,
    sync::watch,
    time::timeout,
};

const COOKIE: &str = "__Host-ugot";
/// The command `reset-admin` leaves this in the data folder. It is gone when the server has done it.
pub const RESET: &str = "reset";
const QUIET: Duration = Duration::from_secs(30 * 60);
const LONGEST: Duration = Duration::from_secs(12 * 3600);
const SOURCE: &str = env!("CARGO_PKG_REPOSITORY");

type Key = [u8; 32];
struct Session { csrf: String, began: Instant, seen: Instant, era: u64 }

pub struct Web {
    pub(crate) config: Config,
    pub(crate) state: Arc<State>,
    pub(crate) bridge: Arc<Bridge>,
    pub(crate) invites: Invites,
    fingerprint: Option<String>,
    sessions: Mutex<HashMap<Key, Session>>,
    pub(crate) failures: Failures,
    /// Set when everything was deleted and the process should end.
    wiped: watch::Sender<bool>,
}
type App = Arc<Web>;

impl Web {
    pub fn new(config: Config, state: Arc<State>, bridge: Arc<Bridge>, fingerprint: Option<String>) -> App {
        let invites = Invites::new(&config.data);
        if !state.owned() { invites.announce(&config.setup) }
        Arc::new(Self { config, state, bridge, invites, fingerprint, sessions: Mutex::default(), failures: Failures::new(10, Duration::from_secs(15 * 60), 10_000), wiped: watch::channel(false).0 })
    }

    pub fn wiped(&self) -> watch::Receiver<bool> { self.wiped.subscribe() }
    fn sessions(&self) -> MutexGuard<'_, HashMap<Key, Session>> { self.sessions.lock().unwrap_or_else(|e| e.into_inner()) }

    /// If it managed the server, everything ends that it could have opened: all codes and all sessions of this page. True then.
    /// Without the last one that could manage the server it belongs to nobody, and whoever sees its log can have it.
    pub(crate) fn remove_device(&self, id: &str, by: &Right) -> Result<bool> {
        let owned = self.state.owned();
        let done = self.state.remove_device(id, by, || self.invites.clear());
        if owned && !self.state.owned() { self.invites.announce(&self.config.setup) }
        done
    }
    /// The setup code has done its work once somebody manages the server.
    pub(crate) fn owner_is_known(&self) { if self.invites.is_announced() && self.state.owned() { self.invites.setup_done(); say!("api: the server has an owner now"); } }

    /// Looks every second for what the command `reset-admin` asks of a running server, and tries to finish removals.
    pub async fn look_after(self: App) {
        let file = self.config.data.join(RESET);
        let mut failed = false;
        for n in 0u64.. {
            if file.exists() {
                match self.state.forget_owner(|| self.invites.clear()).and_then(|()| Ok(std::fs::remove_file(&file)?)) {
                    Ok(()) => { failed = false; say!("Nobody manages this server any more."); self.invites.announce(&self.config.setup) }
                    Err(e) => { if !failed { say!("Nobody manages this server any more, but that could not be saved: {e}") } failed = true }
                }
            }
            if n % 10 == 9 { self.state.finish_removals() }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    /// Whether this is the admin password, or a code from a device that manages the server, which is then used up.
    async fn is_owner(&self, secret: String) -> bool { self.invites.take(&secret, true).is_some() || self.state.is_admin(secret).await }

    /// A new session and the cookie for it. Only a hash of the cookie is kept.
    fn begin(&self, era: u64) -> HeaderValue {
        let token: String = random::<32>().iter().map(|b| format!("{b:02x}")).collect();
        let now = Instant::now();
        let current = self.state.era();
        let mut all = self.sessions();
        all.retain(|_, s| s.era == current && s.seen.elapsed() < QUIET && s.began.elapsed() < LONGEST);
        all.insert(Sha256::digest(&token).into(), Session { csrf: random_word(32), began: now, seen: now, era });
        HeaderValue::from_str(&format!("{COOKIE}={token}; Path=/; Secure; HttpOnly; SameSite=Strict")).expect("only letters and digits")
    }

    /// The session of this request, its CSRF token, and what it may do.
    fn session(&self, h: &HeaderMap) -> Option<(Key, String, Right)> {
        let key: Key = Sha256::digest(cookie(h)?).into();
        let era = self.state.era();
        let mut all = self.sessions();
        let s = all.get_mut(&key).filter(|s| s.era == era && s.seen.elapsed() < QUIET && s.began.elapsed() < LONGEST)?;
        s.seen = Instant::now();
        Some((key, s.csrf.clone(), Right::Since(era)))
    }
}

/// Host names in a request, without the port.
fn host_of(h: &HeaderMap) -> Option<String> {
    let all: axum::http::uri::Authority = h.get(header::HOST)?.to_str().ok()?.parse().ok()?;
    Some(all.host().trim_end_matches('.').to_ascii_lowercase()).filter(|h| !h.is_empty())
}
impl Web {
    /// By its own name, or by that of its page if that is elsewhere.
    fn is_called(&self, h: &HeaderMap) -> bool {
        let page = self.config.setup.parse::<axum::http::Uri>().ok().and_then(|u| u.host().map(str::to_ascii_lowercase));
        host_of(h).is_some_and(|n| n == self.config.host || Some(n) == page)
    }
}

fn cookie(h: &HeaderMap) -> Option<&str> { h.get_all(header::COOKIE).iter().filter_map(|c| c.to_str().ok()).flat_map(|c| c.split(';')).find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('=')) }

#[derive(Clone, Copy)]
pub(crate) struct From(pub IpAddr);

pub fn router(web: App) -> Router {
    Router::new()
        .route("/", get(home))
        .route("/style.css", get(|| async { ([(header::CONTENT_TYPE, "text/css")], include_str!("style.css")) }))
        .route("/healthz", get(healthz).with_state(web.bridge.clone()))
        .route("/.well-known/ugot-server.json", get(well_known))
        .route("/setup", post(setup))
        .route("/login", post(login))
        .route("/logout", post(logout))
        .route("/proton/{step}", post(proton))
        .route("/devices/add", post(add_device))
        .route("/devices/remove", post(remove_device))
        .route("/devices/invite", post(invite))
        .route("/wipe", post(wipe))
        .nest("/api/v1", api::routes())
        .layer(DefaultBodyLimit::max(16 * 1024))
        .layer(middleware::from_fn_with_state(web.clone(), guard))
        .with_state(web)
}

/// Refuses forms sent from other sites, and sets the headers every answer has.
async fn guard(Ax(web): Ax<App>, ConnectInfo(peer): ConnectInfo<SocketAddr>, mut r: Request, next: Next) -> Response {
    let h = r.headers();
    let mut ip = peer.ip().to_canonical();
    if web.config.proxy {
        if let Some(real) = h.get_all("x-forwarded-for").iter().next_back().and_then(|v| v.to_str().ok()?.rsplit(',').next()?.trim().parse::<IpAddr>().ok()) { ip = real.to_canonical() }
    }
    // Apps are no pages: they say no Origin, and a browser always does when it sends something for a page.
    let app = r.uri().path().starts_with("/api/");
    // Another name that leads here would let its web pages ask this server through somebody's browser. Whether it runs, anybody may know.
    let known = web.is_called(h) || r.uri().path() == "/healthz";
    let foreign = if app { h.contains_key(header::ORIGIN) } else { r.method() != Method::GET && !same_origin(h) };
    r.extensions_mut().insert(From(ip));
    let mut a = if !known {
        let text = format!("This server is at {} and answers to no other name.", web.config.setup);
        if app { api::no(StatusCode::MISDIRECTED_REQUEST, "other_name", &text) } else { (StatusCode::MISDIRECTED_REQUEST, text).into_response() }
    } else if foreign && app { api::no(StatusCode::FORBIDDEN, "browser", "This is not for web pages.") } else if foreign { page(&web, StatusCode::FORBIDDEN, "<p>This form came from another site.</p>") } else { next.run(r).await };
    let set = |a: &mut Response, k: header::HeaderName, v: &'static str| { a.headers_mut().insert(k, HeaderValue::from_static(v)); };
    set(&mut a, header::CONTENT_SECURITY_POLICY, "default-src 'none'; style-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'");
    set(&mut a, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(&mut a, header::X_FRAME_OPTIONS, "DENY");
    // Not "no-referrer", with which browsers send "Origin: null" and forms would be refused.
    set(&mut a, header::REFERRER_POLICY, "same-origin");
    set(&mut a, header::CACHE_CONTROL, "no-store");
    // With a certificate made here, this would lock the owner out of other things on the same name.
    if web.fingerprint.is_none() { set(&mut a, header::STRICT_TRANSPORT_SECURITY, "max-age=31536000") }
    a
}

/// Browsers name the page a form comes from in Origin.
fn same_origin(h: &HeaderMap) -> bool {
    let (Some(host), Some(origin)) = (h.get(header::HOST).and_then(|v| v.to_str().ok()), h.get(header::ORIGIN).and_then(|v| v.to_str().ok())) else { return false };
    origin.split_once("://").is_some_and(|(_, o)| o.eq_ignore_ascii_case(host))
}

/// For the container's own health check, on loopback, where no certificate is in the way.
pub async fn health(bridge: Arc<Bridge>, l: TcpListener) {
    let app = Router::new().route("/healthz", get(healthz)).with_state(bridge);
    if let Err(e) = axum::serve(l, app).await { say!("health: {e}"); }
}

async fn healthz(Ax(bridge): Ax<Arc<Bridge>>) -> Response {
    let s = bridge.status();
    let ok = s.up && !s.no_keychain;
    let code = if ok { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE };
    (code, axum_json(&serde_json::json!({ "ok": ok, "bridge": if s.up { "running" } else { "starting" } }))).into_response()
}

async fn well_known(Ax(web): Ax<App>) -> Response {
    let c = &web.config;
    axum_json(&serde_json::json!({ "ugot_server": 1, "imap": { "host": c.host, "port": c.imap }, "smtp": { "host": c.host, "port": c.smtp }, "setup": c.setup, "api": [1], "owned": web.state.owned() })).into_response()
}

fn axum_json(v: &serde_json::Value) -> impl IntoResponse { ([(header::CONTENT_TYPE, "application/json")], v.to_string()) }

fn esc(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;") }

fn page_with(web: &Web, code: StatusCode, head: &str, body: &str) -> Response {
    let host = esc(&web.config.host);
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">{head}<title>Ugot Server</title><link rel=\"stylesheet\" href=\"/style.css\"></head>\
        <body><main><h1>Ugot Server</h1><p class=\"sub\">{host}</p>{body}</main><footer>Open source, AGPL-3.0: <a href=\"{SOURCE}\" rel=\"noreferrer\">source</a>. Not made by or connected with Proton AG.</footer></body></html>"
    );
    (code, Html(html)).into_response()
}
fn page(web: &Web, code: StatusCode, body: &str) -> Response { page_with(web, code, "", body) }
fn problem(web: &Web, code: StatusCode, text: &str) -> Response { page(web, code, &format!("<p class=\"bad\">{}</p><p><a href=\"/\">Back</a></p>", esc(text))) }

const WHO_CAN_READ: &str = "<p class=\"note\"><b>Whoever runs this server can read this mail.</b> Proton Mail Bridge decrypts it here, on this machine. Only use a server that is yours, or whose owner you trust as much as with the mail itself.</p>";

async fn home(Ax(web): Ax<App>, h: HeaderMap) -> Response {
    if !web.state.owned() {
        return page(&web, StatusCode::OK, &format!(
            "{WHO_CAN_READ}<section><h2>In Ugot</h2><p>Add an account, choose Proton Mail and then \"On a server\", and paste the link from the server's log or from its setup. Ugot does the rest, and you never see a password for it.</p></section>\
            <section><h2>Or on this page</h2><p>The setup code is in the server's log: <code>docker compose logs</code></p><form method=\"post\" action=\"/setup\">\
            <label>Setup code<input name=\"code\" autocomplete=\"off\" required></label>\
            <label>New admin password for this page, at least 10 characters<input type=\"password\" name=\"password\" minlength=\"10\" maxlength=\"256\" autocomplete=\"new-password\" required></label>\
            <label>Once more<input type=\"password\" name=\"again\" autocomplete=\"new-password\" required></label><button>Set password</button></form></section>"));
    }
    let Some((_, csrf, _)) = web.session(&h) else {
        return page(&web, StatusCode::OK, "<section><h2>Sign in</h2><form method=\"post\" action=\"/login\"><label>Admin password, or a code from Ugot<input type=\"password\" name=\"password\" autocomplete=\"current-password\" required autofocus></label><button>Sign in</button></form><p class=\"sub\">For a code, open Ugot on a computer that manages this server: Settings, Accounts, Devices, \"Add a device\", with \"It may also manage the server\".</p></section>");
    };
    dashboard(&web, &csrf, None).await
}

async fn dashboard(web: &Web, csrf: &str, fresh: Option<String>) -> Response {
    let s = web.bridge.status();
    let form = |action: &str, inner: &str| format!("<form method=\"post\" action=\"{action}\"><input type=\"hidden\" name=\"csrf\" value=\"{csrf}\">{inner}</form>");
    let field = |label: &str, kind: &str, more: &str| format!("<label>{label}<input type=\"{kind}\" {more} required></label>");
    let cancel = form("/proton/cancel", "<button class=\"quiet\">Start again</button>");
    let mut busy = false;
    let mut out = String::from(WHO_CAN_READ);

    if s.no_keychain { out += "<p class=\"bad\">The key store does not work, so Bridge would keep its secrets unencrypted. No sign-in is possible. See the README.</p>" }
    match &s.update {
        Some((v, true)) => out += &format!("<p class=\"bad\">Proton no longer accepts this version of Bridge. Update this server to one with Bridge {} or later.</p>", esc(v)),
        Some((v, false)) => out += &format!("<p class=\"note\">Bridge {} is out. An update of this server will bring it.</p>", esc(v)),
        None => {}
    }

    out += "<section><h2>Proton account</h2>";
    if s.offline { out += "<p class=\"bad\">Bridge cannot reach Proton right now.</p>" }
    if let Some(t) = &s.trouble { out += &format!("<p class=\"bad\">{}</p>", esc(&t.text)) }
    let users = web.bridge.users().await;
    match (&users, &s.step) {
        (Err(_), _) => { busy = true; out += "<p>Proton Mail Bridge is starting…</p>" }
        (_, Step::Working) => { busy = true; out += "<p>Signing in…</p>" }
        (_, Step::Code) => out += &format!("{}{cancel}", form("/proton/code", &(field("Two-factor code", "text", "name=\"secret\" inputmode=\"numeric\" autocomplete=\"one-time-code\" autofocus") + "<button>Continue</button>"))),
        (_, Step::Mailbox) => out += &format!("{}{cancel}", form("/proton/mailbox", &(field("Mailbox password (this account has a second password)", "password", "name=\"secret\" autocomplete=\"off\" autofocus") + "<button>Continue</button>"))),
        (_, Step::Human(url)) => out += &format!(
            "<p>Proton wants to see that you are a person.</p><p class=\"sub\">Every check works for one sign-in only. After a wrong password Proton asks for a new one.</p><p>1. <a href=\"{}\" target=\"_blank\" rel=\"noreferrer\">Do the check on Proton's page</a>, to its end.<br>2. Only then come back and sign in once more:</p>{}{cancel}",
            esc(url), form("/proton/login", &format!("<input type=\"hidden\" name=\"human\" value=\"1\"><input type=\"hidden\" name=\"user\" value=\"{}\">{}<button>I did the check, sign in</button>", esc(&s.user), field("Proton password", "password", "name=\"secret\" autocomplete=\"off\"")))),
        (Ok(users), Step::Start) => {
            let sign_in = |name: &str| form("/proton/login", &format!("{}{}<button>Sign in to Proton</button>", field("Proton address or user name", "text", &format!("name=\"user\" value=\"{}\" autocomplete=\"off\" autocapitalize=\"none\"", esc(name))), field("Proton password", "password", "name=\"secret\" autocomplete=\"off\"")));
            match users.first() {
                None => out += &format!("<p>Needs a paid Proton plan with Proton Mail. Your password goes to Proton Mail Bridge on this server and is neither stored nor logged by Ugot Server.</p>{}", sign_in("")),
                Some(u) => {
                    let list: Vec<String> = u.addresses.iter().map(|a| esc(a)).collect();
                    out += &format!("<p><b>{}</b></p><p class=\"sub\">{}</p>", esc(&u.username), list.join("<br>"));
                    if u.state != UserState::Connected as i32 { out += &format!("<p class=\"bad\">Signed out.</p>{}", sign_in(&u.username)) }
                    else if let Some(p) = s.sync {
                        busy = true;
                        out += &format!("<p>Fetching mail: {:.0}%. Apps can sign in already and see what is here.</p><progress max=\"100\" value=\"{0:.0}\"></progress>", p * 100.0);
                    } else { out += "<p class=\"good\">Signed in, all mail is here.</p>" }
                    out += &format!("<details><summary>Sign out</summary><p>Ends the sign-in at Proton and deletes this account's mail and keys from this server. Your mail at Proton stays.</p>{}</details>", form("/proton/remove", "<button class=\"danger\">Sign out and delete its mail here</button>"));
                }
            }
        }
    }
    out += "</section>";

    out += "<section><h2>Devices</h2>";
    let busy = busy && fresh.is_none();
    out += &fresh.unwrap_or_default();
    out += &format!("<p>With Ugot on the new device, no password is needed:</p>{}", form("/devices/invite", "<label class=\"tick\"><input type=\"checkbox\" name=\"manages\" value=\"1\"> It may also manage this server</label><button>Connect Ugot</button>"));
    out += "<details><summary>For another mail app</summary>";
    let c = &web.config;
    out += &format!("<table><tr><th>Incoming (IMAP)</th><td>{0}, port {1}, TLS</td></tr><tr><th>Outgoing (SMTP)</th><td>{0}, port {2}, TLS</td></tr><tr><th>User name</th><td>the Proton address</td></tr><tr><th>Password</th><td>one for each device, made here</td></tr></table>", esc(&c.host), c.imap, c.smtp);
    if let Some(f) = &web.fingerprint { out += &format!("<p class=\"sub\">This server made its own certificate, which Ugot accepts only from a server on the same computer. Say yes only if it shows this SHA-256:<br><code>{f}</code></p>") }
    out += &form("/devices/add", &(field("Name of the new device", "text", "name=\"name\" maxlength=\"40\" placeholder=\"Phone\" autocomplete=\"off\"") + "<button>Make a password</button>"));
    out += "</details>";
    for d in web.state.devices() {
        let used = d.used.map_or("never used".into(), |u| match unix_now().saturating_sub(u) / 86400 { 0 => "used today".to_string(), 1 => "last used yesterday".into(), n => format!("last used {n} days ago") });
        out += &format!("<div class=\"row\"><span><b>{}</b> <span class=\"sub\">{}…, {used}{}</span></span>{}</div>", esc(&d.name), d.id, if d.gone { ", cut off, but not removed for good: the server could not write that down" } else if d.manages() { ", manages this server" } else { "" }, form("/devices/remove", &format!("<input type=\"hidden\" name=\"id\" value=\"{}\"><button class=\"quiet\">Remove</button>", d.id)));
    }
    out += "</section>";

    out += &format!("<section><h2>This server</h2><p class=\"sub\">Proton Mail Bridge {}</p>{}<details><summary>Delete everything</summary><p>Signs out at Proton and deletes mail, keys, device passwords and the admin password from this server. It starts again as new, with a new setup code in its log.</p>{}</details></section>",
        esc(&s.version), form("/logout", "<button class=\"quiet\">Sign out of this page</button>"), form("/wipe", &(field("Admin password, or a new code from Ugot", "password", "name=\"password\" autocomplete=\"off\"") + "<button class=\"danger\">Delete everything</button>")));
    // Not while a new password or code is on the page.
    let head = if busy { "<meta http-equiv=\"refresh\" content=\"5;url=/\">" } else { "" };
    page_with(web, StatusCode::OK, head, &out)
}

fn back() -> Response { Redirect::to("/").into_response() }

/// Reads a form of somebody signed in, if its CSRF token is right.
struct Signed<T> { form: T, csrf: String, key: Key, by: Right, ip: IpAddr }

#[derive(Deserialize)]
struct WithToken<T> { csrf: String, #[serde(flatten)] rest: T }

impl<T: serde::de::DeserializeOwned> FromRequest<App> for Signed<T> {
    type Rejection = Response;
    async fn from_request(r: Request, web: &App) -> Result<Self, Response> {
        let Some((key, csrf, by)) = web.session(r.headers()) else { return Err(back()) };
        let ip = ip(&r);
        let Ok(Form(f)) = Form::<WithToken<T>>::from_request(r, web).await else { return Err(problem(web, StatusCode::BAD_REQUEST, "The form was not understood.")) };
        if !bool::from(f.csrf.as_bytes().ct_eq(csrf.as_bytes())) { return Err(problem(web, StatusCode::FORBIDDEN, "This form is out of date. Go back and try again.")) }
        Ok(Self { form: f.rest, csrf, key, by, ip })
    }
}

fn ip(r: &Request) -> IpAddr { r.extensions().get::<From>().map_or(IpAddr::from([0, 0, 0, 0]), |f| f.0) }

/// An address that failed too often gets no further answer.
async fn wrong(web: &Web, ip: IpAddr, text: &str) -> Response {
    if web.failures.failed(ip, Instant::now()) { say!("setup page: {ip} is refused for a while after too many failures"); }
    tokio::time::sleep(Duration::from_secs(1)).await;
    problem(web, StatusCode::UNAUTHORIZED, text)
}
fn blocked(web: &Web, ip: IpAddr) -> Option<Response> { web.failures.blocked(ip, Instant::now()).then(|| problem(web, StatusCode::TOO_MANY_REQUESTS, "Too many failures. Try again in 15 minutes.")) }

fn signed_in(web: &Web, era: u64) -> Response {
    let mut r = back();
    r.headers_mut().insert(header::SET_COOKIE, web.begin(era));
    r
}

#[derive(Deserialize)]
struct Setup { code: String, password: String, again: String }

async fn setup(Ax(web): Ax<App>, r: Request) -> Response {
    let ip = ip(&r);
    if let Some(no) = blocked(&web, ip) { return no }
    let Ok(Form(f)) = Form::<Setup>::from_request(r, &web).await else { return problem(&web, StatusCode::BAD_REQUEST, "The form was not understood.") };
    let era = web.state.era();
    if web.state.owned() { return back() }
    if !web.invites.is_setup(&f.code) { return wrong(&web, ip, "That is not the setup code. It is in the server's log and changes when the server restarts.").await }
    if f.password != f.again { return problem(&web, StatusCode::BAD_REQUEST, "The two passwords are not the same.") }
    if !(10..=256).contains(&f.password.chars().count()) { return problem(&web, StatusCode::BAD_REQUEST, "The admin password needs 10 to 256 characters.") }
    if let Err(e) = web.state.set_admin(f.password).await { return problem(&web, StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()) }
    web.invites.setup_done();
    say!("setup page: the admin password is set");
    signed_in(&web, era)
}

#[derive(Deserialize)]
struct Password { password: String }

async fn login(Ax(web): Ax<App>, r: Request) -> Response {
    let ip = ip(&r);
    if let Some(no) = blocked(&web, ip) { return no }
    let Ok(Form(f)) = Form::<Password>::from_request(r, &web).await else { return problem(&web, StatusCode::BAD_REQUEST, "The form was not understood.") };
    let era = web.state.era();
    if !web.is_owner(f.password).await { return wrong(&web, ip, "That is not the admin password, nor a code from Ugot that still works.").await }
    web.failures.succeeded(ip);
    say!("setup page: {ip} signed in");
    signed_in(&web, era)
}

#[derive(Deserialize)]
struct Nothing {}

async fn logout(Ax(web): Ax<App>, f: Signed<Nothing>) -> Response {
    web.sessions().remove(&f.key);
    back()
}

#[derive(Deserialize)]
struct Proton { #[serde(default)] user: String, #[serde(default)] secret: String, #[serde(default)] human: String }

async fn proton(Ax(web): Ax<App>, axum::extract::Path(step): axum::extract::Path<String>, s: Signed<Proton>) -> Response {
    let (f, b) = (s.form, &web.bridge);
    let done = match step.as_str() {
        "login" => b.login(f.user.trim().into(), f.secret, !f.human.is_empty()).await,
        "code" => b.code(&f.secret.split_whitespace().collect::<String>()).await,
        "mailbox" => b.mailbox(&f.secret).await,
        "cancel" => b.cancel().await,
        "remove" => b.remove_account().await,
        _ => return problem(&web, StatusCode::NOT_FOUND, "There is no such page."),
    };
    match done { Ok(()) => back(), Err(e) => problem(&web, StatusCode::CONFLICT, &e.to_string()) }
}

#[derive(Deserialize)]
struct Name { name: String }

/// What a person may call a device: one short line.
pub(crate) fn clean_name(n: &str) -> Option<String> {
    let n: String = n.trim().chars().filter(|c| !c.is_control() && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')).take(40).collect();
    (!n.trim().is_empty()).then_some(n)
}

async fn add_device(Ax(web): Ax<App>, s: Signed<Name>) -> Response {
    let Some(name) = clean_name(&s.form.name) else { return problem(&web, StatusCode::BAD_REQUEST, "The device needs a name.") };
    match web.state.add_device(&name, For::Guest(false), &s.by).await {
        Ok(n) => dashboard(&web, &s.csrf, Some(format!("<div class=\"new\"><p>Password for <b>{}</b>. It is shown only now:</p><p><code class=\"big\">{}</code></p><p>In the app, sign in with your Proton address and this password.</p></div>", esc(&name), n.password))).await,
        Err(e) => problem(&web, StatusCode::CONFLICT, &e.to_string()),
    }
}

#[derive(Deserialize)]
struct Invite { #[serde(default)] manages: String }

async fn invite(Ax(web): Ax<App>, s: Signed<Invite>) -> Response {
    let Ok(code) = web.state.allowed(&s.by, || web.invites.make(!s.form.manages.is_empty())) else { return back() };
    let link = link(&web.config.setup, &code);
    dashboard(&web, &s.csrf, Some(format!("<div class=\"new\"><p>In Ugot, add an account, choose Proton Mail and \"On a server\", and paste this. It works once, within 10 minutes:</p><p><code class=\"big\">{0}</code></p>{1}<p class=\"sub\">Or type the name of the server and then this code: <b>{2}</b></p></div>", esc(&link), qr::svg(&link), code.to_uppercase()))).await
}

#[derive(Deserialize)]
struct Id { id: String }

async fn remove_device(Ax(web): Ax<App>, s: Signed<Id>) -> Response {
    match web.remove_device(&s.form.id, &s.by) {
        Ok(false) => back(),
        Ok(true) => page(&web, StatusCode::OK, "<p>It is removed. Because it could manage the server, all codes that were open have ended, and everybody is signed out of this page.</p><p><b>Sign in again and look for devices that you do not know</b>: it may have let them in. Remove those too.</p><p><a href=\"/\">Continue</a></p>"),
        Err(e) => problem(&web, StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn wipe(Ax(web): Ax<App>, s: Signed<Password>) -> Response {
    if let Some(no) = blocked(&web, s.ip) { return no }
    if !web.is_owner(s.form.password).await { return wrong(&web, s.ip, "That is not the admin password, nor a code from Ugot that still works.").await }
    // What is here is deleted in any case. Only signing out at Proton needs Bridge.
    let out = async { web.bridge.remove_account().await?; web.bridge.reset().await }.await;
    say!("setup page: deleting everything");
    let _ = web.wiped.send(true);
    page(&web, StatusCode::OK, &match out {
        Ok(()) => "<p>Signed out at Proton. Everything here is being deleted and the server starts again.</p>".to_string(),
        Err(e) => format!("<p>Everything here is being deleted and the server starts again.</p><p class=\"bad\">Bridge could not sign out at Proton ({}). End its session yourself: Proton settings, Security and privacy, Session management.</p>", esc(&e.to_string())),
    })
}

pub async fn serve(web: App, l: TcpListener, tls: Option<Arc<Tls>>) {
    let open = Slots::new(100, if web.config.proxy { 100 } else { 20 });
    let app = router(web);
    loop {
        let (tcp, from) = match l.accept().await {
            Ok(c) => c,
            Err(e) => { say!("setup page: {e}"); tokio::time::sleep(Duration::from_millis(200)).await; continue }
        };
        let Some(slot) = open.take(neighbourhood(from.ip())) else { continue };
        let (app, tls) = (app.clone().layer(axum::Extension(ConnectInfo(from))), tls.clone());
        tokio::spawn(async move {
            let _slot = slot;
            match tls {
                None => http(tcp, app).await,
                Some(t) => if let Ok(Ok(Some(s))) = timeout(Duration::from_secs(10), t.web(tcp)).await { http(s, app).await }
            }
        });
    }
}

async fn http<S: crate::net::Stream + 'static>(s: S, app: Router) {
    let serve = hyper::server::conn::http1::Builder::new().timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(15)).max_buf_size(32 * 1024).serve_connection(TokioIo::new(s), TowerToHyperService::new(app));
    let _ = timeout(Duration::from_secs(300), serve).await;
}


#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap { pairs.iter().map(|(k, v)| (header::HeaderName::from_static(k), v.parse().unwrap())).collect() }

    #[test]
    fn forms_from_other_sites() {
        assert!(same_origin(&headers(&[("host", "mail.example.com"), ("origin", "https://mail.example.com")])));
        assert!(same_origin(&headers(&[("host", "localhost:8443"), ("origin", "https://localhost:8443")])));
        for o in ["https://example.com", "https://mail.example.com.evil.example", "null", "", "https://mail.example.com:444", "https://mail.example.com@evil.example"] {
            assert!(!same_origin(&headers(&[("host", "mail.example.com"), ("origin", o)])), "{o}");
        }
        assert!(!same_origin(&headers(&[("host", "mail.example.com")])), "a browser always says where a form comes from");
    }

    #[test]
    fn the_name_in_a_request() {
        for (h, name) in [("mail.example.com", "mail.example.com"), ("MAIL.example.com:8443", "mail.example.com"), ("mail.example.com.", "mail.example.com"), ("192.0.2.1:443", "192.0.2.1")] { assert_eq!(host_of(&headers(&[("host", h)])).as_deref(), Some(name)) }
        for bad in ["", "a b", "mail.example.com/x", "."] { assert_eq!(host_of(&headers(&[("host", bad)])), None, "{bad}") }
        assert_eq!(host_of(&headers(&[])), None);
        assert_eq!(host_of(&headers(&[("host", "mail.example.com@evil.example")])).as_deref(), Some("evil.example"));
    }

    #[test]
    fn cookies() {
        assert_eq!(cookie(&headers(&[("cookie", "a=b; __Host-ugot=abc; c=d")])), Some("abc"));
        assert_eq!(cookie(&headers(&[("cookie", "x__Host-ugot=abc; __Host-ugot2=abc")])), None);
    }

    #[test]
    fn names_of_devices() {
        assert_eq!(clean_name("  Ana’s\nMac\u{202e} ").as_deref(), Some("Ana’sMac"));
        assert_eq!(clean_name(&"x".repeat(100)).unwrap().len(), 40);
        for bad in ["", "  ", "\n", "\u{200b}"] { assert_eq!(clean_name(bad), None) }
    }

    #[test]
    fn text_from_elsewhere_is_only_text() { assert_eq!(esc("<a href='x' b=\"&\">"), "&lt;a href=&#39;x&#39; b=&quot;&amp;&quot;&gt;"); }
}
