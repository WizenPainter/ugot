//! Settings, all from the environment.

use crate::Result;
use std::{net::SocketAddr, path::PathBuf};

pub enum Certificates {
    /// Made here. Ugot takes it only from a server on the same computer, and asks.
    Own,
    Files { cert: PathBuf, key: PathBuf },
    /// From Let's Encrypt or another ACME service, by TLS-ALPN-01 on the web port.
    Acme { email: String, directory: Option<String>, root: Option<PathBuf> },
}

pub struct Config {
    /// The name apps connect to.
    pub host: String,
    pub setup: String,
    /// The ports as seen from outside.
    pub imap: u16,
    pub smtp: u16,
    pub listen_imap: SocketAddr,
    pub listen_smtp: SocketAddr,
    pub listen_web: SocketAddr,
    /// Only for the health check of the container.
    pub listen_health: SocketAddr,
    pub certificates: Certificates,
    /// The setup page is plain HTTP because a proxy in front of it does TLS.
    pub web_plain: bool,
    /// The last address in X-Forwarded-For is the client's.
    pub proxy: bool,
    pub data: PathBuf,
    pub keys: PathBuf,
    pub bridge: PathBuf,
    /// Bridge fetches with little memory.
    pub small: bool,
    /// Only for tests with a made-up Bridge.
    pub no_keychain: bool,
}

fn get(name: &str) -> Option<String> { std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()) }

fn parsed<T: std::str::FromStr>(name: &str, or: &str) -> Result<T> {
    let v = get(name).unwrap_or_else(|| or.into());
    v.parse().map_err(|_| format!("{name}={v} is not understood").into())
}

fn yes(name: &str) -> bool { get(name).is_some_and(|v| matches!(v.as_str(), "1" | "true" | "yes" | "on")) }

/// Host names and IPv4 addresses. It ends up in banners and JSON.
fn good_host(h: &str) -> bool { h.len() <= 253 && !h.starts_with(['-', '.']) && h.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.')) }

impl Config {
    pub fn from_env() -> Result<Self> {
        let host = get("UGOT_HOST").unwrap_or_else(|| "localhost".into()).to_ascii_lowercase();
        if !good_host(&host) { return Err(format!("UGOT_HOST={host} is not a host name").into()) }
        let certificates = match (get("UGOT_TLS_CERT"), get("UGOT_TLS_KEY"), get("UGOT_ACME_EMAIL")) {
            (Some(c), Some(k), None) => Certificates::Files { cert: c.into(), key: k.into() },
            (None, None, Some(email)) => Certificates::Acme { email, directory: get("UGOT_ACME_DIRECTORY"), root: get("UGOT_ACME_ROOT").map(Into::into) },
            (None, None, None) => Certificates::Own,
            _ => return Err("Set UGOT_TLS_CERT and UGOT_TLS_KEY, or UGOT_ACME_EMAIL, or none of them".into()),
        };
        let web_plain = yes("UGOT_WEB_PLAIN");
        if web_plain && matches!(certificates, Certificates::Acme { .. }) { return Err("UGOT_ACME_EMAIL needs the web port itself, so it cannot be used with UGOT_WEB_PLAIN".into()) }
        Ok(Self {
            setup: get("UGOT_SETUP_URL").unwrap_or_else(|| format!("https://{host}")).trim_end_matches('/').into(),
            host,
            imap: parsed("UGOT_IMAP_PORT", "993")?,
            smtp: parsed("UGOT_SMTP_PORT", "465")?,
            listen_imap: parsed("UGOT_LISTEN_IMAP", "0.0.0.0:1993")?,
            listen_smtp: parsed("UGOT_LISTEN_SMTP", "0.0.0.0:1465")?,
            listen_web: parsed("UGOT_LISTEN_WEB", "0.0.0.0:8443")?,
            listen_health: parsed("UGOT_LISTEN_HEALTH", "127.0.0.1:8081")?,
            certificates,
            web_plain,
            proxy: yes("UGOT_TRUST_PROXY"),
            data: get("UGOT_DATA").unwrap_or_else(|| "/data".into()).into(),
            keys: get("UGOT_KEYS").unwrap_or_else(|| "/keys".into()).into(),
            bridge: get("UGOT_BRIDGE").unwrap_or_else(|| "/usr/local/bin/bridge".into()).into(),
            small: yes("UGOT_SMALL"),
            no_keychain: yes("UGOT_TEST_NO_KEYCHAIN"),
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn hosts() {
        for h in ["localhost", "mail.example.com", "192.0.2.1"] { assert!(super::good_host(h)); }
        for h in ["a b", "a\r\nb", "\"", "https://x", "-x", "mail.example.com:993"] { assert!(!super::good_host(h)); }
    }
}
