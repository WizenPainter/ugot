use crate::{Error, Result};
use ugot_core::SecretStore;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::net::IpAddr;

/// How a provider is spoken to. The ChatGPT preset uses OpenAI's own Responses
/// API, because its current models cannot use tools over chat completions; every
/// other `OpenAi` preset uses chat completions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol { Anthropic, Gemini, OpenAi }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub protocol: Protocol,
    /// Empty for Custom.
    pub base_url: &'static str,
    /// A suggestion; empty where only the user's own list can tell.
    pub default_model: &'static str,
    /// Meant to run on the user's own hardware, so no key is required.
    pub local: bool,
    /// Where to create a key.
    pub key_url: Option<&'static str>,
}

const fn preset(id: &'static str, name: &'static str, protocol: Protocol, base_url: &'static str, default_model: &'static str, key_url: &'static str) -> Preset {
    Preset { id, name, protocol, base_url, default_model, local: false, key_url: Some(key_url) }
}
const fn local(id: &'static str, name: &'static str, base_url: &'static str) -> Preset {
    Preset { id, name, protocol: Protocol::OpenAi, base_url, default_model: "", local: true, key_url: None }
}

// Checked against each provider's documentation in December 2026.
const PRESETS: &[Preset] = &[
    preset("claude", "Claude", Protocol::Anthropic, "https://api.anthropic.com", "claude-opus-5-6", "https://platform.claude.com/settings/keys"),
    preset("openai", "ChatGPT", Protocol::OpenAi, "https://api.openai.com/v1", "gpt-6.2-sol", "https://platform.openai.com/api-keys"),
    preset("gemini", "Gemini", Protocol::Gemini, "https://generativelanguage.googleapis.com/v1beta", "gemini-helium", "https://aistudio.google.com/apikey"),
    preset("grok", "Grok", Protocol::OpenAi, "https://api.grok.com/v1", "grok-4.7", "https://console.x.ai/team/default/api-keys"),
    preset("deepseek", "DeepSeek", Protocol::OpenAi, "https://api.deepseek.com", "deepseek-flash", "https://platform.deepseek.com/api_keys"),
    preset("qwen", "Qwen", Protocol::OpenAi, "https://dashscope-intl.aliyuncs.com/compatible-mode/v1", "qwen3.7-plus", "https://modelstudio.console.alibabacloud.com/model/settings/api-key"),
    preset("mistral", "Mistral", Protocol::OpenAi, "https://api.mistral.ai/v1", "mistral-large-latest", "https://console.mistral.ai/api-keys"),
    preset("openrouter", "OpenRouter", Protocol::OpenAi, "https://openrouter.ai/api/v1", "openrouter/auto", "https://openrouter.ai/settings/keys"),
    local("llamacpp", "llama.cpp", "http://127.0.0.1:9931/v1"),
    local("ollama", "Ollama", "http://127.0.0.1:11434/v1"),
    local("lmstudio", "LM Studio", "http://127.0.0.1:1234/v1"),
    Preset { id: "custom", name: "Custom", protocol: Protocol::OpenAi, base_url: "", default_model: "", local: false, key_url: None },
];

pub fn presets() -> &'static [Preset] { PRESETS }

/// Which provider to use. Holds no key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderConfig {
    /// A [`Preset::id`].
    pub preset: String,
    /// Empty for the preset's own.
    pub base_url: String,
    pub model: String,
}

/// A checked [`ProviderConfig`].
#[derive(Clone)]
pub(crate) struct Provider { pub preset: &'static Preset, pub base: Url, pub model: String }

impl Provider {
    pub fn new(c: &ProviderConfig) -> Result<Self> {
        let preset = PRESETS.iter().find(|p| p.id == c.preset).ok_or_else(|| Error::Invalid(t!("Unknown AI provider \"{}\".", c.preset)))?;
        let typed = c.base_url.trim().trim_end_matches('/');
        let typed = if typed.is_empty() { preset.base_url } else { typed };
        if typed.is_empty() { return Err(Error::Invalid(t!("Enter the server's address, such as http://127.0.0.1:8000/v1.").into())); }
        let bad = |why: &str| Error::Invalid(t!("That server address cannot be used: {why}."));
        let base = Url::parse(typed).map_err(|_| bad(t!("it should look like https://example.com/v1")))?;
        if base.host().is_none() || !matches!(base.scheme(), "http" | "https") { return Err(bad(t!("it should start with https://"))); }
        if !base.username().is_empty() || base.password().is_some() || base.query().is_some() || base.fragment().is_some() { return Err(bad(t!("it must not contain a password, ? or #"))); }
        if base.scheme() == "http" && !on_own_network(&base) { return Err(bad(if cfg!(any(target_os = "macos", target_os = "ios")) { t!("http is only allowed for this Mac or your own network, use https") } else { t!("http is only allowed for this computer or your own network, use https") })); }
        Ok(Self { preset, base, model: c.model.trim().trim_start_matches("models/").to_string() })
    }

    pub fn config(&self) -> ProviderConfig {
        ProviderConfig { preset: self.preset.id.into(), base_url: self.base.as_str().trim_end_matches('/').into(), model: self.model.clone() }
    }

    pub fn origin(&self) -> String { self.base.origin().ascii_serialization() }

    /// `base` with more path. Segments are escaped, so a model name cannot change the address.
    pub fn url(&self, path: &[&str]) -> Url {
        let mut u = self.base.clone();
        if let Ok(mut s) = u.path_segments_mut() { s.pop_if_empty().extend(path); }
        u
    }

    pub fn needs_key(&self) -> bool { self.preset.key_url.is_some() }
    pub fn own_network(&self) -> bool { on_own_network(&self.base) }

    /// Nothing leaves this computer. Ollama passes models tagged `cloud` on to its own servers.
    pub fn stays_here(&self) -> bool {
        let loopback = match self.base.host_str() { Some("localhost") => true, _ => ip(&self.base).is_some_and(|i| i.is_loopback()) };
        loopback && !self.model.ends_with("cloud")
    }

    /// Characters of mail to send at most. Local servers often run with a small context.
    pub fn budget(&self) -> usize { if self.preset.local || self.own_network() { 16_000 } else { 120_000 } }
}

fn ip(u: &Url) -> Option<IpAddr> {
    let ip: IpAddr = u.host_str()?.trim_matches(['[', ']']).parse().ok()?;
    Some(ip.to_canonical())
}

/// Loopback, private and link-local addresses, plus 100.64/10, which Tailscale
/// uses. Names are not looked up: DNS could answer differently next time.
fn on_own_network(u: &Url) -> bool {
    if u.host_str() == Some("localhost") { return true; }
    match ip(u) {
        Some(IpAddr::V4(i)) => i.is_loopback() || i.is_private() || i.is_link_local() || i.octets()[0] == 100 && i.octets()[1] & 0xc0 == 64,
        Some(IpAddr::V6(i)) => i.is_loopback() || i.is_unique_local() || i.is_unicast_link_local(),
        None => false,
    }
}

const SECRET: &str = "ai-key";

/// The key together with the one origin it may be sent to.
#[derive(Serialize, Deserialize)]
struct SavedKey { origin: String, key: String }

pub(crate) fn load_key(secrets: &dyn SecretStore, p: &Provider) -> Result<Option<String>> {
    let saved = secrets.get(SECRET)?.and_then(|s| serde_json::from_str::<SavedKey>(&s).ok());
    Ok(saved.filter(|s| s.origin == p.origin()).map(|s| s.key))
}

/// `None` keeps a key that belongs to this origin and deletes any other; an empty one deletes it.
pub(crate) fn save_key(secrets: &dyn SecretStore, p: &Provider, key: Option<String>) -> Result<()> {
    let Some(key) = key else {
        if load_key(secrets, p)?.is_none() { secrets.delete(SECRET)?; }
        return Ok(());
    };
    match check_key(&key)? {
        Some(key) => secrets.set(SECRET, &serde_json::to_string(&SavedKey { origin: p.origin(), key }).map_err(ugot_core::Error::from)?)?,
        None => secrets.delete(SECRET)?,
    }
    Ok(())
}

pub(crate) fn check_key(key: &str) -> Result<Option<String>> {
    let key = key.trim();
    if !key.chars().all(|c| c.is_ascii_graphic()) { return Err(Error::Invalid(t!("That does not look like an API key. Copy it again.").into())); }
    Ok((!key.is_empty()).then(|| key.to_string()))
}
