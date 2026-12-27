//! Leaving a mailing list with one request (RFC 8058). Only the user's own key press leads here.
//!
//! The address comes from the message, so from anyone. It is asked only if the mail server vouches
//! for a signature over the very header it is in, and never inside the user's own network. In every
//! other case the user's browser gets the page, or the composer a message that is not sent by itself.

use crate::{bcc, discover::may_follow, mime, trust::Judge, Error, Result, Shared};
use ugot_core::{Account, Protocol, Provider, Role};
use mail_parser::MessageParser;
use std::{net::{IpAddr, Ipv4Addr, SocketAddr}, time::Duration};
use url::{Host, Url};

const FIELDS: &str = "MESSAGE-ID LIST-UNSUBSCRIBE LIST-UNSUBSCRIBE-POST AUTHENTICATION-RESULTS DKIM-SIGNATURE RECEIVED";
const PATIENCE: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsubscribed { /// The list's server took the request.
    Done, /// For the browser.
    Page(String), /// A `mailto:` address, for the composer.
    Mail(String), /// The message names no way.
    NoWay }

pub async fn unsubscribe(shared: &Shared, message: i64) -> Result<Unsubscribed> {
    let m = shared.store.message(message)?.ok_or_else(|| Error::Invalid("This message is no longer here".into()))?;
    if m.role == Role::Spam { return Err(Error::Invalid("Links are off in Spam".into())); }
    let Some(link) = m.unsubscribe else { return Ok(Unsubscribed::NoWay) };
    if link.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("mailto:")) { return Ok(Unsubscribed::Mail(link)); }
    let Some(account) = shared.store.account(m.account_id)? else { return Ok(Unsubscribed::Page(link)) };
    let head = match account.settings.protocol {
        Protocol::Jmap => crate::sync::fetch_source(shared, &account, message).await.ok(),
        _ => bcc::header(shared, &account, message, FIELDS).await.ok().flatten(),
    };
    if let Some(url) = head.and_then(|h| one_click(&h, &account)) { if ask(&url, is_public, &Judge::new("", None)?).await { return Ok(Unsubscribed::Done); } }
    Ok(Unsubscribed::Page(link))
}

/// The address to ask, if this message may be trusted with it.
fn one_click(head: &[u8], account: &Account) -> Option<Url> {
    // Only the header: what a message says further down is not from its server.
    let end = head.windows(4).position(|w| w == b"\r\n\r\n").or_else(|| head.windows(2).position(|w| w == b"\n\n")).unwrap_or(head.len());
    let head = [&head[..end], b"\r\n\r\n"].concat();
    std::panic::catch_unwind(|| {
        let p = MessageParser::default().parse_headers(&head)?;
        let all = |name: &str| p.headers_raw().filter(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| unfolded(v)).collect::<Vec<_>>();
        // Twice the same header: a signature may cover the other one.
        let ([link], [post]) = (&all("List-Unsubscribe")[..], &all("List-Unsubscribe-Post")[..]) else { return None };
        if !post.trim().eq_ignore_ascii_case("List-Unsubscribe=One-Click") { return None; }
        let signer = vouched_for(&all("Authentication-Results"), all("Received").first().map_or("", |r| r), account)?;
        let covered = all("DKIM-Signature").iter().any(|s| {
            let tag = |t: &str| s.split(';').filter_map(|x| x.split_once('=')).find(|(k, _)| k.trim().eq_ignore_ascii_case(t)).map(|(_, v)| v.split_whitespace().collect::<String>().to_lowercase()).unwrap_or_default();
            let signed = tag("h");
            tag("d") == signer && ["list-unsubscribe", "list-unsubscribe-post"].iter().all(|h| signed.split(':').any(|x| x == *h))
        });
        let url = Url::parse(&mime::unsubscribe(link)?).ok()?;
        (covered && url.username().is_empty() && url.password().is_none() && may_follow(0, &url)).then_some(url)
    }).ok().flatten()
}

fn unfolded(v: &str) -> String { v.chars().map(|c| if c.is_control() { ' ' } else { c }).collect() }

/// Whose signature the user's own mail server found to be good.
fn vouched_for(results: &[String], received: &str, account: &Account) -> Option<String> {
    let by = received.split_once("by ").and_then(|(_, r)| r.split_whitespace().next()).unwrap_or_default();
    let own = |id: &str| match account.provider {
        Provider::Google => id == "mx.google.com",
        // Says no name, and always puts its own first.
        Provider::Microsoft => id.contains('=') || organisation(id).is_some_and(|o| o == "outlook.com"),
        _ => organisation(id).is_some_and(|o| Some(&o) == organisation(&account.settings.incoming.host).as_ref() || Some(&o) == organisation(by).as_ref()),
    };
    let first = results.iter().map(|r| without_comments(r).to_lowercase()).find(|r| own(r.split([';', ' ']).find(|s| !s.is_empty()).unwrap_or_default()) && r.contains("dkim="))?;
    // Several signatures: any good one that names its domain.
    first.split(';').filter(|p| p.trim().starts_with("dkim=pass")).find_map(|p| p.split_whitespace().find_map(|w| w.strip_prefix("header.d=").or_else(|| w.strip_prefix("header.i=").and_then(|i| i.rsplit('@').next()))).map(str::to_string))
}

/// Comments can hold anything, also what looks like a result.
fn without_comments(s: &str) -> String {
    let (mut out, mut deep) = (String::new(), 0usize);
    for c in s.chars() { match c { '(' => deep += 1, ')' => deep = deep.saturating_sub(1), c if deep == 0 => out.push(c), _ => {} } }
    out
}

/// `mx1.example.co.uk` → `example.co.uk`. Good enough to tell servers of one company from others.
fn organisation(host: &str) -> Option<String> {
    let l: Vec<&str> = host.trim_end_matches(['.', ';']).split('.').collect();
    let n = if l.len() > 2 && l[l.len() - 1].len() == 2 && l[l.len() - 2].len() <= 3 { 3 } else { 2 };
    (l.len() >= n && !l.last()?.is_empty() && !l.last()?.bytes().all(|b| b.is_ascii_digit())).then(|| l[l.len() - n..].join(".").to_lowercase())
}

/// True when the server agreed. The answer itself is not read, and leads nowhere.
async fn ask(url: &Url, allowed: fn(IpAddr) -> bool, judge: &Judge) -> bool {
    let Some(Host::Domain(host)) = url.host() else { return false };
    let port = url.port_or_known_default().unwrap_or(443);
    let Ok(Ok(found)) = tokio::time::timeout(PATIENCE, tokio::net::lookup_host((host, port))).await else { return false };
    let addrs: Vec<SocketAddr> = found.collect();
    // One private address among them is reason enough. Those checked are those used: no second lookup can differ.
    if addrs.is_empty() || !addrs.iter().all(|a| allowed(a.ip())) { return false; }
    let Ok(tls) = judge.config() else { return false };
    let client = reqwest::Client::builder().tls_backend_preconfigured(tls).https_only(true).no_proxy().redirect(reqwest::redirect::Policy::none()).referer(false).timeout(PATIENCE).resolve_to_addrs(host, &addrs).build();
    let Ok(client) = client else { return false };
    client.post(url.clone()).header("content-type", "application/x-www-form-urlencoded").body("List-Unsubscribe=One-Click").send().await.is_ok_and(|r| r.status().is_success())
}

/// On the internet, and not in this house, this computer or some cloud's inside.
pub(crate) fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let [x, y, z, _] = a.octets();
            !(a.is_private() || a.is_loopback() || a.is_link_local() || a.is_documentation() || x == 0 || x >= 224 || x == 100 && (64..128).contains(&y) || x == 198 && (y == 18 || y == 19) || x == 192 && y == 0 && z == 0 || x == 192 && y == 88 && z == 99)
        }
        IpAddr::V6(a) => {
            let s = a.segments();
            let inside = Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8);
            // Networks without IPv4 of their own write its addresses like this.
            if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] { return is_public(inside.into()); }
            s[0] & 0xe000 == 0x2000 && s[0] != 0x2002 && !(s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8)) && s[0] != 0x3fff
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ugot_core::{AuthKind, Endpoint, NewAccount, Security, ServerSettings, Store};
    use std::sync::{atomic::{AtomicUsize, Ordering::SeqCst}, Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_rustls::rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};

    fn account(provider: Provider, host: &str) -> Account {
        let e = Endpoint::new(host, 993, Security::Tls);
        Store::open_in_memory().unwrap().save_account(NewAccount { email: "me@test.dev".into(), name: String::new(), provider, auth: AuthKind::Password, settings: ServerSettings::imap(e.clone(), e, "me") }).unwrap()
    }
    const GOOD: &str = "Received: from a.list.example by mx1.mail.example with ESMTPS; Mon, 1 Dec 2025 10:00:00 +0000\r
Authentication-Results: mx1.mail.example;\r
 dkim=pass (2048-bit key) header.d=list.example header.s=k1; spf=pass\r
DKIM-Signature: v=1; a=rsa-sha256; d=list.example; s=k1;\r
 h=From:Subject:List-Unsubscribe:\r
 List-Unsubscribe-Post; bh=x; b=y\r
List-Unsubscribe: <mailto:out@list.example>, <https://list.example/out?u=1>\r
List-Unsubscribe-Post: List-Unsubscribe=One-Click\r
Subject: News\r\n";

    #[test]
    fn asks_only_what_the_mail_server_vouches_for() {
        let a = account(Provider::Imap, "imap.mail.example");
        let ok = |head: &str| one_click(head.as_bytes(), &a).map(|u| u.to_string());
        assert_eq!(ok(GOOD).as_deref(), Some("https://list.example/out?u=1"));
        for (was, now) in [
            ("dkim=pass", "dkim=fail"), ("dkim=pass (2048-bit key)", "dkim=none (dkim=pass header.d=list.example)"),
            // Written by whoever sent it.
            ("Authentication-Results: mx1.mail.example", "Authentication-Results: mx.evil.example"),
            ("Authentication-Results: mx1.mail.example", "Authentication-Results: mx.evil.example (mx1.mail.example)"),
            // Somebody else's signature, or one that says nothing about the address.
            ("header.d=list.example", "header.d=other.example"), ("d=list.example; s=k1", "d=other.example; s=k1"), ("List-Unsubscribe:\r\n", "Date:\r\n"), (" List-Unsubscribe-Post; bh", " Date; bh"),
            ("One-Click", "Yes"), ("List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n", ""),
            ("https://list.example/", "http://list.example/"), ("https://list.example/", "https://192.168.1.1/"), ("https://list.example/", "https://[::1]/"), ("https://list.example/", "https://router.local/"), ("https://list.example/", "https://localhost/"),
            ("https://list.example/", "https://list.example:8443/"), ("https://list.example/", "https://me:pw@list.example/"), ("https://list.example/", "https://2130706433/"), ("https://list.example/", "file:///"),
            ("Subject: News", "List-Unsubscribe: <https://evil.example/>\r\nSubject: News"),
        ] {
            assert!(GOOD.contains(was), "{was}");
            assert_eq!(ok(&GOOD.replacen(was, now, 1)), None, "{was} → {now}");
        }
        // What the server found comes first; what the sender wrote below it changes nothing.
        let forged = "Authentication-Results: mx1.mail.example; dkim=pass header.d=list.example\r\nDKIM-Signature: v=1;";
        assert_eq!(ok(&GOOD.replacen("dkim=pass", "dkim=fail", 1).replacen("DKIM-Signature: v=1;", forged, 1)), None);
        // In the text it is only text.
        assert_eq!(ok(&format!("Subject: x\r\n\r\n{GOOD}")), None);
        assert_eq!(one_click(b"\xff\x00<<<", &a), None);
    }

    #[test]
    fn knows_the_big_providers() {
        let google = GOOD.replace("Authentication-Results: mx1.mail.example", "Authentication-Results: mx.google.com").replace("header.d=list.example", "header.i=@list.example").replace("by mx1.mail.example", "by 2002:a05:6402:1");
        assert!(one_click(google.as_bytes(), &account(Provider::Google, "imap.gmail.com")).is_some());
        assert!(one_click(GOOD.as_bytes(), &account(Provider::Google, "imap.gmail.com")).is_none());
        let microsoft = GOOD.replace("Authentication-Results: mx1.mail.example;\r\n", "Authentication-Results: spf=pass (sender IP is 192.0.2.1) smtp.mailfrom=x;");
        assert!(one_click(microsoft.as_bytes(), &account(Provider::Microsoft, "outlook.office365.com")).is_some());
    }

    #[test]
    fn stays_out_of_the_house() {
        for a in ["10.0.0.1", "127.0.0.1", "192.168.178.1", "172.16.3.4", "169.254.169.254", "100.100.1.1", "0.0.0.0", "198.18.0.5", "224.0.0.1", "255.255.255.255", "::1", "::", "fe80::1", "fd00::1", "::ffff:192.168.0.1", "::ffff:8.8.8.8", "2002:c0a8:1::", "2001:db8::1", "64:ff9b::a00:1", "ff02::1"] { assert!(!is_public(a.parse().unwrap()), "{a}") }
        for a in ["93.184.215.14", "8.8.8.8", "172.32.0.1", "2606:2800:21f:cb07::1", "64:ff9b::808:808"] { assert!(is_public(a.parse().unwrap()), "{a}") }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn asks_once_and_follows_nothing() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixture/certs/");
        let cert = CertificateDer::from_pem_file(format!("{dir}self.pem")).unwrap();
        let sha: String = { use sha2::Digest; sha2::Sha256::digest(&cert).iter().map(|b| format!("{b:02x}")).collect() };
        let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
        let tls = tokio_rustls::rustls::ServerConfig::builder_with_provider(provider).with_safe_default_protocol_versions().unwrap().with_no_client_auth().with_single_cert(vec![cert], PrivateKeyDer::from_pem_file(format!("{dir}self.key")).unwrap()).unwrap();
        let (tls, listener) = (tokio_rustls::TlsAcceptor::from(Arc::new(tls)), tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap());
        let port = listener.local_addr().unwrap().port();
        let (seen, calls) = (Arc::new(Mutex::new(vec![])), Arc::new(AtomicUsize::new(0)));
        tokio::spawn({ let (seen, calls) = (seen.clone(), calls.clone()); async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else { return };
                calls.fetch_add(1, SeqCst);
                let Ok(mut s) = tls.accept(tcp).await else { continue };
                let mut got = vec![];
                while !got.ends_with(b"One-Click") { let mut b = [0; 4096]; match s.read(&mut b).await { Ok(n) if n > 0 => got.extend(&b[..n]), _ => break } }
                let got = String::from_utf8_lossy(&got).into_owned();
                let answer = if got.contains("/moved") { format!("302 Found\r\nLocation: https://localhost:{port}/other") } else if got.contains("/broken") { "500 No".into() } else { "200 OK\r\nSet-Cookie: a=b".into() };
                seen.lock().unwrap().push(got);
                let _ = s.write_all(format!("HTTP/1.1 {answer}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await;
                let _ = s.shutdown().await;
            }
        }});
        let judge = Judge::new("localhost", Some(&sha)).unwrap();
        let go = async |path: &str, allowed: fn(IpAddr) -> bool| ask(&Url::parse(&format!("https://localhost:{port}/{path}")).unwrap(), allowed, &judge).await;
        // The name leads to this computer, so nothing even connects.
        assert!(!go("out", is_public).await);
        assert_eq!(calls.load(SeqCst), 0);
        assert!(go("out?u=1", |_| true).await && go("out?u=2", |_| true).await);
        assert!(!go("moved", |_| true).await && !go("broken", |_| true).await);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 4);
        for s in seen.iter() {
            let low = s.to_lowercase();
            assert!(s.starts_with("POST /") && s.ends_with("\r\n\r\nList-Unsubscribe=One-Click") && low.contains("content-type: application/x-www-form-urlencoded"), "{s}");
            assert!(!low.contains("cookie") && !low.contains("referer") && !low.contains("authorization"), "{s}");
        }
    }
}
