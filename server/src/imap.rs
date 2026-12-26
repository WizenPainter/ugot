//! IMAP up to the sign-in. Everything after it is Bridge's business.

use crate::{
    gate::{Judge, Passport, Verdict},
    net::{Line, Stream, Wire},
};
use base64::prelude::*;
use std::io;

const LINE: usize = 8192;
/// Literals before the sign-in can only be names and passwords.
const LITERAL: usize = 1024;
const COMMANDS: u32 = 30;
const TRIES: u32 = 3;
const CAPABILITY: &str = "CAPABILITY IMAP4rev1 ID SASL-IR AUTH=PLAIN";

/// A command as it came: text, and the literals between it.
#[derive(Debug, PartialEq)]
enum Part { Text(Vec<u8>), Literal(Vec<u8>) }

#[derive(Debug, PartialEq)]
enum Cmd {
    Capability,
    Noop,
    Logout,
    Id,
    Login { user: String, password: String },
    /// With what the client sent along, if it did.
    Plain(Option<Vec<u8>>),
    /// For everybody signed in only, or unknown.
    Other,
    Bad(&'static str),
}

/// The size of a literal announced at the end of a line, and whether the client waits for a go-ahead.
/// Braces inside quotes mean nothing.
fn literal(line: &[u8]) -> Option<(Result<usize, ()>, bool)> {
    let mut quoted = false;
    let mut i = 0;
    while i < line.len() {
        match line[i] {
            b'\\' if quoted => i += 1,
            b'"' => quoted = !quoted,
            b'{' if !quoted => {
                let inner = line[i + 1..].strip_suffix(b"}")?;
                let (digits, waits) = inner.strip_suffix(b"+").map_or((inner, true), |d| (d, false));
                if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) { return None }
                return Some((std::str::from_utf8(digits).ok().and_then(|d| d.parse().ok()).ok_or(()), waits));
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn is_atom(b: u8) -> bool { b.is_ascii_graphic() && !matches!(b, b'(' | b')' | b'{' | b'%' | b'*' | b'"' | b'\\') }

/// Splits the tag off. It is sent back and on to Bridge, so only what a tag may be is let through.
fn tag(line: &[u8]) -> Option<(&str, &[u8])> {
    let end = line.iter().position(|b| *b == b' ').unwrap_or(line.len());
    let t = &line[..end];
    if t.is_empty() || t.len() > 64 || !t.iter().all(|b| is_atom(*b) && *b != b'+') { return None }
    Some((std::str::from_utf8(t).ok()?, line.get(end + 1..).unwrap_or_default()))
}

/// Reads one atom, quoted string or literal at a time.
struct Words<'a> { parts: &'a [Part], at: usize }

impl Words<'_> {
    fn new(parts: &[Part]) -> Words<'_> { Words { parts, at: 0 } }

    fn next(&mut self) -> Option<Vec<u8>> {
        let text = match self.parts.first()? {
            Part::Literal(l) if self.at == 0 => {
                let l = l.clone();
                self.parts = &self.parts[1..];
                return Some(l);
            }
            Part::Literal(_) => return None,
            Part::Text(t) => t,
        };
        let rest = &text[self.at..];
        if rest.is_empty() {
            (self.parts, self.at) = (&self.parts[1..], 0);
            return if matches!(self.parts.first(), Some(Part::Literal(_))) { self.next() } else { None };
        }
        if rest[0] != b'"' {
            let n = rest.iter().position(|b| !is_atom(*b)).unwrap_or(rest.len());
            if n == 0 { return None }
            self.at += n;
            return Some(rest[..n].to_vec());
        }
        let mut out = Vec::new();
        let mut i = 1;
        loop {
            match *rest.get(i)? {
                b'"' => break,
                b'\\' => {
                    i += 1;
                    out.push(*rest.get(i).filter(|b| matches!(b, b'"' | b'\\'))?);
                }
                b => out.push(b),
            }
            i += 1;
        }
        self.at += i + 1;
        Some(out)
    }

    /// Exactly one space.
    fn space(&mut self) -> bool {
        let ok = matches!(self.parts.first(), Some(Part::Text(t)) if t.get(self.at) == Some(&b' '));
        if ok { self.at += 1 }
        ok
    }

    fn done(&self) -> bool {
        match self.parts {
            [] => true,
            [Part::Text(t)] => self.at == t.len(),
            _ => false,
        }
    }
}

/// What may be passed on in a sign-in.
fn credential(b: Vec<u8>) -> Option<String> { String::from_utf8(b).ok().filter(|s| !s.contains(['\0', '\r', '\n'])) }

fn command(parts: &[Part]) -> Cmd {
    let mut w = Words::new(parts);
    let Some(name) = w.next() else { return Cmd::Bad("No command") };
    match name.to_ascii_uppercase().as_slice() {
        b"CAPABILITY" => Cmd::Capability,
        b"NOOP" => Cmd::Noop,
        b"LOGOUT" => Cmd::Logout,
        b"ID" => Cmd::Id,
        b"LOGIN" => {
            let mut arg = || w.space().then(|| w.next()).flatten();
            let (Some(user), Some(password)) = (arg(), arg()) else { return Cmd::Bad("LOGIN needs a name and a password") };
            if !w.done() { return Cmd::Bad("Too much after LOGIN") }
            match (credential(user), credential(password)) {
                (Some(user), Some(password)) => Cmd::Login { user, password },
                _ => Cmd::Bad("Characters that cannot be in a name or password"),
            }
        }
        b"AUTHENTICATE" => {
            let method = w.space().then(|| w.next()).flatten().unwrap_or_default();
            if !method.eq_ignore_ascii_case(b"PLAIN") { return Cmd::Bad("Only PLAIN") }
            let first = if w.space() { w.next() } else { None };
            if w.done() { Cmd::Plain(first) } else { Cmd::Bad("Too much after AUTHENTICATE") }
        }
        _ => Cmd::Other,
    }
}

/// Name and password from SASL PLAIN. Acting for somebody else is not offered.
pub fn plain(b64: &[u8]) -> Option<(String, String)> {
    if b64.len() > LINE { return None }
    let raw = BASE64_STANDARD.decode(b64).ok()?;
    let mut f = raw.split(|b| *b == 0);
    let (other, user, password) = (f.next()?, f.next()?, f.next()?);
    if f.next().is_some() || user.is_empty() || !(other.is_empty() || other == user) { return None }
    Some((credential(user.into())?, credential(password.into())?))
}

/// Talks to a client until it is signed in. Returns the tag that waits for an answer, or `None` when the client is gone.
/// `page` is the port of the setup page, which is told to whoever asks who this is. The page itself is no secret.
pub async fn greet<S: Stream>(w: &mut Wire<S>, judge: &impl Judge, page: Option<u16>) -> io::Result<Option<(String, Passport)>> {
    w.send(format!("* OK [{CAPABILITY}] Ugot Server\r\n")).await?;
    let mut tries = 0;
    for _ in 0..COMMANDS {
        let Some(mut parts) = read(w).await? else { return Ok(None) };
        // The tag comes off the first text.
        let Some(Part::Text(first)) = parts.first() else { return Ok(None) };
        let Some((tag, rest)) = tag(first) else {
            w.send("* BAD No tag\r\n").await?;
            continue;
        };
        let (tag, rest) = (tag.to_owned(), rest.to_vec());
        parts[0] = Part::Text(rest);
        let (user, password) = match command(&parts) {
            Cmd::Capability => { w.send(format!("* {CAPABILITY}\r\n{tag} OK Done\r\n")).await?; continue }
            Cmd::Noop => { w.send(format!("{tag} OK Done\r\n")).await?; continue }
            Cmd::Id => {
                let page = page.map(|p| format!(" \"page-port\" \"{p}\"")).unwrap_or_default();
                w.send(format!("* ID (\"name\" \"Ugot Server\"{page})\r\n{tag} OK Done\r\n")).await?;
                continue
            }
            Cmd::Logout => { w.send(format!("* BYE\r\n{tag} OK Done\r\n")).await?; return Ok(None) }
            Cmd::Other => { w.send(format!("{tag} BAD Sign in first\r\n")).await?; continue }
            Cmd::Bad(why) => { w.send(format!("{tag} BAD {why}\r\n")).await?; continue }
            Cmd::Login { user, password } => (user, password),
            Cmd::Plain(first) => {
                let answer = match first {
                    Some(f) => f,
                    None => {
                        w.send("+ \r\n").await?;
                        match w.line(LINE).await? { Line::Is(l) => l, _ => return Ok(None) }
                    }
                };
                match plain(&answer) {
                    Some(c) => c,
                    None => { w.send(format!("{tag} BAD Not understood or cancelled\r\n")).await?; continue }
                }
            }
        };
        let no = match judge.check(&user, &password).await {
            Verdict::Welcome(p) => return Ok(Some((tag, p))),
            Verdict::Wrong => "[AUTHENTICATIONFAILED] Use the Proton address and a device password from the setup page",
            Verdict::Blocked => {
                w.send(format!("* BYE Too many failed sign-ins, try again later\r\n{tag} NO [UNAVAILABLE] Later\r\n")).await?;
                return Ok(None);
            }
            Verdict::NotReady => "[UNAVAILABLE] Proton Mail Bridge is not signed in or not running, see the setup page",
        };
        w.send(format!("{tag} NO {no}\r\n")).await?;
        tries += 1;
        if tries == TRIES { break }
    }
    w.send("* BYE Too many tries\r\n").await?;
    Ok(None)
}

/// One command with its literals. `None` when the client is gone or not worth listening to.
async fn read<S: Stream>(w: &mut Wire<S>) -> io::Result<Option<Vec<Part>>> {
    let mut parts = Vec::new();
    loop {
        let line = match w.line(LINE).await? {
            Line::Is(l) => l,
            Line::End => return Ok(None),
            Line::TooLong => { w.send("* BYE Line too long\r\n").await?; return Ok(None) }
        };
        let Some((size, waits)) = literal(&line) else {
            parts.push(Part::Text(line));
            return Ok(Some(parts));
        };
        let Some(n) = size.ok().filter(|n| *n <= LITERAL && parts.len() < 8) else {
            // What follows cannot be told from commands, so this is the end.
            w.send("* BYE Too much before the sign-in\r\n").await?;
            return Ok(None);
        };
        let text = line[..line.iter().rposition(|b| *b == b'{').unwrap_or(0)].to_vec();
        if waits { w.send("+ Go on\r\n").await? }
        parts.push(Part::Text(text));
        parts.push(Part::Literal(w.exactly(n).await?));
    }
}

fn quoted(s: &str) -> String { format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")) }

/// Signs in to Bridge with the client's own tag, so that Bridge's answer can be passed on as it is.
pub async fn enter<S: Stream>(b: &mut Wire<S>, tag: &str, p: &Passport) -> io::Result<Option<Vec<u8>>> {
    match b.line(LINE).await? { Line::Is(l) if l.starts_with(b"* OK") => {} _ => return Ok(None) }
    b.send(format!("{tag} LOGIN {} {}\r\n", quoted(&p.user), quoted(&p.password))).await?;
    let mut out = Vec::new();
    for _ in 0..50 {
        let Line::Is(l) = b.line(LINE).await? else { return Ok(None) };
        let mine = l.strip_prefix(tag.as_bytes()).and_then(|r| r.strip_prefix(b" "));
        if mine.is_some_and(|r| !r.to_ascii_uppercase().starts_with(b"OK")) { return Ok(None) }
        // This connection is encrypted already.
        out.extend_from_slice(String::from_utf8_lossy(&l).replace(" STARTTLS", "").as_bytes());
        out.extend_from_slice(b"\r\n");
        if mine.is_some() { return Ok(Some(out)) }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt};

    struct Door;
    impl Judge for Door {
        async fn check(&self, user: &str, password: &str) -> Verdict {
            match (user, password) {
                ("me@example.com", "right \"\\ {5}") | ("me@example.com", "simple") => Verdict::Welcome(Passport { device: "d".into(), port: 1, user: user.into(), password: "bridge".into() }),
                ("blocked", _) => Verdict::Blocked,
                ("early", _) => Verdict::NotReady,
                _ => Verdict::Wrong,
            }
        }
    }

    /// Everything the server says to this input, the tag it accepted, and what it left unread.
    async fn talk(input: &[u8]) -> (String, Option<String>, Vec<u8>) {
        let (a, mut b) = duplex(1 << 20);
        b.write_all(input).await.unwrap();
        b.shutdown().await.unwrap();
        let mut w = Wire::new(a);
        let tag = greet(&mut w, &Door, Some(9443)).await.ok().flatten().map(|t| t.0);
        let (a, rest) = w.into_parts();
        drop(a);
        let mut said = String::new();
        b.read_to_string(&mut said).await.unwrap();
        (said, tag, rest)
    }

    #[tokio::test]
    async fn ways_to_sign_in() {
        let b64 = BASE64_STANDARD.encode("\0me@example.com\0simple");
        for input in [
            "a1 LOGIN me@example.com simple\r\n".to_string(),
            "a1 login \"me@example.com\" \"simple\"\r\n".into(),
            "a1 LOGIN \"me@example.com\" \"right \\\"\\\\ {5}\"\r\n".into(),
            "a1 LOGIN {14}\r\nme@example.com {6}\r\nsimple\r\n".into(),
            "a1 LOGIN {14+}\r\nme@example.com {12+}\r\nright \"\\ {5}\r\n".into(),
            "a1 LOGIN me@example.com {6}\r\nsimple\r\n".into(),
            format!("a1 AUTHENTICATE PLAIN {b64}\r\n"),
            format!("a1 AUTHENTICATE PLAIN\r\n{b64}\r\n"),
            format!("a0 ID (\"name\" \"{{3}}\")\r\nx NOOP\r\ny CAPABILITY\r\na1 authenticate plain {b64}\r\n"),
        ] {
            let (said, tag, _) = talk(input.as_bytes()).await;
            assert_eq!(tag.as_deref(), Some("a1"), "{input}: {said}");
        }
    }

    #[tokio::test]
    async fn what_comes_right_after_the_sign_in_is_kept_for_bridge() {
        let (_, tag, rest) = talk(b"a LOGIN me@example.com simple\r\nb SELECT INBOX\r\n").await;
        assert_eq!((tag.as_deref(), rest.as_slice()), (Some("a"), b"b SELECT INBOX\r\n".as_slice()));
    }

    #[tokio::test]
    async fn says_where_its_page_is() {
        let (said, ..) = talk(b"a ID NIL\r\n").await;
        assert!(said.contains("* ID (\"name\" \"Ugot Server\" \"page-port\" \"9443\")\r\na OK"), "{said}");
    }

    #[tokio::test]
    async fn refusals() {
        let (said, tag, _) = talk(b"a LOGIN me@example.com wrong\r\nb LOGIN early x\r\nc LOGIN x y\r\nd LOGIN me@example.com simple\r\n").await;
        assert!(tag.is_none(), "the fourth try is not looked at");
        assert!(said.contains("a NO [AUTHENTICATIONFAILED]") && said.contains("b NO [UNAVAILABLE]") && said.ends_with("* BYE Too many tries\r\n"), "{said}");
        let (said, tag, _) = talk(b"a LOGIN blocked x\r\nb LOGIN me@example.com simple\r\n").await;
        assert!(tag.is_none() && said.contains("* BYE"));
        let (said, ..) = talk(b"a SELECT INBOX\r\nb STARTTLS\r\nc AUTHENTICATE XOAUTH2 abc\r\nd LOGOUT\r\n").await;
        for s in ["a BAD", "b BAD", "c BAD", "d OK"] { assert!(said.contains(s), "{said}"); }
    }

    #[tokio::test]
    async fn hostile_input_neither_signs_in_nor_breaks_anything() {
        let long = vec![b'a'; 100_000];
        let mut many = b"a NOOP\r\n".repeat(10_000);
        many.extend_from_slice(b"a LOGIN me@example.com simple\r\n");
        let nul = BASE64_STANDARD.encode("\0me@example.com\0simple\0");
        let other = BASE64_STANDARD.encode("boss@example.com\0me@example.com\0simple");
        let split = BASE64_STANDARD.encode("\0me@example.com\0simple\r\nx DELETE INBOX");
        let inputs: Vec<Vec<u8>> = vec![
            long, many, vec![0; 5000], vec![0xff; 5000], b"\r\n\r\n\r\n".to_vec(), b" LOGIN me@example.com simple\r\n".to_vec(),
            b"a".to_vec(), b"a LOGIN".to_vec(), b"a LOGIN\r\n".to_vec(), b"a LOGIN \r\n".to_vec(), b"a LOGIN  me@example.com simple\r\n".to_vec(),
            b"a LOGIN me@example.com\r\n".to_vec(), b"a LOGIN me@example.com simple more\r\n".to_vec(),
            b"a LOGIN \"me@example.com simple\r\n".to_vec(), b"a LOGIN \"me@example.com\\\" simple\r\n".to_vec(), b"a LOGIN \"me@example.com\"simple\r\n".to_vec(),
            b"a LOGIN {99999999999999999999999}\r\n".to_vec(), b"a LOGIN {4294967295+}\r\nx\r\n".to_vec(), b"a LOGIN {1025}\r\n".to_vec(),
            b"a LOGIN {-1}\r\n".to_vec(), b"a LOGIN {}\r\n".to_vec(), b"a LOGIN {14}\r\nme@exa".to_vec(),
            b"a LOGIN {14}\r\nme@example.com{6}\r\nsimple\r\n".to_vec(),
            b"a LOGIN me@example.com {8}\r\nsimple\r\n\r\n".to_vec(), b"a LOGIN me@example.com {8}\r\nsimple\0x\r\n".to_vec(),
            [b"a NOOP ".to_vec(), b"{1}\r\nx".repeat(5000)].concat(),
            b"a* LOGIN me@example.com simple\r\n".to_vec(), b"a\x00b LOGIN me@example.com simple\r\n".to_vec(), b"+ LOGIN me@example.com simple\r\n".to_vec(),
            [vec![b't'; 65], b" LOGIN me@example.com simple\r\n".to_vec()].concat(),
            format!("a AUTHENTICATE PLAIN {nul}\r\n").into(), format!("a AUTHENTICATE PLAIN {other}\r\n").into(), format!("a AUTHENTICATE PLAIN {split}\r\n").into(),
            b"a AUTHENTICATE PLAIN\r\n*\r\n".to_vec(), b"a AUTHENTICATE PLAIN =\r\n".to_vec(), b"a AUTHENTICATE PLAIN !!!!\r\n".to_vec(), b"a AUTHENTICATE\r\n".to_vec(),
        ];
        for i in inputs {
            let (said, tag, _) = talk(&i).await;
            assert!(tag.is_none(), "{:.80}", String::from_utf8_lossy(&i));
            assert!(said.len() < 10_000 && !said.contains("simple"), "{said}");
        }
    }

    /// Cuts and mixes of real commands: nothing may panic.
    #[tokio::test]
    async fn random_input() {
        let seeds: [&[u8]; 5] = [b"a LOGIN {14}\r\nme@example.com {6}\r\nsimplE\r\n", b"b LOGIN \"m\\\"e\" \"p\\\\\"\r\n", b"c AUTHENTICATE PLAIN AGEAYg==\r\n", b"d ID (\"a\" {3+}\r\nabc)\r\n", b"{\"\\}+ \0\xff\r\n"];
        let mut n = 7u32;
        let mut next = move |most: usize| { n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (n >> 8) as usize % most };
        for _ in 0..3000 {
            let mut input = Vec::new();
            for _ in 0..next(6) + 1 {
                let s = seeds[next(5)];
                let (a, b) = (next(s.len()), next(s.len() + 1));
                input.extend_from_slice(&s[a.min(b)..a.max(b)]);
            }
            talk(&input).await;
        }
    }

    #[tokio::test]
    async fn bridges_answer_is_passed_on() {
        let p = Passport { device: "d".into(), port: 1, user: "me@example.com".into(), password: "a\"b\\c".into() };
        for (answer, ok) in [("a7 OK [CAPABILITY IDLE IMAP4rev1 STARTTLS UIDPLUS] Logged in\r\n", true), ("a7 NO no\r\n", false), ("", false)] {
            let (a, mut b) = duplex(10_000);
            b.write_all(format!("* OK hello\r\n{answer}").as_bytes()).await.unwrap();
            b.shutdown().await.unwrap();
            let mut w = Wire::new(a);
            let got = enter(&mut w, "a7", &p).await.unwrap();
            assert_eq!(got.is_some(), ok);
            if let Some(g) = got { assert_eq!(g, b"a7 OK [CAPABILITY IDLE IMAP4rev1 UIDPLUS] Logged in\r\n"); }
            drop(w);
            let mut said = String::new();
            b.read_to_string(&mut said).await.unwrap();
            assert_eq!(said, "a7 LOGIN \"me@example.com\" \"a\\\"b\\\\c\"\r\n");
        }
    }
}
