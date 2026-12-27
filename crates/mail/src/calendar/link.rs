//! A calendar file behind a secret address.

use super::{system::version, Auth, Calendars, Down, Up, Web};
use crate::{discover::may_follow, unsubscribe::is_public, Error, Result};
use std::{collections::{HashMap, HashSet}, net::SocketAddr};
use ugot_core::calendar::{ics, sync::{Item, Push, Remote, What}, zones};
use url::Url;

/// The address as it is asked: webcal:// is only another word for https://.
pub fn clean(typed: &str, any: bool) -> Result<Url> {
    let t = typed.trim();
    let t = if t.get(..9).is_some_and(|s| s.eq_ignore_ascii_case("webcal://")) { format!("https://{}", &t[9..]) } else { t.to_string() };
    Url::parse(&t).ok().filter(|u| crate::discover::may_follow(0, u) || any).ok_or_else(|| Error::Invalid(t!("That is not the address of a calendar. It starts with https:// or webcal://.").into()))
}
pub struct Link { url: Url, name: String, any: bool }
impl Link {
    pub fn new(link: &str, name: &str, any: bool) -> Result<Self> { Ok(Self { url: clean(link, any)?, name: name.into(), any }) }
    /// Only from the internet, looked up once: a name must not lead into the user's own network, also not at the second look.
    async fn get(&self, sync: &str) -> Result<super::Answer> {
        let mut url = self.url.clone();
        for hop in 1..=4 {
            let host = url.host_str().unwrap_or_default().to_string();
            let nowhere = || Error::Network(t!("The address of this calendar cannot be reached").into());
            let all: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), url.port_or_known_default().unwrap_or(443))).await.map_err(|_| nowhere())?.collect();
            if all.is_empty() || !self.any && !all.iter().all(|a| is_public(a.ip())) { return Err(nowhere()) }
            let web = Web::with(&host, |b| b.no_proxy().resolve_to_addrs(&host, &all))?;
            let heads = if sync.is_empty() { vec![] } else { vec![("if-none-match", sync)] };
            let a = web.ask("GET", &url, &Auth::None, &heads, None).await?;
            if !matches!(a.status.as_u16(), 301 | 302 | 303 | 307 | 308) { return Ok(a) }
            url = url.join(a.head("location")).ok().filter(|u| may_follow(hop, u) || self.any).ok_or_else(nowhere)?;
        }
        Err(Error::Server(t!("This calendar address leads nowhere").into()))
    }
}
impl Calendars for Link {
    async fn list(&self) -> Result<Vec<Remote>> { Ok(vec![Remote { remote_id: "link".into(), name: self.name.clone(), color: None, writable: false }]) }
    async fn down(&self, _: &str, sync: &str, known: &HashMap<String, String>) -> Result<Down> {
        let a = self.get(sync).await?;
        if a.status.as_u16() == 304 && !sync.is_empty() { return Ok(Down { sync: sync.into(), ..Down::default() }) }
        if matches!(a.status.as_u16(), 401 | 403 | 404 | 410) { return Err(Error::Invalid(t!("This calendar is no longer shared under this address. Ask for a new one.").into())) }
        if !a.status.is_success() { return Err(a.failed("")) }
        let file = ics::read(&a.body, &zones::here()).map_err(|_| Error::Invalid(t!("There is no calendar at this address").into()))?;
        let mut all = HashSet::new();
        let mut items = vec![];
        for found in file.events {
            let etag = version(&found);
            if all.insert(found.uid.clone()) && known.get(&found.uid) != Some(&etag) { items.push(Item { remote_id: found.uid.clone(), etag, raw: None, what: What::Event { found, whole: true } }) }
        }
        Ok(Down { items, all: Some(all), sync: a.head("etag").into() })
    }
    async fn up(&self, _: &str, _: &Push) -> Result<Up> { Ok(Up::No(t!("This calendar can only be read").into(), None)) }
}
