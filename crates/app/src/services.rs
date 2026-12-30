//! The mail engine and the AI assistant, as the window uses them.

use ugot_ai::Assistant;
use ugot_core::*;
use ugot_mail::{Config, Engine, OAuthClient};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// An app registration with Google. Microsoft's comes with Ugot. Desktop registrations are not
/// confidential, so this sits in the encrypted store and not in the Keychain.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Registration { pub id: String, pub secret: String }

pub fn registration_key(p: Provider) -> &'static str { if p == Provider::Google { "oauth_google" } else { "oauth_microsoft" } }

/// The window test cannot wait minutes, nor switch off this Mac's network: `UGOT_TEST_NETWORK` names a file that stands for it.
#[cfg(feature = "driver")]
fn quick() -> bool { std::env::var_os("UGOT_TEST_NETWORK").is_some() }
#[cfg(not(feature = "driver"))]
fn quick() -> bool { false }
fn pace() -> ugot_mail::health::Pace {
    let usual = ugot_mail::health::Pace::default();
    if !quick() { return usual }
    let ms = std::time::Duration::from_millis;
    let file = std::env::var_os("UGOT_TEST_NETWORK").unwrap_or_default();
    ugot_mail::health::Pace { poll: ms(1000), retry: ms(2000), longest: ms(4000), answer: ms(1500), tick: ms(200), network: Arc::new(move || std::path::Path::new(&file).exists().then(String::new)), ..usual }
}

/// Tests put a client, and a stand-in for Google on this computer, in place of Ugot's own:
/// `UGOT_TEST_GOOGLE='{"id":"…","secret":"…","web":8080,"imap":143,"smtp":25}'`. Without the ports it is the real Google.
#[cfg(feature = "driver")]
#[derive(Deserialize)]
struct TestGoogle { id: String, #[serde(default)] secret: Option<String>, #[serde(default)] web: Option<u16>, #[serde(default)] imap: u16, #[serde(default)] smtp: u16 }
#[cfg(feature = "driver")]
fn test_google() -> Option<TestGoogle> { std::env::var("UGOT_TEST_GOOGLE").ok().and_then(|v| serde_json::from_str(&v).ok()) }
/// The registration that comes with Ugot, if there is one.
fn built_in() -> Option<OAuthClient> {
    #[cfg(feature = "driver")]
    if let Some(t) = test_google() { return Some(OAuthClient { id: t.id, secret: t.secret }) }
    ugot_mail::built_in(Provider::Google)
}
fn places() -> ugot_mail::Services {
    #[allow(unused_mut)]
    let mut s = ugot_mail::Services { pace: pace(), ..Default::default() };
    #[cfg(feature = "driver")]
    if let Some((t, web)) = test_google().and_then(|t| { let w = t.web?; Some((t, w)) }) {
        let at = |port| Endpoint::new("127.0.0.1", port, Security::None);
        s.google = ugot_mail::Service { auth_url: format!("http://127.0.0.1:{web}/auth"), token_url: format!("http://127.0.0.1:{web}/token"), imap: at(t.imap), smtp: at(t.smtp) };
    }
    // A stand-in for AeroDataBox on this computer.
    #[cfg(feature = "driver")]
    if let Ok(at) = std::env::var("UGOT_TEST_FLIGHTS") { for id in ["aerodatabox-rapidapi", "aerodatabox-market", "aerodatabox"] { s.flight_data.insert(id, at.clone()); } }
    s
}

#[derive(Clone)]
pub struct Services { pub store: Store, pub secrets: Arc<dyn SecretStore>, pub engine: Option<Engine>, pub assistant: Option<Assistant>, pub demo: bool,
    /// How long trouble lasts before the banner speaks of it, in milliseconds.
    pub lasts: i64,
    /// How long a check waits for a server that gets no further, too.
    pub patience: i64 }

impl Services {
    pub fn start(store: Store, secrets: Arc<dyn SecretStore>, demo: bool) -> (Self, Option<String>) {
        let assistant = Assistant::new(store.clone(), secrets.clone());
        let mut problem = assistant.as_ref().err().map(|e| e.to_string());
        let mut s = Self { store, secrets, engine: None, assistant: assistant.ok(), demo, lasts: if quick() { 2_000 } else { crate::status::LASTS }, patience: if quick() { 8_000 } else { crate::status::PATIENCE } };
        if !demo { if let Err(e) = s.restart_engine() { problem = Some(e) } }
        (s, problem)
    }
    /// Also picks up a new Google registration.
    pub fn restart_engine(&mut self) -> Result<(), String> {
        crate::quit::follow(None);
        if let Some(e) = self.engine.take() { e.shutdown() }
        if self.demo { return Ok(()) }
        #[allow(unused_mut)]
        let mut config = Config { google: self.google(), ..Default::default() };
        // Where the window test looks for a server's page.
        #[cfg(feature = "driver")]
        if let Ok(p) = std::env::var("UGOT_TEST_PAGES") { config.pages = p.split(',').filter_map(|p| p.parse().ok()).collect() }
        self.engine = Some(Engine::start_with(self.store.clone(), self.secrets.clone(), config, places()).map_err(|e| e.to_string())?);
        crate::quit::follow(self.engine.clone());
        Ok(())
    }
    /// What Google knows Ugot as: the user's own registration, else the one that comes with Ugot. Without either, Gmail needs an app password.
    pub fn google(&self) -> Option<OAuthClient> {
        self.registration(Provider::Google).map(|r| OAuthClient { id: r.id, secret: Some(r.secret).filter(|s| !s.is_empty()) }).or_else(built_in)
    }
    pub fn registration(&self, p: Provider) -> Option<Registration> {
        self.store.setting::<Registration>(registration_key(p)).ok().flatten().filter(|r| !r.id.is_empty())
    }
}
