//! SMTP submission up to the sign-in. Everything after it is Bridge's business.

use crate::{
    gate::{Judge, Passport, Verdict},
    imap::plain,
    net::{Line, Stream, Wire},
};
use base64::prelude::*;
use std::io;

const LINE: usize = 8192;
const COMMANDS: u32 = 30;
const TRIES: u32 = 3;

async fn answer<S: Stream>(w: &mut Wire<S>, first: &[u8], ask: &str) -> io::Result<Option<Vec<u8>>> {
    if !first.is_empty() { return Ok(Some(first.to_vec())) }
    w.send(format!("334 {ask}\r\n")).await?;
    Ok(match w.line(LINE).await? { Line::Is(l) => Some(l), _ => None })
}

fn word(b64: &[u8]) -> Option<String> { String::from_utf8(BASE64_STANDARD.decode(b64).ok()?).ok().filter(|s| !s.contains(['\0', '\r', '\n'])) }

/// Talks to a client until it is signed in, or returns `None` when the client is gone.
/// The client still waits for the answer to its AUTH then.
pub async fn greet<S: Stream>(w: &mut Wire<S>, host: &str, judge: &impl Judge) -> io::Result<Option<Passport>> {
    w.send(format!("220 {host} ESMTP Ugot Server\r\n")).await?;
    let (mut tries, mut hello) = (0, false);
    for _ in 0..COMMANDS {
        let line = match w.line(LINE).await? {
            Line::Is(l) => l,
            Line::End => return Ok(None),
            Line::TooLong => { w.send("500 5.5.6 Line too long\r\n").await?; return Ok(None) }
        };
        let mut words = line.splitn(3, |b| *b == b' ');
        let verb = words.next().unwrap_or_default().to_ascii_uppercase();
        let (one, two) = (words.next().unwrap_or_default().to_ascii_uppercase(), words.next().unwrap_or_default());
        let no: String = match verb.as_slice() {
            b"EHLO" => { hello = true; format!("250-{host}\r\n250-PIPELINING\r\n250-8BITMIME\r\n250-ENHANCEDSTATUSCODES\r\n250 AUTH PLAIN LOGIN") }
            b"HELO" => { hello = true; format!("250 {host}") }
            b"NOOP" | b"RSET" => "250 2.0.0 Done".into(),
            b"QUIT" => { w.send("221 2.0.0 Bye\r\n").await?; return Ok(None) }
            b"MAIL" | b"RCPT" | b"DATA" => "530 5.7.0 Sign in first".into(),
            b"AUTH" if !hello => "503 5.5.1 EHLO first".into(),
            b"AUTH" => {
                let pair = match one.as_slice() {
                    b"PLAIN" => match answer(w, two, "").await? { Some(a) => plain(&a), None => return Ok(None) },
                    b"LOGIN" => {
                        let Some(user) = answer(w, two, "VXNlcm5hbWU6").await? else { return Ok(None) };
                        match word(&user) {
                            Some(user) => match answer(w, b"", "UGFzc3dvcmQ6").await? { Some(p) => word(&p).map(|p| (user, p)), None => return Ok(None) },
                            None => None,
                        }
                    }
                    _ => { w.send("504 5.5.4 Only PLAIN and LOGIN\r\n").await?; continue }
                };
                match pair {
                    None => "501 5.5.2 Not understood or cancelled".into(),
                    Some((user, password)) => {
                        tries += 1;
                        match judge.check(&user, &password).await {
                            Verdict::Welcome(p) => return Ok(Some(p)),
                            Verdict::Wrong => "535 5.7.8 Use the Proton address and a device password from the setup page".into(),
                            Verdict::Blocked => { w.send("421 4.7.0 Too many failed sign-ins, try again later\r\n").await?; return Ok(None) }
                            Verdict::NotReady => "454 4.7.0 Proton Mail Bridge is not signed in or not running, see the setup page".into(),
                        }
                    }
                }
            }
            _ => "502 5.5.1 Not known".into(),
        };
        w.send(no + "\r\n").await?;
        if tries == TRIES { break }
    }
    w.send("421 4.7.0 Too many tries\r\n").await?;
    Ok(None)
}

/// The code of a reply that may have several lines.
async fn reply<S: Stream>(b: &mut Wire<S>) -> io::Result<Option<[u8; 3]>> {
    for _ in 0..50 {
        let Line::Is(l) = b.line(LINE).await? else { return Ok(None) };
        let Some(code) = l.first_chunk::<3>().copied() else { return Ok(None) };
        if l.get(3) != Some(&b'-') { return Ok(Some(code)) }
    }
    Ok(None)
}

/// Signs in to Bridge. False when it did not let us in.
pub async fn enter<S: Stream>(b: &mut Wire<S>, p: &Passport) -> io::Result<bool> {
    if reply(b).await? != Some(*b"220") { return Ok(false) }
    b.send("EHLO localhost\r\n").await?;
    if reply(b).await? != Some(*b"250") { return Ok(false) }
    b.send(format!("AUTH PLAIN {}\r\n", BASE64_STANDARD.encode(format!("\0{}\0{}", p.user, p.password)))).await?;
    Ok(reply(b).await? == Some(*b"235"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt};

    struct Door;
    impl Judge for Door {
        async fn check(&self, user: &str, password: &str) -> Verdict {
            match (user, password) {
                ("me@example.com", "simple") => Verdict::Welcome(Passport { device: "d".into(), port: 1, user: user.into(), password: "bridge".into() }),
                ("blocked", _) => Verdict::Blocked,
                _ => Verdict::Wrong,
            }
        }
    }

    async fn talk(input: &[u8]) -> (String, bool, Vec<u8>) {
        let (a, mut b) = duplex(1 << 20);
        b.write_all(input).await.unwrap();
        b.shutdown().await.unwrap();
        let mut w = Wire::new(a);
        let ok = greet(&mut w, "mail.example.com", &Door).await.ok().flatten().is_some();
        let (a, rest) = w.into_parts();
        drop(a);
        let mut said = String::new();
        b.read_to_string(&mut said).await.unwrap();
        (said, ok, rest)
    }

    #[tokio::test]
    async fn ways_to_sign_in() {
        let (all, user, pass) = (BASE64_STANDARD.encode("\0me@example.com\0simple"), BASE64_STANDARD.encode("me@example.com"), BASE64_STANDARD.encode("simple"));
        for auth in [format!("AUTH PLAIN {all}"), format!("auth plain\r\n{all}"), format!("AUTH LOGIN\r\n{user}\r\n{pass}"), format!("AUTH LOGIN {user}\r\n{pass}")] {
            let (said, ok, rest) = talk(format!("EHLO me\r\n{auth}\r\nMAIL FROM:<me@example.com>\r\n").as_bytes()).await;
            assert!(ok, "{auth}: {said}");
            assert_eq!(rest, b"MAIL FROM:<me@example.com>\r\n");
            assert!(!talk(format!("{auth}\r\n").as_bytes()).await.1, "EHLO comes first");
        }
    }

    #[tokio::test]
    async fn hostile_input() {
        let wrong = BASE64_STANDARD.encode("\0me@example.com\0wrong");
        let blocked = BASE64_STANDARD.encode("\0blocked\0x");
        let inputs: Vec<Vec<u8>> = vec![
            vec![b'a'; 100_000], vec![0; 9000], vec![0xff; 9000], b"\n".repeat(5000), b"EHLO x\r\n".repeat(5000), b"EHLO".to_vec(),
            b"EHLO x\r\nAUTH\r\n".to_vec(), b"EHLO x\r\nAUTH PLAIN\r\n*\r\n".to_vec(), b"EHLO x\r\nAUTH LOGIN\r\n*\r\n".to_vec(), b"EHLO x\r\nAUTH LOGIN !\r\n".to_vec(),
            b"EHLO x\r\nAUTH CRAM-MD5\r\n".to_vec(), b"MAIL FROM:<a@example.com>\r\nRCPT TO:<b@example.com>\r\nDATA\r\n.\r\nSTARTTLS\r\n".to_vec(),
            format!("EHLO x\r\nAUTH PLAIN {wrong}\r\n").repeat(100).into(), format!("EHLO x\r\nAUTH PLAIN {blocked}\r\nAUTH PLAIN {wrong}\r\n").into(),
        ];
        for i in inputs {
            let (said, ok, _) = talk(&i).await;
            assert!(!ok && said.len() < 10_000, "{said}");
        }
        assert_eq!(talk(format!("EHLO x\r\n{}", format!("AUTH PLAIN {wrong}\r\n").repeat(100)).as_bytes()).await.0.matches("535 ").count(), 3);
    }

    #[tokio::test]
    async fn signs_in_to_bridge() {
        let p = Passport { device: "d".into(), port: 1, user: "me@example.com".into(), password: "bridge".into() };
        for (answers, ok) in [("220 hi\r\n250-a\r\n250 b\r\n235 ok\r\n", true), ("220 hi\r\n250 b\r\n535 no\r\n", false), ("554 no\r\n", false), ("22", false), ("", false)] {
            let (a, mut b) = duplex(10_000);
            b.write_all(answers.as_bytes()).await.unwrap();
            b.shutdown().await.unwrap();
            assert_eq!(enter(&mut Wire::new(a), &p).await.unwrap(), ok);
        }
    }
}
