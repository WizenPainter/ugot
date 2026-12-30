//! A small JMAP client (RFC 8620 and 8621). Credentials go to the server that
//! holds the session and to the addresses the session names, nowhere else.

use crate::{discover::may_follow, imap::Auth, net::patience, one_line, trust::Judge, Error, Result};
use base64::{prelude::BASE64_STANDARD, Engine as _};
use ugot_core::ServerSettings;
use reqwest::{header, Response, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashMap, time::Duration};
use url::Url;

const CORE: &str = "urn:ietf:params:jmap:core";
const MAIL: &str = "urn:ietf:params:jmap:mail";
const SUBMISSION: &str = "urn:ietf:params:jmap:submission";
const MAX_ANSWER: usize = 32 << 20;
/// Servers send a sign of life this often, in seconds.
const PING: u64 = 60;

/// How a server wants to be shown the password. API tokens are bearer tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme { Basic, Bearer }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    #[serde(default)] capabilities: HashMap<String, Value>,
    #[serde(default)] accounts: HashMap<String, SessionAccount>,
    #[serde(default)] primary_accounts: HashMap<String, String>,
    api_url: String,
    download_url: String,
    upload_url: String,
    #[serde(default)] event_source_url: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionAccount { #[serde(default)] is_read_only: bool, #[serde(default)] account_capabilities: HashMap<String, Value> }

pub struct Jmap { http: reqwest::Client, judge: Judge, credentials: header::HeaderValue, base: Url, session: Session, account: String, pub scheme: Scheme, pub max_get: usize, pub max_set: usize }

/// A message that was in a bin and nowhere else, or Ugot's own draft, and what the server called its state then. Only made in this file.
pub struct Binned { id: String, state: String }

/// The mailboxes a message is in.
pub fn boxes(e: &Value) -> Vec<&str> { e["mailboxIds"].as_object().into_iter().flatten().filter(|(_, v)| **v == true).map(|(k, _)| k.as_str()).collect() }

/// Whether this call can erase mail, also where a value is only named (`#`) and comes from another answer. A mailbox goes only empty.
fn erases(name: &str, args: &Value) -> bool {
    args.as_object().into_iter().flatten().filter(|(_, v)| !v.is_null() && **v != false).any(|(k, _)| match k.trim_start_matches('#') {
        "destroy" => name != "Mailbox/set",
        "onDestroyRemoveEmails" | "onSuccessDestroyEmail" | "onSuccessDestroyOriginal" => true,
        _ => false,
    })
}

/// What one method answered, or the type of its error.
pub type Answer = std::result::Result<Value, String>;

fn is_loopback(u: &Url) -> bool { match u.host() { Some(url::Host::Ipv4(a)) => a.is_loopback(), Some(url::Host::Ipv6(a)) => a.is_loopback(), _ => false } }
/// Encrypted, or on this computer.
pub(crate) fn is_safe(u: &Url) -> bool { u.scheme() == "https" || u.scheme() == "http" && is_loopback(u) }

fn client(url: &Url, trusted: Option<&str>) -> Result<(reqwest::Client, Judge)> {
    let judge = Judge::new(url.host_str().unwrap_or_default(), trusted)?;
    let http = reqwest::Client::builder().tls_backend_preconfigured(judge.config()?).redirect(reqwest::redirect::Policy::none()).connect_timeout(patience().min(Duration::from_secs(20))).read_timeout(patience() * 5 / 2).build();
    Ok((http.map_err(|e| Error::Server(e.to_string()))?, judge))
}

fn start(s: &ServerSettings) -> Result<Url> {
    let typed = s.jmap_url.clone().unwrap_or_else(|| format!("https://{}/.well-known/jmap", s.incoming.host));
    Url::parse(typed.trim()).ok().filter(is_safe).ok_or_else(|| Error::Invalid("A JMAP address has to start with https://".into()))
}

/// Where the session really is. Asked without credentials, so that none go to a place that only points elsewhere.
pub async fn locate(s: &ServerSettings) -> Result<Url> {
    let first = start(s)?;
    let (http, judge) = client(&first, s.incoming.trusted.as_deref())?;
    let mut url = first.clone();
    for hop in 1.. {
        let res = http.get(url.clone()).timeout(Duration::from_secs(20)).send().await.map_err(|e| offline(&judge, &e))?;
        if !res.status().is_redirection() { break; }
        let to = res.headers().get(header::LOCATION).and_then(|l| l.to_str().ok()).and_then(|l| url.join(l).ok());
        let near = |u: &Url| u.origin() == url.origin();
        url = to.filter(|u| hop <= 3 && (near(u) || may_follow(hop, u))).ok_or_else(|| Error::Server(t!("this JMAP address leads nowhere").into()))?;
    }
    Ok(url)
}

fn offline(judge: &Judge, e: &reqwest::Error) -> Error {
    if let Some(e) = judge.objection() { return e; }
    // The outer message only says that a request failed, and names the address.
    let mut why: &dyn std::error::Error = e;
    while let Some(s) = why.source() { why = s; }
    Error::Network(if e.is_timeout() { t!("the server stopped answering").into() } else { t!("could not reach the mail server: {}", one_line(&why.to_string(), 200)) })
}

async fn read(judge: &Judge, mut res: Response, max: usize) -> Result<Vec<u8>> {
    let mut body = vec![];
    while let Some(c) = res.chunk().await.map_err(|e| offline(judge, &e))? {
        body.extend_from_slice(&c);
        if body.len() > max { return Err(Error::Server(t!("the server sent more than Ugot accepts").into())); }
    }
    Ok(body)
}

fn refused(status: StatusCode, body: &[u8]) -> Error {
    let detail = serde_json::from_slice::<Value>(body).ok().and_then(|v| v["detail"].as_str().or(v["title"].as_str()).map(|s| one_line(s, 200)));
    let text = detail.unwrap_or_else(|| t!("the server answered {status}"));
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Error::SignIn(t!("The mail server refused this sign-in ({text})")),
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => Error::Busy(text),
        StatusCode::BAD_GATEWAY | StatusCode::GATEWAY_TIMEOUT => Error::Network(text),
        _ => Error::Server(text),
    }
}

impl Jmap {
    /// `known` is the scheme that worked last time, so that a wrong guess is not repeated at every connection.
    pub async fn connect(s: &ServerSettings, auth: &Auth, known: Option<Scheme>) -> Result<Self> {
        let url = start(s)?;
        let (http, judge) = client(&url, s.incoming.trusted.as_deref())?;
        let secret = match auth { Auth::Password(p) | Auth::Token(p) => p };
        let guess = if matches!(auth, Auth::Token(_)) || secret.starts_with("fmu") || secret.len() >= 60 { Scheme::Bearer } else { Scheme::Basic };
        let other = if guess == Scheme::Basic { Scheme::Bearer } else { Scheme::Basic };
        let order = match known { Some(k) => vec![k], None => vec![guess, other] };
        let mut last = Error::SignIn(t!("The mail server refused this sign-in").into());
        for scheme in order {
            let value = match scheme { Scheme::Bearer => format!("Bearer {secret}"), Scheme::Basic => format!("Basic {}", BASE64_STANDARD.encode(format!("{}:{secret}", s.username))) };
            let mut credentials = header::HeaderValue::from_str(&value).map_err(|_| Error::SignIn(t!("The password contains a character that cannot be sent").into()))?;
            credentials.set_sensitive(true);
            let res = http.get(url.clone()).header(header::AUTHORIZATION, &credentials).header(header::ACCEPT, "application/json").timeout(Duration::from_secs(60)).send().await.map_err(|e| offline(&judge, &e))?;
            let status = res.status();
            if status.is_redirection() { return Err(Error::Server(t!("the JMAP address has moved. Add the account again to find it").into())); }
            let body = read(&judge, res, 1 << 20).await?;
            if status == StatusCode::UNAUTHORIZED { last = refused(status, &body); continue; }
            if !status.is_success() { return Err(refused(status, &body)); }
            let session: Session = serde_json::from_slice(&body).map_err(|_| Error::Server(t!("this does not look like a JMAP server").into()))?;
            return Self::enter(http, judge, credentials, url, session, scheme);
        }
        Err(last)
    }

    fn enter(http: reqwest::Client, judge: Judge, credentials: header::HeaderValue, base: Url, session: Session, scheme: Scheme) -> Result<Self> {
        let account = session.primary_accounts.get(MAIL).cloned().filter(|a| session.accounts.contains_key(a)).ok_or_else(|| Error::Server(t!("this sign-in gives no access to mail").into()))?;
        if session.accounts[&account].is_read_only { return Err(Error::Server(t!("this sign-in may only read mail. Ugot also needs permission to change it").into())); }
        let limit = |k: &str, most: usize| session.capabilities.get(CORE).and_then(|c| c[k].as_u64()).map_or(most, |n| (n as usize).clamp(1, most));
        let (max_get, max_set) = (limit("maxObjectsInGet", 500), limit("maxObjectsInSet", 100));
        Ok(Self { http, judge, credentials, base, session, account, scheme, max_get, max_set })
    }

    pub fn can_send(&self) -> bool { self.session.capabilities.contains_key(SUBMISSION) && self.session.accounts[&self.account].account_capabilities.contains_key(SUBMISSION) }

    /// An address the session names, with the blanks filled in.
    fn address(&self, template: &str, blanks: &[(&str, &str)]) -> Result<Url> {
        let mut s = template.to_string();
        for (k, v) in blanks { s = s.replace(&format!("{{{k}}}"), &url::form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>().replace('+', "%20")); }
        // A server out on the network has no business sending us to this computer.
        self.base.join(&s).ok().filter(|u| is_safe(u) && (!is_loopback(u) || is_loopback(&self.base))).ok_or_else(|| Error::Server(t!("the server gave an address that is not safe to use").into()))
    }

    async fn send(&self, r: reqwest::RequestBuilder, max: usize) -> Result<Vec<u8>> {
        let res = r.header(header::AUTHORIZATION, &self.credentials).send().await.map_err(|e| offline(&self.judge, &e))?;
        let status = res.status();
        let body = read(&self.judge, res, if status.is_success() { max } else { 1 << 20 }).await?;
        if status.is_success() { Ok(body) } else { Err(refused(status, &body)) }
    }

    /// Runs methods in order; `accountId` is filled in. Everything but what erases mail.
    pub async fn call<const N: usize>(&self, calls: [(&str, Value); N]) -> Result<[Answer; N]> {
        if calls.iter().any(|(name, a)| erases(name, a)) { return Err(Error::Invalid("erasing takes a proof".into())); }
        self.send_calls(calls).await
    }
    async fn send_calls<const N: usize>(&self, calls: [(&str, Value); N]) -> Result<[Answer; N]> {
        let calls: Vec<Value> = calls.into_iter().enumerate().map(|(i, (name, mut args))| { args["accountId"] = json!(self.account); json!([name, args, i.to_string()]) }).collect();
        let mut using = vec![CORE, MAIL];
        if self.can_send() { using.push(SUBMISSION); }
        let body = serde_json::to_vec(&json!({ "using": using, "methodCalls": calls })).map_err(|e| Error::Invalid(e.to_string()))?;
        let r = self.http.post(self.address(&self.session.api_url, &[])?).header(header::CONTENT_TYPE, "application/json").timeout(Duration::from_secs(120)).body(body);
        let mut v: Value = serde_json::from_slice(&self.send(r, MAX_ANSWER).await?).map_err(|_| Error::Server(t!("the server gave an unreadable answer").into()))?;
        let mut out: [Answer; N] = std::array::from_fn(|_| Err("noAnswer".into()));
        for r in v["methodResponses"].as_array_mut().into_iter().flatten() {
            let Some(slot) = r[2].as_str().and_then(|i| i.parse::<usize>().ok()).and_then(|i| out.get_mut(i)) else { continue };
            // An extra answer, such as the one for onSuccessUpdateEmail, comes after the one that was asked for.
            if slot.as_ref().is_err_and(|e| e == "noAnswer") { *slot = if r[0] == "error" { Err(one_line(r[1]["type"].as_str().unwrap_or("unknown"), 100)) } else { Ok(r[1].take()) }; }
        }
        Ok(out)
    }
    /// Whether this may be erased for good: only if every mailbox it is in is a bin right now. Or else the message as it is, with the `state` of that look, and null without one.
    pub async fn binned(&self, id: &str, bins: &[&str]) -> Result<std::result::Result<Binned, Value>> { self.proof(id, |e| boxes(e).iter().all(|b| bins.contains(b))).await }
    /// The draft that Ugot has made to send a message, if nobody has touched it since.
    pub async fn own_draft(&self, id: &str, only: &str) -> Result<Option<Binned>> { Ok(self.proof(id, |e| boxes(e) == [only] && e["keywords"]["$draft"] == true).await?.ok()) }
    async fn proof(&self, id: &str, fits: impl Fn(&Value) -> bool) -> Result<std::result::Result<Binned, Value>> {
        let v = self.one("Email/get", json!({ "ids": [id], "properties": ["id", "mailboxIds", "keywords"] })).await?;
        let there = v["list"].as_array().into_iter().flatten().find(|e| e["id"] == id).cloned();
        let unclear = || Error::Server(t!("the server gave an incomplete answer").into());
        let Some(e) = there else { return if v["notFound"].as_array().is_some_and(|n| n.iter().any(|x| x == id)) { Ok(Err(Value::Null)) } else { Err(unclear()) } };
        if boxes(&e).is_empty() { return Err(unclear()); }
        let state = v["state"].as_str().ok_or_else(unclear)?;
        if !fits(&e) { let mut e = e; e["state"] = state.into(); return Ok(Err(e)); }
        Ok(Ok(Binned { id: id.into(), state: state.into() }))
    }
    /// The only way to erase mail for good, see also `imap::erase`. `None` if anything has changed since it was looked at.
    pub async fn erase(&self, one: Binned) -> Result<Option<Value>> {
        let [a] = self.send_calls([("Email/set", json!({ "destroy": [one.id], "ifInState": one.state }))]).await?;
        match a { Err(e) if e == "stateMismatch" => Ok(None), a => a.map(Some).map_err(|e| Error::Server(t!("the server could not do this: {e}"))) }
    }
    pub async fn one(&self, name: &str, args: Value) -> Result<Value> {
        let [a] = self.call([(name, args)]).await?;
        a.map_err(|e| Error::Server(t!("the server could not do this: {e}")))
    }

    pub async fn download(&self, blob: &str, max: usize) -> Result<Vec<u8>> {
        let url = self.address(&self.session.download_url, &[("accountId", &self.account), ("blobId", blob), ("type", "application/octet-stream"), ("name", "file")])?;
        self.send(self.http.get(url), max).await
    }
    /// Returns the name of the stored data.
    pub async fn upload(&self, data: &[u8]) -> Result<String> {
        let url = self.address(&self.session.upload_url, &[("accountId", &self.account)])?;
        let r = self.http.post(url).header(header::CONTENT_TYPE, "message/rfc822").body(data.to_vec());
        let v: Value = serde_json::from_slice(&self.send(r, 1 << 20).await?).unwrap_or_default();
        v["blobId"].as_str().map(Into::into).ok_or_else(|| Error::Server(t!("the server did not take the message").into()))
    }

    /// Hears about changes as they happen, if the server offers that.
    pub async fn listen(&self) -> Option<Events> {
        if self.session.event_source_url.is_empty() { return None; }
        let url = self.address(&self.session.event_source_url, &[("types", "Email"), ("closeafter", "no"), ("ping", &PING.to_string())]).ok()?;
        let r = self.http.get(url).header(header::AUTHORIZATION, &self.credentials).header(header::ACCEPT, "text/event-stream").send();
        let res = tokio::time::timeout(Duration::from_secs(20), r).await.ok()?.ok()?;
        let kind = res.headers().get(header::CONTENT_TYPE).and_then(|t| t.to_str().ok()).unwrap_or_default();
        (res.status().is_success() && kind.starts_with("text/event-stream")).then_some(Events { res, line: vec![], state: false })
    }
}

pub struct Events { res: Response, line: Vec<u8>, state: bool }
impl Events {
    /// Waits for the next change. False when the line is gone. `heard` is told of every sign of life. Safe to cancel.
    pub async fn changed(&mut self, heard: impl Fn()) -> bool {
        loop {
            let Ok(Some(chunk)) = self.res.chunk().await else { return false };
            heard();
            if self.feed(&chunk) { return true; }
        }
    }
    fn feed(&mut self, chunk: &[u8]) -> bool {
        let mut changed = false;
        for &b in chunk {
            if b != b'\n' && b != b'\r' { if self.line.len() < 1000 { self.line.push(b); } continue; }
            if self.line.starts_with(b"event:") { self.state = self.line[6..].trim_ascii() == b"state"; }
            if self.line.starts_with(b"data:") && self.state { changed = true; }
            self.line.clear();
        }
        changed
    }
}

#[test]
fn nothing_else_erases() {
    for (name, a) in [("Email/set", json!({ "destroy": ["M1"] })), ("Email/set", json!({ "#destroy": { "resultOf": "0", "name": "Email/query", "path": "/ids" } })), ("Mailbox/set", json!({ "destroy": ["P1"], "onDestroyRemoveEmails": true })),
        ("EmailSubmission/set", json!({ "create": {}, "onSuccessDestroyEmail": ["#s"] })), ("Email/copy", json!({ "create": {}, "onSuccessDestroyOriginal": true }))] { assert!(erases(name, &a), "{name} {a}"); }
    for (name, a) in [("Mailbox/set", json!({ "destroy": ["P1"], "onDestroyRemoveEmails": false })), ("Email/set", json!({ "update": { "destroy": { "keywords/$seen": true } }, "destroy": null })), ("Email/get", json!({ "ids": ["destroy"] }))] { assert!(!erases(name, &a), "{name} {a}"); }
}
