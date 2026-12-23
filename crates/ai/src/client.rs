//! HTTP to the provider.

use crate::{mail, provider::Provider, wire::Wire, Error, Result};
use reqwest::{redirect::Policy, Client, Method, RequestBuilder, Response};
use serde_json::Value;
use std::time::Duration;

const ANTHROPIC_VERSION: &str = "2026-10-21";

pub(crate) struct Http { internet: Client, own_network: Client }

impl Http {
    pub fn new() -> Result<Self> {
        // Redirects could carry the key or the mail to another host, so none are followed.
        // The read timeout is long because models may think in silence.
        let make = |b: reqwest::ClientBuilder| b.redirect(Policy::none()).connect_timeout(Duration::from_secs(10)).read_timeout(Duration::from_secs(300)).user_agent("Ugot").build()
            .map_err(|e| Error::Invalid(format!("Could not set up networking: {e}")));
        Ok(Self { internet: make(Client::builder())?, own_network: make(Client::builder().no_proxy())? })
    }

    fn request(&self, p: &Provider, key: Option<&str>, method: Method, path: &[&str]) -> RequestBuilder {
        let mut url = p.url(path);
        if path.last().is_some_and(|s| s.ends_with(":streamGenerateContent")) { url.set_query(Some("alt=sse")); }
        let r = if p.own_network() { &self.own_network } else { &self.internet }.request(method, url);
        let (r, name, value) = match Wire::of(p.preset) {
            Wire::Anthropic => (r.header("anthropic-version", ANTHROPIC_VERSION), "x-api-key", key.map(str::to_string)),
            Wire::Gemini => (r, "x-goog-api-key", key.map(str::to_string)),
            _ => (r, "authorization", key.map(|k| format!("Bearer {k}"))),
        };
        let Some(mut value) = value.and_then(|v| reqwest::header::HeaderValue::from_str(&v).ok()) else { return r };
        value.set_sensitive(true);
        r.header(name, value)
    }

    pub async fn stream(&self, p: &Provider, key: Option<&str>, body: &Value) -> Result<Response> {
        let gemini = format!("{}:streamGenerateContent", p.model);
        let path: &[&str] = match Wire::of(p.preset) {
            Wire::Anthropic => &["v1", "messages"],
            Wire::Gemini => &["models", &gemini],
            Wire::Chat => &["chat", "completions"],
            Wire::Responses => &["responses"],
        };
        let r = self.request(p, key, Method::POST, path).header("content-type", "application/json").header("accept", "text/event-stream").body(body.to_string());
        self.send(p, key, r).await
    }

    async fn send(&self, p: &Provider, key: Option<&str>, r: RequestBuilder) -> Result<Response> {
        let mut res = r.send().await.map_err(|e| offline(p, &e))?;
        if res.status().is_success() { return Ok(res); }
        let status = res.status().as_u16();
        let retry = res.headers().get("retry-after").and_then(|v| v.to_str().ok()?.parse().ok());
        let mut body = vec![];
        while let Ok(Some(b)) = res.chunk().await { body.extend_from_slice(&b); if body.len() > 64 << 10 { break; } }
        let v = serde_json::from_slice(&body).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).into_owned()));
        Err(explain(p, key, status, &v, retry))
    }

    async fn json(&self, p: &Provider, key: Option<&str>, path: &[&str], query: &str) -> Result<Value> {
        let mut r = self.request(p, key, Method::GET, path).timeout(Duration::from_secs(30)).build().map_err(|e| offline(p, &e))?;
        if !query.is_empty() { r.url_mut().set_query(Some(query)); }
        let client = if p.own_network() { &self.own_network } else { &self.internet };
        let mut res = self.send(p, key, RequestBuilder::from_parts(client.clone(), r)).await?;
        let mut body = vec![];
        while let Some(b) = res.chunk().await.map_err(|e| offline(p, &e))? { body.extend_from_slice(&b); if body.len() > 32 << 20 { break; } }
        serde_json::from_slice(&body).map_err(|_| not_an_ai_server(p))
    }

    pub async fn models(&self, p: &Provider, key: Option<&str>) -> Result<Vec<String>> {
        // OpenRouter lists its models to anyone, which would make a wrong key look right.
        if p.preset.id == "openrouter" { self.json(p, key, &["key"], "").await?; }
        let mut out: Vec<String> = vec![];
        match Wire::of(p.preset) {
            Wire::Gemini => {
                let mut query = "pageSize=1000".to_string();
                for _ in 0..10 {
                    let v = self.json(p, key, &["models"], &query).await?;
                    let list = v["models"].as_array().ok_or_else(|| not_an_ai_server(p))?;
                    out.extend(list.iter().filter(|m| m["supportedGenerationMethods"].as_array().is_none_or(|a| a.iter().any(|x| x == "generateContent")))
                        .filter_map(|m| Some(m["name"].as_str()?.trim_start_matches("models/").to_string())));
                    match v["nextPageToken"].as_str() {
                        Some(t) if !t.is_empty() => query = reqwest::Url::parse_with_params("http://x/?pageSize=1000", [("pageToken", t)]).ok().and_then(|u| u.query().map(str::to_string)).unwrap_or_default(),
                        _ => break,
                    }
                }
            }
            wire => {
                let (path, query): (&[&str], _) = if wire == Wire::Anthropic { (&["v1", "models"], "limit=1000") } else { (&["models"], "") };
                let v = self.json(p, key, path, query).await?;
                let list = v["data"].as_array().ok_or_else(|| not_an_ai_server(p))?;
                out.extend(list.iter().filter(|m| m["capabilities"]["completion_chat"] != false).filter_map(|m| Some(m["id"].as_str()?.to_string())));
            }
        }
        const OTHER_WORK: &[&str] = &["embed", "whisper", "tts", "dall-e", "image", "moderation", "realtime", "transcribe", "audio", "sora", "ocr"];
        out.retain(|m| !OTHER_WORK.iter().any(|w| m.contains(w)));
        Ok(out)
    }
}

fn name(p: &Provider) -> String { if p.preset.id == "custom" { p.base.host_str().unwrap_or("The server").into() } else { p.preset.name.into() } }

pub(crate) fn not_an_ai_server(p: &Provider) -> Error {
    Error::Failed { provider: name(p), message: "it did not answer the way an AI server does. Check the address in Settings.".into() }
}

pub(crate) fn offline(p: &Provider, e: &reqwest::Error) -> Error {
    if p.own_network() && e.is_connect() { return Error::NotRunning { provider: name(p), url: p.config().base_url }; }
    if e.is_connect() || e.is_timeout() && !e.is_body() { Error::Offline(name(p)) } else { Error::Interrupted }
}

pub(crate) fn missing_key(p: &Provider) -> Error { Error::MissingKey(name(p)) }

/// Turns a provider's error into advice the user can follow. Codes first;
/// words only where a provider gives nothing better. `status` is 0 mid-stream.
pub(crate) fn explain(p: &Provider, key: Option<&str>, status: u16, body: &Value, retry_after: Option<u64>) -> Error {
    let e = if body["error"].is_object() { &body["error"] } else { body };
    let message = e["message"].as_str().or(body["error"].as_str()).or(e["detail"].as_str()).or(body.as_str()).unwrap_or("");
    let status = if status == 0 { e["code"].as_u64().unwrap_or(0) as u16 } else { status };
    let mut codes: Vec<&str> = [&e["type"], &e["code"], &e["status"], &e["details"]["error_code"]].iter().filter_map(|v| v.as_str()).collect();
    codes.extend(e["details"].as_array().into_iter().flatten().filter_map(|d| d["reason"].as_str()));
    let code = |list: &[&str]| codes.iter().any(|c| list.contains(c));
    let lower = message.to_lowercase();
    let says = |list: &[&str]| list.iter().any(|w| lower.contains(w));

    if status == 402
        || code(&["billing_error", "insufficient_quota", "credit_balance_exhausted", "enforced_spend_limit_reached", "organization_spend_limit_exceeded", "project_spend_limit_exceeded", "api_key_spend_limit_exceeded", "Arrearage"])
        || says(&["credit balance", "insufficient balance", "out of credits", "run out of credits"]) { return Error::OutOfCredit(name(p)); }
    if status == 413 || code(&["context_length_exceeded", "exceed_context_size_error", "request_too_large"])
        || (status == 400 || status == 0 || status == 500) && says(&["prompt is too long", "context length", "context size", "context window", "maximum context", "maximum number of tokens"]) { return Error::TooLong { model: p.model.clone() }; }
    if status == 401 || code(&["authentication_error", "invalid_api_key", "API_KEY_INVALID"]) { return if key.is_some() { Error::WrongKey(name(p)) } else { missing_key(p) }; }
    if status == 429 || code(&["rate_limit_error", "rate_limit_exceeded"]) { return Error::RateLimited { provider: name(p), retry_after }; }
    if matches!(status, 502..=504 | 529) || code(&["overloaded_error", "UNAVAILABLE", "unavailable_error"]) { return Error::Busy(name(p)); }
    if code(&["model_not_found"]) || status == 404 && !p.model.is_empty() && (says(&["model"]) || code(&["not_found_error"])) { return Error::UnknownModel { provider: name(p), model: p.model.clone() }; }
    if status == 404 || (300..400).contains(&status) { return not_an_ai_server(p); }

    // Never repeat a key, in case the provider quoted it.
    let message = match key { Some(k) if k.len() > 4 => message.replace(k, "[key]"), _ => message.to_string() };
    let message = mail::line(&message, 300);
    Error::Failed { provider: name(p), message: if message.is_empty() { format!("error {status}") } else { message } }
}
