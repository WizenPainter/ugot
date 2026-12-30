//! A small, bounded POP3 client (RFC 1939, 2595, 5034).

use crate::{net::Conn, one_line, smtp, Error, Result};
use base64::{prelude::BASE64_STANDARD, Engine as _};
use ugot_core::{Endpoint, Security};
use std::collections::HashSet;

pub struct Pop { conn: Conn, caps: HashSet<String> }

const MAX_LIST: usize = 32 << 20;

impl Pop {
    pub async fn connect(ep: &Endpoint, user: &str, password: &str) -> Result<Self> {
        let mut c = Self::reach(ep).await?;
        c.login(user, password).await?;
        Ok(c)
    }

    /// Everything up to the sign-in, encrypted as `ep` asks.
    pub async fn reach(ep: &Endpoint) -> Result<Self> { crate::sync::reach(Self::reached(ep), Self::reached(ep)).await }
    async fn reached(ep: &Endpoint) -> Result<Self> {
        let mut c = Self { conn: Conn::open(ep).await?, caps: HashSet::new() };
        c.answer().await.map_err(|e| if let Error::Server(m) = e { Error::Busy(t!("the server is not taking connections: {m}")) } else { e })?;
        if ep.security == Security::StartTls {
            if c.ask("STLS").await.is_err() { return Err(Error::Server(t!("the server does not offer an encrypted connection").into())); }
            c.conn = c.conn.upgrade().await?;
        }
        c.capabilities().await?;
        Ok(c)
    }

    async fn capabilities(&mut self) -> Result<()> {
        self.caps = match self.ask("CAPA").await {
            Ok(_) => self.lines(64 << 10).await?.iter().map(|l| l.to_ascii_uppercase()).collect(),
            Err(Error::Server(_)) => HashSet::new(),
            Err(e) => return Err(e),
        };
        Ok(())
    }

    /// The text after +OK.
    async fn answer(&mut self) -> Result<String> {
        let mut b = vec![];
        self.conn.line(&mut b, 4096).await?;
        let line = String::from_utf8_lossy(&b);
        let line = line.trim_end();
        if let Some(t) = line.strip_prefix("+OK") { return Ok(one_line(t, 300)); }
        match line.strip_prefix("-ERR") {
            Some(t) if t.trim().is_empty() => Err(Error::Server(t!("refused by the server").into())),
            Some(t) => Err(Error::Server(one_line(t, 300))),
            None => Err(Error::Server(t!("this does not look like a POP server").into())),
        }
    }
    async fn ask(&mut self, line: &str) -> Result<String> {
        self.conn.send(format!("{line}\r\n").as_bytes()).await?;
        self.answer().await
    }

    async fn login(&mut self, user: &str, password: &str) -> Result<()> {
        if [user, password].iter().any(|s| s.contains(['\r', '\n', '\0'])) { return Err(Error::SignIn(t!("The user name or password contains a character that cannot be sent").into())); }
        // PLAIN also carries letters outside ASCII, which USER and PASS may not.
        let plain = self.caps.iter().any(|c| c.strip_prefix("SASL ").is_some_and(|m| m.split(' ').any(|m| m == "PLAIN")));
        let r = if plain {
            self.conn.send(b"AUTH PLAIN\r\n").await?;
            let mut b = vec![];
            self.conn.line(&mut b, 4096).await?;
            if b.starts_with(b"+") && !b.starts_with(b"+OK") { self.ask(&BASE64_STANDARD.encode(format!("\0{user}\0{password}"))).await } else { Err(Error::Server(one_line(String::from_utf8_lossy(&b).trim_start_matches("-ERR"), 300))) }
        } else {
            match self.ask(&format!("USER {user}")).await { Ok(_) => self.ask(&format!("PASS {password}")).await, r => r }
        };
        r.map(drop).map_err(|e| match e {
            // RFC 2449 and 3206: the mailbox is in use or something is down, so it is not about the password.
            Error::Server(m) if ["[IN-USE]", "[LOGIN-DELAY]", "[SYS/"].iter().any(|c| m.to_ascii_uppercase().contains(c)) => Error::Busy(m),
            Error::Server(m) => Error::SignIn(t!("The mail server refused this sign-in ({m})")),
            e => e,
        })
    }

    /// A multi-line answer.
    async fn lines(&mut self, max: usize) -> Result<Vec<String>> {
        let (raw, whole) = self.body(max).await?;
        if !whole { return Err(Error::Server(t!("the server sent more than Ugot accepts").into())); }
        Ok(raw.split(|b| *b == b'\n').map(|l| String::from_utf8_lossy(l).trim_end().to_string()).filter(|l| !l.is_empty()).collect())
    }
    /// Up to the line with only a dot. Beyond `max` the rest is read and dropped.
    async fn body(&mut self, max: usize) -> Result<(Vec<u8>, bool)> {
        let (mut out, mut line, mut whole, mut all) = (vec![], vec![], true, 0);
        loop {
            line.clear();
            // A line cut off here can no longer be the end mark.
            let fits = self.conn.line(&mut line, 1 << 20).await?;
            if fits && matches!(line.as_slice(), b".\r\n" | b".\n") { return Ok((out, whole)); }
            all += line.len();
            if all > crate::net::HARD_LIMIT { return Err(Error::Server(t!("the server sent more than Ugot accepts").into())); }
            let text = line.strip_prefix(b".").unwrap_or(&line);
            if whole && fits && out.len() + text.len() <= max { out.extend_from_slice(text); } else { whole = false; }
        }
    }

    /// Every message there is: its number in this session and its lasting name.
    pub async fn list(&mut self) -> Result<Vec<(u32, String)>> {
        self.ask("UIDL").await.map_err(|e| if let Error::Server(_) = e { Error::Server(t!("This POP server does not tell messages apart (UIDL), so Ugot cannot use it").into()) } else { e })?;
        let lines = self.lines(MAX_LIST).await?;
        Ok(lines.iter().filter_map(|l| { let (n, id) = l.split_once(' ')?; Some((n.parse().ok()?, id.trim().to_string())) }).filter(|(_, id)| !id.is_empty() && id.len() <= 512).collect())
    }
    /// The size of every message by its number. Empty when the server does not say.
    pub async fn sizes(&mut self) -> Result<std::collections::HashMap<u32, usize>> {
        match self.ask("LIST").await { Ok(_) => {} Err(Error::Server(_)) => return Ok(Default::default()), Err(e) => return Err(e) }
        Ok(self.lines(MAX_LIST).await?.iter().filter_map(|l| { let mut w = l.split_whitespace(); Some((w.next()?.parse().ok()?, w.next()?.parse().ok()?)) }).collect())
    }
    /// The headers and some lines, or `None` when the server cannot send a part alone.
    pub async fn top(&mut self, n: u32, lines: u32) -> Result<Option<Vec<u8>>> {
        match self.ask(&format!("TOP {n} {lines}")).await { Ok(_) => Ok(Some(smtp::crlf(&self.body(4 << 20).await?.0))), Err(Error::Server(_)) => Ok(None), Err(e) => Err(e) }
    }
    /// The message, or as much of it as fits in `max`.
    pub async fn fetch(&mut self, n: u32, max: usize) -> Result<Vec<u8>> {
        self.ask(&format!("RETR {n}")).await?;
        Ok(smtp::crlf(&self.body(max).await?.0))
    }

    pub async fn quit(mut self) { let _ = tokio::time::timeout(std::time::Duration::from_secs(5), self.ask("QUIT")).await; }
}
