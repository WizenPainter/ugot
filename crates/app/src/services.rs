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

#[derive(Clone)]
pub struct Services { pub store: Store, pub secrets: Arc<dyn SecretStore>, pub engine: Option<Engine>, pub assistant: Option<Assistant>, pub demo: bool,
    /// How long trouble lasts before the banner speaks of it, in milliseconds.
    pub lasts: i64 }

impl Services {
    pub fn start(store: Store, secrets: Arc<dyn SecretStore>, demo: bool) -> (Self, Option<String>) {
        let assistant = Assistant::new(store.clone(), secrets.clone());
        let mut problem = assistant.as_ref().err().map(|e| e.to_string());
        let mut s = Self { store, secrets, engine: None, assistant: assistant.ok(), demo, lasts: if quick() { 2_000 } else { crate::status::LASTS } };
        if !demo { if let Err(e) = s.restart_engine() { problem = Some(e) } }
        (s, problem)
    }
    /// Also picks up a new Google registration.
    pub fn restart_engine(&mut self) -> Result<(), String> {
        if let Some(e) = self.engine.take() { e.shutdown() }
        if self.demo { return Ok(()) }
        let client = |p| {
            let r = self.registration(p)?;
            Some(OAuthClient { id: r.id, secret: Some(r.secret).filter(|s| !s.is_empty()) })
        };
        let config = Config { google: client(Provider::Google), ..Default::default() };
        self.engine = Some(Engine::start_with(self.store.clone(), self.secrets.clone(), config, ugot_mail::Services { pace: pace(), ..Default::default() }).map_err(|e| e.to_string())?);
        Ok(())
    }
    pub fn registration(&self, p: Provider) -> Option<Registration> {
        self.store.setting::<Registration>(registration_key(p)).ok().flatten().filter(|r| !r.id.is_empty())
    }
}
