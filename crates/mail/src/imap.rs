//! A small IMAP client. It reads any server's answers into plain values with a
//! bound on everything, and never gives up on a response it does not understand.

pub mod erase;

use crate::{WEB_LOGIN, 
    net::{patience, Conn},
    Error, Result,
};
use base64::{prelude::BASE64_STANDARD, Engine as _};
use ugot_core::{Endpoint, Security};
use std::{borrow::Cow, collections::{HashMap, HashSet}, time::Duration};
use tokio::{sync::Notify, time::{sleep, timeout}};

/// Larger responses are skipped. A message is fetched up to 1.5 MB, so this only cuts off nonsense.
const MAX_RESPONSE: usize = 8 << 20;
/// For everything one command returns.
const MAX_REPLY: usize = 128 << 20;
const MAX_DEPTH: usize = 60;
/// For an answer that costs the server nothing. After sleep the connection may be long dead; the user should not wait a minute to find out.
const QUICK: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq)]
pub enum Val { Nil, Atom(String), Str(Vec<u8>), List(Vec<Val>) }
impl Val {
    pub fn text(&self) -> Cow<'_, str> {
        match self { Val::Atom(s) => s.into(), Val::Str(b) => String::from_utf8_lossy(b), _ => "".into() }
    }
    pub fn num(&self) -> Option<u32> { self.text().parse().ok() }
    pub fn list(&self) -> &[Val] { if let Val::List(v) = self { v } else { &[] } }
    pub fn is(&self, word: &str) -> bool { matches!(self, Val::Atom(s) if s.eq_ignore_ascii_case(word)) }
}

struct Parser<'a> { b: &'a [u8], i: usize }
impl Parser<'_> {
    /// Values up to `close`, or to the end of the line without one.
    fn values(&mut self, close: Option<u8>, depth: usize) -> Option<Vec<Val>> {
        if depth > MAX_DEPTH { return None; }
        let mut out = vec![];
        loop {
            match self.b.get(self.i) {
                None => return close.is_none().then_some(out),
                Some(c) if Some(*c) == close => { self.i += 1; return Some(out); }
                Some(b' ' | b'\r' | b'\n') => self.i += 1,
                Some(b'(') => { self.i += 1; out.push(Val::List(self.values(Some(b')'), depth + 1)?)); }
                Some(b'"') => out.push(self.quoted()?),
                Some(b'{') => out.push(self.literal()?),
                Some(b'~') if self.b.get(self.i + 1) == Some(&b'{') => { self.i += 1; out.push(self.literal()?); }
                Some(b')' | b']') => return None,
                Some(_) => out.push(self.atom()),
            }
        }
    }
    fn quoted(&mut self) -> Option<Val> {
        let mut s = vec![];
        self.i += 1;
        loop {
            match *self.b.get(self.i)? {
                b'"' => { self.i += 1; return Some(Val::Str(s)); }
                b'\\' => { s.push(*self.b.get(self.i + 1)?); self.i += 2; }
                c => { s.push(c); self.i += 1; }
            }
        }
    }
    fn literal(&mut self) -> Option<Val> {
        let end = self.i + self.b[self.i..].iter().position(|b| *b == b'\n')? + 1;
        let n = literal_len(&self.b[..end])?;
        let s = self.b.get(end..end.checked_add(n)?)?.to_vec();
        self.i = end + n;
        Some(Val::Str(s))
    }
    /// Brackets belong to the atom with everything in them: `BODY[HEADER.FIELDS (DATE)]<0>`.
    fn atom(&mut self) -> Val {
        let (start, mut inside) = (self.i, 0);
        while let Some(c) = self.b.get(self.i) {
            match c {
                b'[' => inside += 1,
                b']' if inside == 0 => break,
                b']' => inside -= 1,
                b' ' | b'(' | b')' | b'"' if inside == 0 => break,
                b'\r' | b'\n' => break,
                _ => {}
            }
            self.i += 1;
        }
        let s = String::from_utf8_lossy(&self.b[start..self.i]);
        if s.eq_ignore_ascii_case("NIL") { Val::Nil } else { Val::Atom(s.into_owned()) }
    }
}

/// `... {123}\r\n` → 123
fn literal_len(line: &[u8]) -> Option<usize> {
    let line = line.strip_suffix(b"\n")?;
    let line = line.strip_suffix(b"\r").unwrap_or(line).strip_suffix(b"}")?;
    let digits = &line[line.iter().rposition(|b| *b == b'{')? + 1..];
    let digits = std::str::from_utf8(digits.strip_suffix(b"+").unwrap_or(digits)).ok()?;
    if digits.bytes().all(|b| b.is_ascii_digit()) { digits.parse().ok() } else { None }
}

#[derive(Debug, PartialEq)]
enum Response {
    Continue,
    Status { tag: String, status: String, code: Vec<Val>, text: String },
    Data(Vec<Val>),
}

fn parse(b: &[u8]) -> Option<Response> {
    if b.starts_with(b"+") { return Some(Response::Continue); }
    let mut p = Parser { b, i: 0 };
    let tag = p.atom().text().into_owned();
    while p.b.get(p.i) == Some(&b' ') { p.i += 1; }
    let start = p.i;
    let status = p.atom().text().to_ascii_uppercase();
    if !matches!(status.as_str(), "OK" | "NO" | "BAD" | "BYE" | "PREAUTH") {
        p.i = start;
        return (tag == "*").then(|| p.values(None, 0)).flatten().map(Response::Data);
    }
    while p.b.get(p.i) == Some(&b' ') { p.i += 1; }
    let mut code = vec![];
    if p.b.get(p.i) == Some(&b'[') {
        let at = p.i;
        p.i += 1;
        match p.values(Some(b']'), 0) { Some(c) => code = c, None => p.i = at }
    }
    let text = crate::one_line(&String::from_utf8_lossy(&b[p.i.min(b.len())..]), 300);
    Some(Response::Status { tag, status, code, text })
}

/// A command. Strings can hold anything: what cannot be quoted goes as a literal.
pub struct Cmd(Vec<Vec<u8>>);
impl Cmd {
    pub fn new(s: impl Into<String>) -> Self { Self(vec![s.into().into_bytes()]) }
    fn last(&mut self) -> &mut Vec<u8> { self.0.last_mut().expect("never empty") }
    pub fn raw(mut self, s: &str) -> Self { self.last().extend_from_slice(s.as_bytes()); self }
    pub fn join(mut self, mut other: Cmd) -> Self {
        let first = other.0.remove(0);
        self.last().extend(first);
        self.0.append(&mut other.0);
        self
    }
    pub fn is_ascii(&self) -> bool { self.0.iter().all(|p| p.is_ascii()) }
    pub fn string(mut self, s: &str) -> Self {
        if !s.bytes().all(|b| (b' '..=b'~').contains(&b)) || s.len() > 900 { return self.literal(s.as_bytes()); }
        let q = format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
        self.last().extend_from_slice(q.as_bytes());
        self
    }
    pub fn literal(mut self, b: &[u8]) -> Self {
        self.last().extend_from_slice(format!("{{{}}}\r\n", b.len()).as_bytes());
        self.0.push(b.to_vec());
        self
    }
}

#[derive(Debug, Default)]
pub struct Reply {
    pub ok: bool,
    pub text: String,
    /// Response codes such as `[COPYUID 1 2 3]`, from every status line.
    pub codes: Vec<Vec<Val>>,
    pub data: Vec<Vec<Val>>,
    /// Responses that were too large or made no sense.
    pub skipped: usize,
}
impl Reply {
    pub fn expect(self, what: &str) -> Result<Self> {
        if self.ok { Ok(self) } else { Err(Error::Server(format!("{what}: {}", if self.text.is_empty() { t!("refused by the server") } else { &self.text }))) }
    }
    pub fn code(&self, name: &str) -> Option<&[Val]> { self.codes.iter().find(|c| c.first().is_some_and(|v| v.is(name))).map(|c| &c[1..]) }
    fn untagged<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a [Val]> {
        self.data.iter().filter(move |d| d.first().is_some_and(|v| v.is(name))).map(|d| &d[1..])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selected { pub validity: u32, pub next: Option<u32>, /// `None` when the server did not say, which is not the same as none.
    pub exists: Option<u32> }

/// The attributes of one message in a FETCH answer.
pub struct Item(HashMap<String, Val>);
impl Item {
    pub fn get(&self, name: &str) -> Option<&Val> { self.0.get(name) }
    pub fn uid(&self) -> u32 { self.get("UID").and_then(Val::num).unwrap_or(0) }
    pub fn flag(&self, name: &str) -> bool { self.get("FLAGS").is_some_and(|f| f.list().iter().any(|v| v.is(name))) }
    pub fn body(&mut self) -> Option<Vec<u8>> {
        let key = self.0.keys().find(|k| k.starts_with("BODY["))?.clone();
        if let Some(Val::Str(b)) = self.0.remove(&key) { Some(b) } else { None }
    }
}

pub struct ListEntry { pub path: String, pub delimiter: String, pub flags: Vec<String> }
impl ListEntry {
    pub fn has(&self, flag: &str) -> bool { self.flags.iter().any(|f| f.eq_ignore_ascii_case(flag)) }
    pub fn name(&self) -> &str { if self.delimiter.is_empty() { &self.path } else { self.path.rsplit(self.delimiter.as_str()).next().unwrap_or(&self.path) } }
}

#[derive(Clone)]
pub enum Auth { Password(String), Token(String) }

pub fn xoauth2(user: &str, token: &str) -> String { BASE64_STANDARD.encode(format!("user={user}\x01auth=Bearer {token}\x01\x01")) }

pub struct Imap { conn: Conn, tag: u32, caps: HashSet<String>, exists: Option<u32>, current: Option<String>, /// Of the open folder. `None` when the server did not say, and then its numbers prove nothing.
    pub validity: Option<u32>, /// Proton Mail Bridge names its engine in the greeting.
    pub gluon: bool, /// An answer was left half read, so what comes next cannot be told apart from it.
    pub lost: bool, /// The last list of folders had lines that could not be read.
    pub unclear: bool, /// Folders that are not opened for now, and what to say instead. They cost the line each time.
    pub shut: HashMap<String, String>, /// The folder that the server was asked to open, or to tell about, and has not answered yet.
    pub opening: Option<String>, /// Those that it has opened, or refused to.
    pub opened: HashSet<String> }

impl Imap {
    pub async fn connect(ep: &Endpoint, user: &str, auth: &Auth) -> Result<Self> {
        let mut c = Self::reach(ep).await?;
        c.login(user, auth).await?;
        Ok(c)
    }

    /// Everything up to the sign-in, encrypted as `ep` asks.
    pub async fn reach(ep: &Endpoint) -> Result<Self> { crate::sync::reach(Self::reached(ep), Self::reached(ep)).await }
    async fn reached(ep: &Endpoint) -> Result<Self> {
        let mut c = Self { conn: Conn::open(ep).await?, tag: 0, caps: HashSet::new(), exists: None, current: None, validity: None, gluon: false, lost: false, unclear: false, shut: HashMap::new(), opening: None, opened: HashSet::new() };
        let greeting = match c.response().await? {
            Some(Response::Status { status, text, code, .. }) => {
                if status == "BYE" { return Err(Error::Busy(t!("the server is not taking connections: {text}"))); }
                c.learn(&[code]);
                c.gluon = text.contains("gluon session ID");
                status
            }
            _ => return Err(Error::Server(t!("this does not look like an IMAP server").into())),
        };
        if ep.security == Security::StartTls {
            // A session that is already signed in cannot be ours: someone is in between.
            if greeting == "PREAUTH" || !c.run(Cmd::new("STARTTLS")).await?.ok { return Err(Error::Server(t!("the server does not offer an encrypted connection").into())); }
            c.conn = c.conn.upgrade().await?;
            c.caps.clear();
        }
        if c.caps.is_empty() { c.capability().await?; }
        Ok(c)
    }

    pub fn has(&self, cap: &str) -> bool { self.caps.contains(cap) }

    fn learn(&mut self, codes: &[Vec<Val>]) {
        if let Some(c) = codes.iter().find(|c| c.first().is_some_and(|v| v.is("CAPABILITY"))) {
            self.caps = c[1..].iter().map(|v| v.text().to_ascii_uppercase()).collect();
        }
    }
    async fn capability(&mut self) -> Result<()> {
        let r = self.run(Cmd::new("CAPABILITY")).await?.expect("Could not talk to the server")?;
        self.learn(&r.data);
        Ok(())
    }

    async fn login(&mut self, user: &str, auth: &Auth) -> Result<()> {
        let (mech, secret) = match auth {
            Auth::Token(t) => ("XOAUTH2", xoauth2(user, t)),
            Auth::Password(p) => ("PLAIN", BASE64_STANDARD.encode(format!("\0{user}\0{p}"))),
        };
        let r = if matches!(auth, Auth::Token(_)) || self.has("AUTH=PLAIN") {
            let tag = self.next_tag();
            let initial = self.has("SASL-IR");
            self.conn.send(format!("{tag} AUTHENTICATE {mech}{}\r\n", if initial { format!(" {secret}") } else { String::new() }).as_bytes()).await?;
            let mut r = Reply::default();
            let mut pending = (!initial).then_some(secret);
            // A second question is the error detail of XOAUTH2; an empty answer gets the verdict.
            while !self.collect(&tag, &mut r).await? { self.conn.send(format!("{}\r\n", pending.take().unwrap_or_default()).as_bytes()).await?; }
            r
        } else if self.has("LOGINDISABLED") {
            return Err(Error::Server(t!("the server does not accept passwords on this connection").into()));
        } else {
            let Auth::Password(p) = auth else { unreachable!("tokens are handled above") };
            self.run(Cmd::new("LOGIN ").string(user).raw(" ").string(p)).await?
        };
        if !r.ok {
            let busy = ["UNAVAILABLE", "INUSE", "LIMIT", "SERVERBUG"].iter().any(|c| r.code(c).is_some()) || r.text.to_lowercase().contains("too many");
            if r.code("WEBALERT").is_some() { return Err(Error::SignIn(WEB_LOGIN.into())); }
            return Err(if busy { Error::Busy(r.text) } else { Error::SignIn(t!("The mail server refused this sign-in ({})", r.text)) });
        }
        self.caps.clear();
        self.learn(&r.codes);
        self.learn(&r.data);
        if self.caps.is_empty() { self.capability().await?; }
        // 163, 126 and yeah.net open no folder for a program that has not said its name. What the server thinks of it does not matter.
        if self.has("ID") { self.run(Cmd::new(concat!("ID (\"name\" \"Ugot\" \"version\" \"", env!("CARGO_PKG_VERSION"), "\" \"vendor\" \"Ugot\")"))).await?; }
        Ok(())
    }

    /// The port of the page of a Ugot Server, which it tells whoever asks who it is, also before the sign-in.
    pub async fn page_port(&mut self) -> Option<u16> {
        if !self.has("ID") { return None }
        let r = self.run(Cmd::new("ID (\"name\" \"Ugot\")")).await.ok()?;
        page_port(r.data.iter().find(|d| d.first().is_some_and(|v| v.is("ID")))?.get(1)?.list())
    }

    fn next_tag(&mut self) -> String { self.tag += 1; format!("C{}", self.tag) }

    /// One whole response with its literals. `None` when it had to be skipped.
    async fn response(&mut self) -> Result<Option<Response>> { Ok(self.read().await?.1) }
    async fn read(&mut self) -> Result<(usize, Option<Response>)> {
        let (mut buf, mut whole) = (vec![], true);
        loop {
            if !whole { buf.clear(); }
            let start = buf.len();
            whole &= self.conn.line(&mut buf, MAX_RESPONSE).await?;
            // Only this line: the end of a literal before it is mail content and may look like a marker.
            let Some(n) = literal_len(&buf[if whole { start } else { 0 }..]) else { break };
            whole &= buf.len() + n <= MAX_RESPONSE;
            self.conn.exact(&mut buf, n, whole).await?;
        }
        Ok((buf.len(), if whole { parse(&buf) } else { None }))
    }

    /// Collects responses until the tagged one (true) or a request for more input (false).
    async fn collect(&mut self, tag: &str, r: &mut Reply) -> Result<bool> {
        let mut size = 0;
        loop {
            let (n, response) = self.read().await?;
            // Small responses take far more room in memory than on the wire.
            size += n + 128;
            if size > MAX_REPLY { return Err(Error::Server(t!("the server sent more than Ugot accepts").into())); }
            match response {
                None => r.skipped += 1,
                Some(Response::Continue) => return Ok(false),
                Some(Response::Data(d)) => r.data.push(d),
                Some(Response::Status { tag: t, status, code, text }) => {
                    if !code.is_empty() { r.codes.push(code); }
                    if t == tag { r.ok = status == "OK"; r.text = text; return Ok(true); }
                    if status == "BYE" { return Err(Error::Network(t!("the server ended the session: {text}"))); }
                }
            }
        }
    }

    /// Everything but what erases, see [`erase`].
    pub async fn run(&mut self, cmd: Cmd) -> Result<Reply> {
        if erase::erases(&cmd.0) { return Err(Error::Invalid("erasing takes a proof".into())); }
        self.send(cmd).await
    }
    async fn send(&mut self, cmd: Cmd) -> Result<Reply> {
        if self.lost { return Err(Error::Network(t!("the server sent more than Ugot accepts").into())); }
        self.lost = true;
        let tag = self.next_tag();
        let mut r = Reply::default();
        let mut parts = cmd.0;
        parts[0].splice(0..0, format!("{tag} ").into_bytes());
        parts.last_mut().expect("never empty").extend_from_slice(b"\r\n");
        for (i, part) in parts.iter().enumerate() {
            if i > 0 && self.collect(&tag, &mut r).await? { self.lost = false; return Ok(r); }
            self.conn.send(part).await?;
        }
        while !self.collect(&tag, &mut r).await? {}
        self.lost = false;
        Ok(r)
    }

    /// Always asks the server, because counts and UIDNEXT are only fresh right after SELECT.
    pub async fn select(&mut self, path: &str) -> Result<Selected> { self.open("SELECT", path).await }
    pub async fn examine(&mut self, path: &str) -> Result<Selected> { self.open("EXAMINE", path).await }
    /// For a search, where being in the folder is all that matters.
    pub async fn enter(&mut self, path: &str) -> Result<()> {
        if self.current.as_deref() != Some(path) { self.select(path).await?; }
        Ok(())
    }
    async fn open(&mut self, verb: &str, path: &str) -> Result<Selected> {
        (self.current, self.validity) = (None, None);
        let r = self.ask(path, Cmd::new(format!("{verb} ")).string(path)).await?;
        self.opened.insert(path.into());
        let r = r.expect("Could not open a folder")?;
        self.current = Some(path.into());
        let code = |n| r.code(n).and_then(|c| c.first()).and_then(Val::num);
        self.exists = r.data.iter().rev().find(|d| d.get(1).is_some_and(|v| v.is("EXISTS"))).and_then(|d| d[0].num());
        self.validity = code("UIDVALIDITY");
        Ok(Selected { validity: self.validity.unwrap_or(1), next: code("UIDNEXT"), exists: self.exists })
    }

    /// How a folder is, without opening it.
    pub async fn status(&mut self, path: &str, items: &str) -> Result<Reply> { self.ask(path, Cmd::new("STATUS ").string(path).raw(&format!(" ({items})"))).await }
    /// Some servers hang up over one folder. Which one it was is known by this.
    async fn ask(&mut self, path: &str, cmd: Cmd) -> Result<Reply> {
        if let Some(why) = self.shut.get(path) { return Err(Error::Server(why.clone())); }
        if !self.lost { self.opening = Some(path.into()); }
        let r = self.run(cmd).await?;
        self.opening = None;
        Ok(r)
    }

    pub async fn list(&mut self) -> Result<Vec<ListEntry>> {
        let mut r = self.run(Cmd::new("LIST \"\" \"*\"")).await?.expect("Could not list the folders")?;
        // Some servers only tell which folder is Sent when asked.
        let roles = |r: &Reply| r.untagged("LIST").any(|l| l.first().is_some_and(|f| f.list().iter().any(|v| ["\\Sent", "\\Trash", "\\All", "\\Archive"].iter().any(|u| v.is(u)))));
        // A folder that is only missing because its line was not understood is still there.
        let line = |l: &&[Val]| l.len() >= 3 && !matches!(l[2], Val::List(_));
        let odd = |r: &Reply| r.skipped > 0 || !r.untagged("LIST").all(|l| line(&l));
        self.unclear = odd(&r);
        if !roles(&r) && self.has("SPECIAL-USE") {
            let more = self.run(Cmd::new("LIST \"\" \"*\" RETURN (SPECIAL-USE)")).await?;
            if more.ok && roles(&more) { self.unclear |= odd(&more); r = more; }
        }
        let entries = r.untagged("LIST").filter(line);
        Ok(entries.map(|l| ListEntry { flags: l[0].list().iter().map(|v| v.text().into_owned()).collect(), delimiter: l[1].text().into_owned(), path: l[2].text().into_owned() }).collect())
    }

    pub async fn search(&mut self, criteria: Cmd) -> Result<Vec<u32>> {
        let mut cmd = Cmd::new("UID SEARCH ");
        cmd.last().extend_from_slice(&criteria.0[0]);
        cmd.0.extend_from_slice(&criteria.0[1..]);
        let r = self.run(cmd).await?.expect("Could not search a folder")?;
        if r.skipped > 0 { return Err(Error::Server(t!("the search result could not be read").into())); }
        let mut v: Vec<u32> = r.untagged("SEARCH").flatten().filter_map(Val::num).collect();
        v.sort_unstable();
        v.dedup();
        Ok(v)
    }

    /// The messages after `last` in this folder, which `at` tells about. Some servers also name the last one, however old.
    ///
    /// Proton Mail Bridge refuses to look for numbers in an empty folder: "no such message". It is not asked then, and if it
    /// refuses all the same, that proves nothing. The folder is opened again, and only a count of zero means that it is empty.
    pub async fn after(&mut self, path: &str, at: &mut Selected, last: u32) -> Result<Vec<u32>> {
        if at.exists == Some(0) { return Ok(vec![]); }
        match self.search(Cmd::new(format!("UID {}:*", last.saturating_add(1)))).await {
            Err(Error::Server(why)) => {
                let now = self.select(path).await?;
                if now.exists != Some(0) || now.validity != at.validity { return Err(Error::Server(why)); }
                *at = now;
                Ok(vec![])
            }
            r => r,
        }
    }

    /// The messages that came back, and how many answers could not be read.
    pub async fn fetch(&mut self, set: &str, items: &str) -> Result<(Vec<Item>, usize)> {
        let r = self.run(Cmd::new(format!("UID FETCH {set} {items}"))).await?.expect("Could not read messages")?;
        let (mut out, mut skipped): (Vec<Item>, usize) = (vec![], r.skipped);
        for d in r.data {
            if !d.get(1).is_some_and(|v| v.is("FETCH")) { continue; }
            let Some(Val::List(attrs)) = d.into_iter().nth(2) else { skipped += 1; continue };
            let mut map = HashMap::new();
            let mut it = attrs.into_iter();
            while let (Some(k), Some(v)) = (it.next(), it.next()) { map.insert(k.text().to_ascii_uppercase(), v); }
            let item = Item(map);
            // Without a number it is news about flags that nobody asked for, or an answer that cannot be read.
            if item.uid() != 0 { out.push(item); } else if item.0.keys().any(|k| k != "FLAGS" && k != "MODSEQ") { skipped += 1; }
        }
        Ok((out, skipped))
    }

    /// Rests until the server reports news, `wake` fires or `limit` passes.
    pub async fn idle(&mut self, wake: &Notify, limit: Duration) -> Result<()> {
        if !self.has("IDLE") {
            tokio::select! { _ = wake.notified() => {} _ = sleep(limit) => {} }
            let alive = timeout(patience().min(QUICK), self.run(Cmd::new("NOOP"))).await.unwrap_or_else(|_| Err(Error::Network(t!("the server stopped answering").into())));
            return alive.map(drop);
        }
        // Some servers repeat the current count when IDLE starts; that is not news.
        let exists = self.exists;
        let news = |r: &Reply| r.data.iter().any(|d| d.get(1).is_some_and(|v| v.is("EXPUNGE") || v.is("FETCH") || v.is("EXISTS") && d[0].num() != exists));
        let tag = self.next_tag();
        let mut r = Reply::default();
        self.conn.send(format!("{tag} IDLE\r\n").as_bytes()).await?;
        if self.collect(&tag, &mut r).await? {
            // Refused: rest without it rather than ask again and again.
            self.caps.remove("IDLE");
            return Ok(());
        }
        let end = sleep(limit);
        tokio::pin!(end);
        while !news(&r) {
            tokio::select! {
                got = self.conn.readable() => {
                    got?;
                    match timeout(patience(), self.read()).await.map_err(|_| Error::Network(t!("the server stopped answering").into()))??.1 {
                        Some(Response::Data(d)) => r.data = vec![d],
                        Some(Response::Status { status, text, .. }) if status == "BYE" => return Err(Error::Network(text)),
                        _ => {}
                    }
                }
                _ = wake.notified() => break,
                _ = &mut end => break,
            }
        }
        self.conn.send(b"DONE\r\n").await?;
        let done = async { while !self.collect(&tag, &mut r).await? {} Ok(()) };
        timeout(patience().min(QUICK), done).await.unwrap_or_else(|_| Err(Error::Network(t!("the server stopped answering").into())))
    }
}

/// The UIDVALIDITY of the folder that they were copied to.
pub fn copied_under(r: &Reply) -> Option<u32> { r.codes.iter().find(|c| c.len() >= 4 && c[0].is("COPYUID")).and_then(|c| c[1].num()) }

/// The Message-ID in the ENVELOPE.
pub fn envelope_id(i: &Item) -> Option<String> { crate::mime::message_id(&i.get("ENVELOPE")?.list().get(9)?.text()) }

/// `[1, 2, 3, 7]` → `1:3,7`
pub fn uid_set(uids: &[u32]) -> String {
    let mut v = uids.to_vec();
    v.sort_unstable();
    v.dedup();
    let mut runs: Vec<(u32, u32)> = vec![];
    for u in v {
        match runs.last_mut() { Some((_, end)) if *end + 1 == u => *end = u, _ => runs.push((u, u)) }
    }
    runs.iter().map(|(a, b)| if a == b { a.to_string() } else { format!("{a}:{b}") }).collect::<Vec<_>>().join(",")
}

/// Old UID → new UID from every COPYUID in the reply. `None` when the server sent none.
pub fn copied_uids(r: &Reply) -> Option<HashMap<u32, u32>> {
    let expand = |v: &Val| -> Vec<u32> {
        let mut out = vec![];
        for part in v.text().split(',') {
            let (a, b) = part.split_once(':').unwrap_or((part, part));
            let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) else { continue };
            out.extend((a.min(b)..=a.max(b)).take(10_000));
            if out.len() > 100_000 { break; }
        }
        out
    };
    let mut map = None;
    for c in r.codes.iter().filter(|c| c.len() >= 4 && c[0].is("COPYUID")) {
        let (from, to) = (expand(&c[2]), expand(&c[3]));
        if from.len() == to.len() { map.get_or_insert_with(HashMap::new).extend(from.into_iter().zip(to)); }
    }
    map
}

fn page_port(says: &[Val]) -> Option<u16> {
    let of = |name: &str| says.chunks_exact(2).find(|p| p[0].text().eq_ignore_ascii_case(name)).map(|p| p[1].text());
    (of("name")? == "Ugot Server").then(|| of("page-port")?.parse().ok().filter(|p| *p != 0))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(s: &str) -> Option<Vec<Val>> { if let Some(Response::Data(d)) = parse(s.as_bytes()) { Some(d) } else { None } }

    #[test]
    fn where_a_server_says_its_page_is() {
        let p = |s: &str| page_port(data(&format!("* ID {s}\r\n")).unwrap()[1].list());
        assert_eq!(p(r#"("name" "Ugot Server" "page-port" "9443")"#), Some(9443));
        for no in [r#"("name" "Ugot Server")"#, r#"("name" "Other" "page-port" "9443")"#, r#"("name" "Ugot Server" "page-port" "0")"#, r#"("name" "Ugot Server" "page-port" "99999")"#, r#"("name" "Ugot Server" "page-port" "evil.example:443")"#, r#"("name" "Ugot Server" "page-port")"#, "NIL", "()"] { assert_eq!(p(no), None, "{no}") }
    }

    #[test]
    fn reads_what_servers_send() {
        let d = data("* 7 FETCH (UID 9 FLAGS (\\Seen $x) BODY[HEADER.FIELDS (DATE)]<0> {5}\r\na)\r\n\" X \"q\\\"\\\\\" Y NIL)\r\n").unwrap();
        let v = d[2].list();
        assert_eq!(v[5], Val::Str(b"a)\r\n\"".to_vec()));
        assert_eq!((v[4].text().as_ref(), &v[7], &v[9]), ("BODY[HEADER.FIELDS (DATE)]<0>", &Val::Str(b"q\"\\".to_vec()), &Val::Nil));
        let Some(Response::Status { tag, code, text, .. }) = parse(b"C1 OK [COPYUID 1 3:4,9 10:12] Done (ok\r\n") else { panic!() };
        assert_eq!((tag.as_str(), text.as_str()), ("C1", "Done (ok"));
        let map = copied_uids(&Reply { codes: vec![code], ..Default::default() }).unwrap();
        assert_eq!((map[&3], map[&4], map[&9]), (10, 11, 12));
    }

    #[test]
    fn nonsense_is_refused_without_harm() {
        for s in ["* 1 FETCH (UID", "* 1 FETCH )", "* 1 FETCH \"abc", "* ]", "", "\r\n", "* 1 FETCH {99999999999999999999}\r\n", "* 1 FETCH {50}\r\nshort", "* OK [", "* \u{0}"] { parse(s.as_bytes()); }
        assert_eq!(data(&format!("* X {}", "(".repeat(1_000_000))), None);
        assert_eq!(copied_uids(&Reply { codes: vec![vec![Val::Atom("COPYUID".into()), Val::Atom("1".into()), Val::Atom("1:4294967295".into()), Val::Atom("1".into())]], ..Default::default() }), None);
        assert_eq!(literal_len(b"x {-1}\r\n"), None);
    }

    /// Bridge answers "no such message" in an empty folder. The same words about a folder with mail in it must never read as "empty".
    #[tokio::test]
    async fn only_a_count_of_zero_means_empty() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        // How many messages each SELECT tells of, and what comes of the search.
        for (counts, asks, empty) in [(&["0"][..], 0, true), (&["3", "0"], 1, true), (&["3", "3"], 1, false), (&["", ""], 1, false), (&["", "0"], 1, true)] {
            let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let ep = Endpoint::new("127.0.0.1", server.local_addr().unwrap().port(), Security::None);
            let serve = tokio::spawn(async move {
                let mut c = BufReader::new(server.accept().await.unwrap().0);
                c.write_all(b"* OK [CAPABILITY IMAP4rev1] Hello\r\n").await.unwrap();
                let (mut line, mut n, mut asked) = (String::new(), 0, 0);
                while { line.clear(); c.read_line(&mut line).await.unwrap_or(0) > 0 } {
                    let tag = line.split(' ').next().unwrap();
                    let answer = if line.contains("SELECT") {
                        n += 1;
                        let count = counts[n - 1];
                        format!("{}* OK [UIDVALIDITY 7] Ok\r\n{tag} OK Done\r\n", if count.is_empty() { String::new() } else { format!("* {count} EXISTS\r\n") })
                    } else { asked += 1; format!("{tag} NO no such message\r\n") };
                    c.write_all(answer.as_bytes()).await.unwrap();
                }
                (n, asked)
            });
            let mut imap = Imap::reach(&ep).await.unwrap();
            let mut at = imap.select("INBOX").await.unwrap();
            let got = imap.after("INBOX", &mut at, 4).await;
            assert_eq!((got.is_ok_and(|v| v.is_empty()), at.exists == Some(0)), (empty, empty), "{counts:?}");
            drop(imap);
            assert_eq!(serve.await.unwrap(), (counts.len(), asks), "{counts:?}");
        }
    }

    #[test]
    fn strings_cannot_break_out_of_a_command() {
        assert_eq!(Cmd::new("A ").string("a\"\\b").0, [b"A \"a\\\"\\\\b\"".to_vec()]);
        assert_eq!(Cmd::new("A ").string("x\r\nC9 DELETE INBOX").0, [b"A {18}\r\n".to_vec(), b"x\r\nC9 DELETE INBOX".to_vec()]);
        assert_eq!(uid_set(&[7, 1, 3, 2, 3]), "1:3,7");
    }
}
