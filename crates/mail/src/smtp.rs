//! Just enough SMTP to hand one finished message to the user's own server.

use crate::{imap::{xoauth2, Auth}, net::Conn, one_line, Error, Result};
use base64::{prelude::BASE64_STANDARD, Engine as _};
use ugot_core::{actions::valid_email, Endpoint, Security};

pub struct Smtp { conn: Conn, features: Vec<String> }

struct Answer { code: u16, text: String }
impl Answer {
    fn ok(self, what: &str) -> Result<Self> {
        let why = || format!("{what}: {} {}", self.code, self.text);
        match self.code { 200..=399 => Ok(self), 400..=499 => Err(Error::Busy(why())), _ => Err(Error::Server(why())) }
    }
}

impl Smtp {
    pub async fn connect(ep: &Endpoint, user: &str, auth: &Auth) -> Result<Self> {
        let mut c = Self::reach(ep).await?;
        c.login(user, auth).await?;
        Ok(c)
    }

    /// Everything up to the sign-in, encrypted as `ep` asks.
    pub async fn reach(ep: &Endpoint) -> Result<Self> { crate::sync::reach(Self::reached(ep), Self::reached(ep)).await }
    async fn reached(ep: &Endpoint) -> Result<Self> {
        let mut c = Self { conn: Conn::open(ep).await?, features: vec![] };
        c.answer().await?.ok(t!("The server is not taking mail"))?;
        c.hello().await?;
        if ep.security == Security::StartTls {
            if !c.has("STARTTLS") || c.ask("STARTTLS").await?.code != 220 { return Err(Error::Server(t!("the server does not offer an encrypted connection").into())); }
            c.conn = c.conn.upgrade().await?;
            c.hello().await?;
        }
        Ok(c)
    }

    async fn answer(&mut self) -> Result<Answer> { Ok(self.answers().await?.0) }
    async fn answers(&mut self) -> Result<(Answer, Vec<String>)> {
        let mut lines = vec![];
        loop {
            let mut b = vec![];
            self.conn.line(&mut b, 4096).await?;
            let line = String::from_utf8_lossy(&b).trim_end().to_string();
            let code = line.get(..3).and_then(|c| c.parse().ok()).ok_or_else(|| Error::Server(t!("this does not look like a mail sending server").into()))?;
            lines.push(line.get(4..).unwrap_or_default().to_string());
            if line.as_bytes().get(3) != Some(&b'-') { return Ok((Answer { code, text: one_line(&lines.join(" "), 300) }, lines)); }
            if lines.len() > 200 { return Err(Error::Server(t!("the server sent more than Ugot accepts").into())); }
        }
    }
    async fn ask(&mut self, line: &str) -> Result<Answer> {
        debug_assert!(!line.contains(['\r', '\n']));
        self.conn.send(format!("{line}\r\n").as_bytes()).await?;
        self.answer().await
    }
    async fn hello(&mut self) -> Result<()> {
        // Not the name of this computer, which would end up in every message's headers.
        self.conn.send(b"EHLO [127.0.0.1]\r\n").await?;
        let (a, lines) = self.answers().await?;
        a.ok(t!("The server is not taking mail"))?;
        self.features = lines.into_iter().skip(1).map(|l| l.to_ascii_uppercase()).collect();
        Ok(())
    }
    fn feature(&self, name: &str) -> Option<&str> { self.features.iter().find_map(|f| f.strip_prefix(name).filter(|r| r.is_empty() || r.starts_with([' ', '=']))) }
    fn has(&self, name: &str) -> bool { self.feature(name).is_some() }

    async fn login(&mut self, user: &str, auth: &Auth) -> Result<()> {
        let b64 = |s: &str| BASE64_STANDARD.encode(s);
        let offered = |m: &str| self.feature("AUTH").is_some_and(|f| f.split([' ', '=']).any(|x| x == m));
        let mut a = match auth {
            Auth::Token(t) => {
                let line = format!("AUTH XOAUTH2 {}", xoauth2(user, t));
                self.ask(&line).await?
            }
            Auth::Password(p) if offered("PLAIN") || !offered("LOGIN") => {
                let line = format!("AUTH PLAIN {}", b64(&format!("\0{user}\0{p}")));
                self.ask(&line).await?
            }
            Auth::Password(p) => {
                self.ask("AUTH LOGIN").await?.ok(t!("The server did not accept the sign-in"))?;
                self.ask(&b64(user)).await?.ok(t!("The server did not accept the user name"))?;
                self.ask(&b64(p)).await?
            }
        };
        // The error detail of XOAUTH2; an empty answer gets the verdict.
        if a.code == 334 { a = self.ask("").await?; }
        match a.code {
            235 => Ok(()),
            // Not about the password: too many tries, or something is down.
            400..=499 => Err(Error::Busy(a.text)),
            _ => Err(Error::SignIn(t!("The mail server refused this sign-in ({})", a.text))),
        }
    }

    /// All recipients or none: if one is refused, nothing is sent.
    pub async fn send(&mut self, from: &str, to: &[String], raw: &[u8]) -> Result<()> {
        if let Some(bad) = to.iter().map(String::as_str).chain([from]).find(|a| !valid_email(a)) { return Err(Error::Server(t!("\"{}\" is not an email address", one_line(bad, 200)))); }
        let data = wire(raw);
        let mut mail = format!("MAIL FROM:<{from}>");
        if let Some(max) = self.feature("SIZE").and_then(|s| s.trim().parse::<usize>().ok()) {
            if max > 0 && data.len() > max { return Err(Error::Server(t!("This message is too large: the server accepts up to {} MB", max >> 20))); }
            mail += &format!(" SIZE={}", data.len());
        }
        if !from.is_ascii() || to.iter().any(|a| !a.is_ascii()) {
            if !self.has("SMTPUTF8") { return Err(Error::Server(t!("The server cannot send to addresses with special letters").into())); }
            mail += " SMTPUTF8";
        }
        self.ask(&mail).await?.ok(t!("The server refused the sender"))?;
        for a in to { self.ask(&format!("RCPT TO:<{a}>")).await?.ok(&t!("Nothing was sent, because the server refused {a}"))?; }
        self.ask("DATA").await?.ok(t!("The server refused the message"))?;
        // Without its end mark the server takes nothing, so until then it is certain that nothing was sent.
        let (body, end) = data.split_at(data.len() - 3);
        self.conn.send(body).await?;
        // From here on a lost connection does not mean a lost message.
        let a = async { self.conn.send(end).await?; self.answer().await }.await.map_err(|e| Error::Unsure(t!("The connection broke while sending ({e}). The message may have been sent, so check Sent before trying again.")))?;
        a.ok(t!("The server refused the message"))?;
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), self.ask("QUIT")).await;
        Ok(())
    }

    pub async fn quit(mut self) { let _ = tokio::time::timeout(std::time::Duration::from_secs(5), self.ask("QUIT")).await; }
}

/// CRLF line ends only, leading dots doubled, and the end mark.
fn wire(raw: &[u8]) -> Vec<u8> {
    let raw = crlf(raw);
    let mut out = Vec::with_capacity(raw.len() + raw.len() / 50 + 8);
    for line in raw.split_inclusive(|b| *b == b'\n') {
        if line.starts_with(b".") { out.push(b'.'); }
        out.extend_from_slice(line);
    }
    if !out.ends_with(b"\r\n") { out.extend_from_slice(b"\r\n"); }
    out.extend_from_slice(b".\r\n");
    out
}

/// Stray CR or LF alone could be read as a line end by one server and not by the next, which lets one message smuggle in another.
pub fn crlf(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + raw.len() / 50);
    let mut it = raw.iter().copied().peekable();
    while let Some(b) = it.next() {
        match b {
            b'\r' => { it.next_if_eq(&b'\n'); out.extend_from_slice(b"\r\n"); }
            b'\n' => out.extend_from_slice(b"\r\n"),
            _ => out.push(b),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_body_cannot_end_the_message_early() {
        assert_eq!(super::wire(b"a\n.\nb\r.\r\nMAIL FROM:<x>\r\n"), b"a\r\n..\r\nb\r\n..\r\nMAIL FROM:<x>\r\n.\r\n");
        assert_eq!(super::wire(b"x"), b"x\r\n.\r\n");
    }
}
