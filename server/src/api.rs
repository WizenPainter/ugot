//! What Ugot asks this server for, so that nobody has to copy a password: `/api/v1`, JSON over the same HTTPS as the page.
//!
//! | | | needs a key |
//! |---|---|---|
//! | `POST join` | `{"code","name"}` gives `{"id","password","key"?,"addresses"}`. The code is the setup code while the server belongs to nobody, one from `invites`, one from the command `link`, or the admin password. With `"password"`, the one of a device that is here already, no new device is made. A key is forgotten after a day if it was never used, and the server belongs to nobody until one was. With a key, `addresses` is empty: ask `server` | no |
//! | `GET server` | how everything is: see [`now`] | yes |
//! | `POST proton` | `{"step":"login","user","secret","human"?}`, then `code` or `mailbox` with `secret`; also `cancel` and `remove`. Answers like `server` | yes |
//! | `POST devices` | `{"name"}` gives `{"id","password"}` for a device that the asking one sets up | yes |
//! | `POST devices/remove` | `{"id"}` | yes |
//! | `POST invites` | `{"manages"}` gives `{"code","link","seconds"}` | yes |
//!
//! The key goes in `Authorization: Bearer`. There are no cookies, and whatever a browser sends for a page is refused, so no
//! website can use this. What fails says `{"error":"a_word","text":"A sentence."}`. New fields may come at any time; whatever
//! changes the ones here needs a `v2` beside this.

use crate::{
    bridge::{Step, Trouble},
    bridge_pb::UserState,
    state::{For, Right, FULL, NOT_ANY_MORE, NOT_SAVED},
    web::{clean_name, From, Web},
    invite::{link, SHORT},
    say, unix_now,
};
use axum::{
    body::to_bytes,
    extract::{Request, State as Ax},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};
use std::{
    net::IpAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::time::{sleep, timeout};

type App = Arc<Web>;
type Answer = Result<Value, Response>;
const LARGEST: usize = 16 * 1024;

pub fn routes() -> Router<App> {
    let nothing = || async { no(StatusCode::NOT_FOUND, "not_found", "There is no such thing here.") };
    Router::new()
        .route("/join", post(async |Ax(w): Ax<App>, r: Request| said(join(&w, r).await)))
        .route("/server", get(async |Ax(w): Ax<App>, r: Request| said(server(&w, r).await)))
        .route("/proton", post(async |Ax(w): Ax<App>, r: Request| said(proton(&w, r).await)))
        .route("/devices", post(async |Ax(w): Ax<App>, r: Request| said(add(&w, r).await)))
        .route("/devices/remove", post(async |Ax(w): Ax<App>, r: Request| said(remove(&w, r).await)))
        .route("/invites", post(async |Ax(w): Ax<App>, r: Request| said(invite(&w, r).await)))
        .fallback(nothing)
        .method_not_allowed_fallback(nothing)
}

fn said(a: Answer) -> Response { a.map_or_else(|no| no, |v| reply(StatusCode::OK, v)) }
fn reply(code: StatusCode, v: Value) -> Response { (code, [(header::CONTENT_TYPE, "application/json")], v.to_string()).into_response() }
pub fn no(code: StatusCode, kind: &str, text: &str) -> Response { reply(code, json!({ "error": kind, "text": text })) }
fn trouble(e: Box<dyn std::error::Error + Send + Sync>) -> Response {
    match e.downcast_ref::<Trouble>() {
        Some(t) => no(StatusCode::CONFLICT, t.kind, &t.text),
        None if e.to_string() == FULL => no(StatusCode::CONFLICT, "full", FULL),
        None if e.to_string() == NOT_SAVED => no(StatusCode::CONFLICT, "not_saved", NOT_SAVED),
        None if e.to_string() == NOT_ANY_MORE => no_key(),
        // What it was may name files of this machine.
        None => { say!("api: {e}"); no(StatusCode::CONFLICT, "failed", "That did not work. The server's log says why.") }
    }
}

fn no_key() -> Response { no(StatusCode::UNAUTHORIZED, "no_key", NO_KEY) }
const NO_KEY: &str = "This device may not manage the server.";

fn ip(r: &Request) -> IpAddr { r.extensions().get::<From>().map_or(IpAddr::from([0, 0, 0, 0]), |f| f.0) }

fn blocked(web: &Web, ip: IpAddr) -> Result<(), Response> {
    if web.failures.blocked(ip, Instant::now()) { return Err(no(StatusCode::TOO_MANY_REQUESTS, "blocked", "Too many failures. Try again in 15 minutes.")) }
    Ok(())
}
async fn wrong(web: &Web, ip: IpAddr, kind: &str, text: &str) -> Response {
    if web.failures.failed(ip, Instant::now()) { say!("api: {ip} is refused for a while after too many failures"); }
    sleep(Duration::from_secs(1)).await;
    no(StatusCode::UNAUTHORIZED, kind, text)
}

/// The device that asks, if its key is right. The right key is let in also from an address where others failed too often: it is
/// 256 random bits, so nobody finds one by trying.
async fn manager(web: &Web, h: &HeaderMap, ip: IpAddr) -> Result<String, Response> {
    let key = h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()?.strip_prefix("Bearer ")).unwrap_or_default();
    match web.state.check_key(key) {
        Some(id) => { web.owner_is_known(); Ok(id) }
        None => { blocked(web, ip)?; Err(wrong(web, ip, "no_key", NO_KEY).await) }
    }
}
/// The same with what it wants. The body may come slowly, so the device must still be allowed when it is here.
async fn wants<T: DeserializeOwned>(web: &Web, r: Request) -> Result<(String, Right, T), Response> {
    let me = manager(web, r.headers(), ip(&r)).await?;
    let (t, by) = (body(r).await?, Right::Of(me.clone()));
    web.state.allowed(&by, || ()).map_err(trouble)?;
    Ok((me, by, t))
}

async fn body<T: DeserializeOwned>(r: Request) -> Result<T, Response> {
    let bad = || no(StatusCode::BAD_REQUEST, "not_understood", "The request was not understood.");
    if !r.headers().get(header::CONTENT_TYPE).is_some_and(|t| t.as_bytes().starts_with(b"application/json")) { return Err(bad()) }
    let b = timeout(Duration::from_secs(15), to_bytes(r.into_body(), LARGEST)).await.map_err(|_| bad())?.map_err(|_| no(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "The request is too large."))?;
    serde_json::from_slice(&b).map_err(|_| bad())
}

fn name(n: &str) -> Result<String, Response> { clean_name(n).ok_or_else(|| no(StatusCode::BAD_REQUEST, "no_name", "The device needs a name.")) }

/// The addresses that a device can use right now. Bridge gets a moment to say them.
async fn addresses(web: &Web) -> Vec<String> {
    let users = timeout(Duration::from_secs(10), web.bridge.users()).await;
    users.ok().and_then(Result::ok).unwrap_or_default().into_iter().filter(|u| u.state == UserState::Connected as i32).flat_map(|u| u.addresses).collect()
}

#[derive(Deserialize)]
struct Join { code: String, name: String, #[serde(default)] password: Option<String> }

async fn join(web: &Web, r: Request) -> Answer {
    let ip = ip(&r);
    blocked(web, ip)?;
    let j: Join = body(r).await?;
    let name = name(&j.name)?;
    let here = match &j.password {
        None => None,
        Some(p) => match web.state.check_device(p).await { Some(id) => Some(id), None => return Err(wrong(web, ip, "wrong_password", "That is not the password of a device here.").await) },
    };
    let by = Right::Since(web.state.era());
    let invite = web.invites.take(&j.code, false);
    let who = match &invite {
        Some(i) => For::Guest(i.manages),
        None if web.invites.is_setup(&j.code) && !web.state.owned() => For::First,
        None if web.state.has_admin() && j.code.len() <= 1024 && web.state.is_admin(j.code).await => For::Guest(true),
        None => return Err(wrong(web, ip, "wrong_code", "That code is not right, or it was used already.").await),
    };
    web.failures.succeeded(ip);
    let made = match here {
        // It keeps its password, and gets a key if the code gives one.
        Some(id) => if who == For::Guest(false) { Ok(json!({ "id": id })) } else { web.state.give_key(&id, who == For::First, &by).map(|key| json!({ "id": id, "key": key })) },
        None => web.state.add_device(&name, who, &by).await.map(|n| json!({ "id": n.id, "password": n.password, "key": n.key })),
    };
    let mut made = made.map_err(|e| {
        if e.to_string() == NOT_ANY_MORE { return no(StatusCode::UNAUTHORIZED, "wrong_code", "That code is not right, or it was used already.") }
        if let Some(i) = invite { web.invites.give_back(i) }
        trouble(e)
    })?;
    // A key goes out at once, before the device loses patience. With it, the device asks for the rest.
    made["addresses"] = if made["key"].is_string() { json!([]) } else { addresses(web).await.into() };
    Ok(made)
}

/// `{"server":"0.2.0","bridge":{"up","version","key_store","update":{"version","needed"}?},"proton":{"step","check"?,"user","trouble":{"kind","text"}?,
/// "offline","known","signed_in","addresses","sync"?},"devices":[{"id","name","created","used"?,"you","manages","removing"}],"others"}`.
/// `step` is `start`, `working`, `code`, `mailbox` or `human`, and then `check` is Proton's page. `sync` goes from 0 to 1.
/// `known` is true for an account that is here but signed out. `others` says whether anybody else could manage the server.
/// `removing` is a device that is cut off, but the server could not write that down yet.
async fn now(web: &Web, me: &str) -> Value {
    let s = web.bridge.status();
    let users = timeout(Duration::from_secs(10), web.bridge.users()).await.ok().and_then(Result::ok);
    let user = users.as_ref().and_then(|u| u.first());
    let (step, check) = match &s.step { Step::Start => ("start", None), Step::Working => ("working", None), Step::Code => ("code", None), Step::Mailbox => ("mailbox", None), Step::Human(u) => ("human", Some(u)) };
    let devices = web.state.devices();
    json!({
        "server": env!("CARGO_PKG_VERSION"),
        "bridge": { "up": s.up && users.is_some(), "version": s.version, "key_store": !s.no_keychain, "update": s.update.map(|(v, needed)| json!({ "version": v, "needed": needed })) },
        "proton": {
            "step": step, "check": check, "user": user.map_or(&s.user, |u| &u.username), "trouble": s.trouble.map(|t| json!({ "kind": t.kind, "text": t.text })), "offline": s.offline,
            "known": user.is_some(), "signed_in": user.is_some_and(|u| u.state == UserState::Connected as i32), "addresses": user.map(|u| &u.addresses[..]).unwrap_or_default(), "sync": s.sync,
        },
        "devices": devices.iter().map(|d| json!({ "id": d.id, "name": d.name, "created": d.created, "used": d.used, "you": d.id == me, "manages": d.manages(), "removing": d.gone })).collect::<Vec<_>>(),
        "others": web.state.has_admin() || devices.iter().any(|d| d.surely_manages() && d.id != me),
        "now": unix_now(),
    })
}

async fn server(web: &Web, r: Request) -> Answer {
    let me = manager(web, r.headers(), ip(&r)).await?;
    Ok(now(web, &me).await)
}

#[derive(Deserialize)]
struct Proton { step: String, #[serde(default)] user: String, #[serde(default)] secret: String, #[serde(default)] human: bool }

async fn proton(web: &App, r: Request) -> Answer {
    let (me, _, f) = wants::<Proton>(web, r).await?;
    let b = web.bridge.clone();
    // On its own, so that a device that hangs up does not leave a step half done.
    let done = tokio::spawn(async move { Some(match f.step.as_str() {
        "login" => b.login(f.user.trim().into(), f.secret, f.human).await,
        "code" => b.code(&f.secret.split_whitespace().collect::<String>()).await,
        "mailbox" => b.mailbox(&f.secret).await,
        "cancel" => b.cancel().await,
        "remove" => b.remove_account().await,
        _ => return None,
    }) }).await;
    match done {
        Ok(Some(Ok(()))) => Ok(now(web, &me).await),
        Ok(Some(Err(e))) => Err(trouble(e)),
        Ok(None) => Err(no(StatusCode::BAD_REQUEST, "not_understood", "There is no such step.")),
        Err(e) => Err(trouble(e.into())),
    }
}

#[derive(Deserialize)]
struct Name { name: String }

async fn add(web: &Web, r: Request) -> Answer {
    let (_, by, f) = wants::<Name>(web, r).await?;
    let n = web.state.add_device(&name(&f.name)?, For::Another, &by).await.map_err(trouble)?;
    Ok(json!({ "id": n.id, "password": n.password }))
}

#[derive(Deserialize)]
struct Id { id: String }

async fn remove(web: &Web, r: Request) -> Answer {
    let (_, by, f) = wants::<Id>(web, r).await?;
    web.remove_device(&f.id, &by).map_err(trouble)?;
    Ok(json!({}))
}

#[derive(Deserialize)]
struct Invite { #[serde(default)] manages: bool }

async fn invite(web: &Web, r: Request) -> Answer {
    let (_, by, f) = wants::<Invite>(web, r).await?;
    let code = web.state.allowed(&by, || web.invites.make(f.manages)).map_err(trouble)?;
    Ok(json!({ "code": code, "link": link(&web.config.setup, &code), "seconds": SHORT }))
}
