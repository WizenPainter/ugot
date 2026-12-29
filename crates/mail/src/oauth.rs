//! Sign-in with Google and Microsoft: authorization code with PKCE, in the
//! user's own browser, returning to a one-time address on this computer.

use crate::{calendar::Kept, one_line, trust::Judge, Config, Error, OAuthClient, Result, Shared};
use base64::{prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD}, Engine as _};
use ugot_core::{actions::valid_email, calendar::{sync::Source, Origin}, lang::{self, mark}, Account, AccountStatus, Endpoint, Provider, SecretStore, Security, ServerSettings, Store};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::{Arc, Mutex}, time::{Duration, Instant}};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::timeout,
};
use url::Url;

const PATIENCE: Duration = Duration::from_secs(5 * 60);
const GMAIL_SCOPE: &str = "https://mail.google.com/";
/// Ugot's own registration with Microsoft. It is public by design: sign-in is protected by PKCE, not by a secret.
/// Its return address is `http://localhost`, for any organization and personal accounts. A fork should register its own.
pub const MICROSOFT_CLIENT: &str = "a77effaa-80c7-4ff6-b368-a046ba3bc5a9";
/// Ugot's own registration with Google: a client of type "Desktop app", as "….apps.googleusercontent.com" and "GOCSPX-…".
/// The secret is put in when Ugot is built, by `build.rs`: Google does not want it in public code. A build without it has no
/// registration, and Gmail asks for an app password. A fork should register its own.
pub const GOOGLE_CLIENT: &str = "392001232162-o8sdfgelgqg8k5873f4k74h8dnbr4ro7.apps.googleusercontent.com";
pub const GOOGLE_SECRET: &str = env!("UGOT_GOOGLE_SECRET");
/// The registration that comes with Ugot, if there is one.
pub fn built_in(p: Provider) -> Option<OAuthClient> {
    let (id, secret) = match p { Provider::Google if GOOGLE_SECRET.is_empty() => ("", ""), Provider::Google => (GOOGLE_CLIENT, GOOGLE_SECRET), Provider::Microsoft => (MICROSOFT_CLIENT, ""), Provider::Imap => ("", "") };
    client(id, secret)
}
fn client(id: &str, secret: &str) -> Option<OAuthClient> { (!id.is_empty()).then(|| OAuthClient { id: id.into(), secret: Some(secret.to_string()).filter(|s| !s.is_empty()) }) }
// A Microsoft token works for one service, so every request names the one it is for.
const MAIL_SCOPES: &str = "https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send";
const GRAPH_SCOPE: &str = "https://graph.microsoft.com/Mail.Send";
/// Asked for only when the user connects a calendar, with a sign-in and a token of its own: Google adds no permission to one that is there.
const GOOGLE_CALENDARS: [(&str, &str); 2] = [("https://www.googleapis.com/auth/calendar.calendarlist.readonly", mark("to see the list of your calendars")), ("https://www.googleapis.com/auth/calendar.events", mark("to view and edit your events"))];
/// Asked for when the user shares a calendar for the first time, never before. Kept apart, so the sign-in for the calendars stays as it is.
const GOOGLE_SHARING: &str = "https://www.googleapis.com/auth/calendar.acls";
const GRAPH_CALENDARS: &str = "https://graph.microsoft.com/Calendars.ReadWrite";
/// Graph takes 4 MB a request, and base64 adds a third.
const GRAPH_MAX: usize = 2_900_000;

/// Where a provider's services live. Tests point these at this computer.
#[derive(Debug, Clone)]
pub struct Service { pub auth_url: String, pub token_url: String, pub imap: Endpoint, pub smtp: Endpoint }
#[derive(Debug, Clone)]
pub struct Services { pub google: Service, pub microsoft: Service,
    /// Where personal Microsoft mailboxes send.
    pub outlook_smtp: Endpoint,
    /// Sends for Microsoft mailboxes that may not use SMTP.
    pub graph_send: String,
    pub google_calendar: String, pub graph_calendar: String,
    /// Other addresses for services about flights, by their id. Only for tests.
    pub flight_data: std::collections::HashMap<&'static str, String>,
    /// Shared calendars may come from this computer. Only for tests.
    pub any_address: bool,
    pub system: crate::calendar::system::System,
    pub pace: crate::health::Pace }
impl Default for Services {
    fn default() -> Self {
        let ep = |host: &str, port, security| Endpoint::new(host, port, security);
        Self {
            google: Service {
                auth_url: "https://accounts.google.com/o/oauth2/v2/auth".into(), token_url: "https://oauth2.googleapis.com/token".into(),
                imap: ep("imap.gmail.com", 993, Security::Tls), smtp: ep("smtp.gmail.com", 465, Security::Tls),
            },
            microsoft: Service {
                auth_url: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize".into(), token_url: "https://login.microsoftonline.com/common/oauth2/v2.0/token".into(),
                imap: ep("outlook.office365.com", 993, Security::Tls), smtp: ep("smtp.office365.com", 587, Security::StartTls),
            },
            outlook_smtp: ep("smtp-mail.outlook.com", 587, Security::StartTls),
            graph_send: "https://graph.microsoft.com/v1.0/me/sendMail".into(),
            google_calendar: "https://www.googleapis.com/calendar/v3/".into(), graph_calendar: "https://graph.microsoft.com/v1.0/me/".into(), flight_data: Default::default(), any_address: false, system: Default::default(),
            pace: Default::default(),
        }
    }
}
impl Services {
    fn of(&self, p: Provider) -> &Service { if p == Provider::Microsoft { &self.microsoft } else { &self.google } }
    pub fn settings(&self, p: Provider, username: &str, personal: bool) -> ServerSettings {
        let smtp = if personal && p == Provider::Microsoft { &self.outlook_smtp } else { &self.of(p).smtp };
        ServerSettings::imap(self.of(p).imap.clone(), smtp.clone(), username)
    }
    /// Known by its server, so that an account added with an app password is still treated as what it is.
    pub fn provider(&self, s: &ServerSettings) -> Provider {
        let is = |x: &Service| (&x.imap.host, x.imap.port) == (&s.incoming.host, s.incoming.port);
        if is(&self.google) { Provider::Google } else if is(&self.microsoft) { Provider::Microsoft } else { Provider::Imap }
    }
}

#[derive(Deserialize)]
struct TokenAnswer {
    access_token: String,
    #[serde(default)] refresh_token: Option<String>,
    #[serde(default)] id_token: Option<String>,
    #[serde(default)] scope: Option<String>,
    #[serde(default)] expires_in: Option<u64>,
}
#[derive(Deserialize, Default)]
struct TokenError { #[serde(default)] error: String, #[serde(default)] error_description: String, #[serde(default)] error_subtype: String }
#[derive(Deserialize)]
struct Claims {
    aud: String,
    #[serde(default)] email: Option<String>,
    #[serde(default)] preferred_username: Option<String>,
    #[serde(default)] name: Option<String>,
    #[serde(default)] tid: Option<String>,
}

/// The tenant that every personal Microsoft account belongs to.
const PERSONAL: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";

pub struct SignedIn { pub email: String, pub name: String, pub settings: ServerSettings, pub access_token: String, pub refresh_token: String }

struct Cached { refresh: String, access: String, until: Instant }

pub struct Tokens { http: reqwest::Client, services: Services, google: Option<OAuthClient>, microsoft: Option<OAuthClient>, cache: Slots, calendars: Slots }
type Slots = Mutex<HashMap<i64, Arc<tokio::sync::Mutex<Option<Cached>>>>>;

pub struct Pending { pub url: String, provider: Provider, client: OAuthClient, listener: std::net::TcpListener, redirect: String, state: String, verifier: String }

struct Asked { provider: Provider, client: OAuthClient }
/// Received straight from the token endpoint over TLS, so the signature needs no check.
fn claims(t: &TokenAnswer, client: &OAuthClient) -> Result<Claims> {
    t.id_token.as_deref().and_then(|t| t.split('.').nth(1)).and_then(|b| BASE64_URL_SAFE_NO_PAD.decode(b.trim_end_matches('=')).ok()).and_then(|b| serde_json::from_slice::<Claims>(&b).ok())
        .filter(|c| c.aud == client.id).ok_or_else(|| Error::Invalid(t!("The provider did not say who signed in").into()))
}

/// Whether two addresses open the same mailbox: Gmail ignores dots and what follows a plus.
pub(crate) fn same_google(a: &str, b: &str) -> bool {
    let plain = |s: &str| {
        let s = s.to_lowercase();
        let (user, domain) = s.rsplit_once('@').unwrap_or((&s, ""));
        if matches!(domain, "gmail.com" | "googlemail.com") { format!("{}@gmail.com", user.split('+').next().unwrap_or_default().replace('.', "")) } else { s }
    };
    plain(a) == plain(b)
}

/// Why a provider let nobody in, in words that say what to do. `None` for what only its own words explain.
/// Google shows most of these on its own page and never sends the browser back.
fn refusal(name: &str, code: &str) -> Option<String> {
    Some(match code {
        "" | "access_denied" => t!("The sign-in was cancelled. If {name} blocked it, the administrator of your account has to allow Ugot first."),
        "admin_policy_enforced" => t!("Your organization does not let Ugot in. Ask its administrator to allow Ugot at {name}."),
        "org_internal" => t!("This registration only lets in accounts of its own organization.").into(),
        "rate_limit_exceeded" => t!("{name} does not let more new people sign in to Ugot right now. Try again later."),
        _ => return None,
    })
}
fn name(p: Provider) -> &'static str { if p == Provider::Microsoft { "Microsoft" } else { "Google" } }

pub(crate) fn random() -> Result<String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| Error::Invalid(t!("no randomness: {e}")))?;
    Ok(BASE64_URL_SAFE_NO_PAD.encode(b))
}

impl Tokens {
    pub fn new(config: &Config, services: Services) -> Result<Self> {
        let http = reqwest::Client::builder().tls_backend_preconfigured(Judge::new("", None)?.config()?).redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(20)).build();
        Ok(Self { http: http.map_err(|e| Error::Server(e.to_string()))?, services, google: config.google.clone(), microsoft: config.microsoft.clone(), cache: Mutex::default(), calendars: Mutex::default() })
    }

    fn client(&self, p: Provider) -> Result<&OAuthClient> {
        let c = match p { Provider::Google => &self.google, Provider::Microsoft => &self.microsoft, Provider::Imap => return Err(Error::Invalid(t!("This account signs in with a password").into())) };
        c.as_ref().ok_or_else(|| Error::Invalid(t!("{name} sign-in is not set up in this build of Ugot", name = name(p))))
    }

    pub fn begin(&self, provider: Provider, login_hint: Option<&str>) -> Result<Pending> {
        let scopes = if provider == Provider::Google { format!("openid email profile {GMAIL_SCOPE}") } else { format!("openid email profile offline_access {MAIL_SCOPES} {GRAPH_SCOPE}") };
        self.begin_with(provider, login_hint, &scopes)
    }
    pub fn begin_calendar(&self, provider: Provider, email: &str) -> Result<Pending> {
        let scopes = if provider == Provider::Google { GOOGLE_CALENDARS.map(|s| s.0).join(" ") } else { format!("openid email profile offline_access {GRAPH_CALENDARS}") };
        self.begin_with(provider, Some(email), &scopes)
    }
    pub fn begin_sharing(&self, email: &str) -> Result<Pending> { self.begin_with(Provider::Google, Some(email), &format!("openid email {GOOGLE_SHARING}")) }
    fn begin_with(&self, provider: Provider, login_hint: Option<&str>, scopes: &str) -> Result<Pending> {
        let client = self.client(provider)?.clone();
        let io = |e: std::io::Error| Error::Network(t!("could not wait for the browser: {e}"));
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(io)?;
        listener.set_nonblocking(true).map_err(io)?;
        // Both providers ignore the port but compare the rest. Microsoft has "http://localhost" and refuses the number; Google wants the number.
        let port = listener.local_addr().map_err(io)?.port();
        let redirect = if provider == Provider::Microsoft { format!("http://localhost:{port}/") } else { format!("http://127.0.0.1:{port}") };
        let (state, verifier) = (random()?, random()?);
        let mut url = Url::parse(&self.services.of(provider).auth_url).map_err(|e| Error::Invalid(e.to_string()))?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("client_id", &client.id).append_pair("redirect_uri", &redirect).append_pair("response_type", "code").append_pair("state", &state)
                .append_pair("code_challenge", &BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier))).append_pair("code_challenge_method", "S256");
            if provider == Provider::Google {
                // Without consent Google gives a refresh token only the first time.
                q.append_pair("scope", scopes).append_pair("access_type", "offline")
                    // Whoever is already signed in there may want to add another account.
                    .append_pair("prompt", if login_hint.is_some() { "consent" } else { "select_account consent" });
            } else {
                q.append_pair("scope", scopes).append_pair("prompt", "select_account");
            }
            if let Some(h) = login_hint { q.append_pair("login_hint", h); }
        }
        Ok(Pending { url: url.into(), provider, client, listener, redirect, state, verifier })
    }

    pub async fn finish(&self, p: Pending) -> Result<(Provider, SignedIn)> {
        let (t, p) = self.exchange(p, MAIL_SCOPES).await?;
        // Google lets people untick single permissions.
        if p.provider == Provider::Google && t.scope.as_deref().is_some_and(|s| !s.split(' ').any(|s| s == GMAIL_SCOPE)) {
            return Err(Error::Invalid(t!("Google did not give Ugot access to your mail. Try again and leave the Gmail box ticked.").into()));
        }
        let refresh_token = t.refresh_token.clone().ok_or_else(|| Error::Invalid(t!("The provider did not grant lasting access. Try again.").into()))?;
        let claims = claims(&t, &p.client)?;
        let clean = |s: Option<String>| s.map(|s| s.trim().to_lowercase()).filter(|s| valid_email(s));
        let (email, login) = (clean(claims.email), clean(claims.preferred_username));
        let email = email.or_else(|| login.clone()).ok_or_else(|| Error::Invalid(t!("The provider did not say which address signed in").into()))?;
        // At Microsoft a mailbox opens under its sign-in name, which can differ from the address.
        let username = login.filter(|_| p.provider == Provider::Microsoft).unwrap_or_else(|| email.clone());
        let settings = ServerSettings { client: Some(p.client.clone()), ..self.services.settings(p.provider, &username, claims.tid.as_deref() == Some(PERSONAL)) };
        Ok((p.provider, SignedIn { email, name: one_line(&claims.name.unwrap_or_default(), 200), settings, access_token: t.access_token, refresh_token }))
    }

    async fn exchange(&self, p: Pending, scopes: &str) -> Result<(TokenAnswer, Asked)> {
        let listener = TcpListener::from_std(p.listener).map_err(|e| Error::Network(e.to_string()))?;
        let code = timeout(PATIENCE, wait_for_code(listener, &p.state, name(p.provider))).await.map_err(|_| Error::Invalid(t!("The sign-in was not finished in time. Try again.").into()))??;
        let scope = format!("openid email profile offline_access {scopes}");
        let mut ask = vec![("grant_type", "authorization_code"), ("code", code.as_str()), ("code_verifier", &p.verifier), ("redirect_uri", &p.redirect)];
        if p.provider == Provider::Microsoft { ask.push(("scope", &scope)); }
        Ok((self.request(p.provider, &p.client, &ask).await?, Asked { provider: p.provider, client: p.client }))
    }

    /// What to keep, a first token, and under which names Microsoft knows who signed in. Google was not asked for that.
    pub async fn finish_calendar(&self, p: Pending) -> Result<(Kept, String, Vec<String>)> {
        let (t, p) = self.exchange(p, GRAPH_CALENDARS).await?;
        // People can untick each of them. Better said now than found out later. No list at all means that all were given.
        let given = |s: &str| t.scope.as_deref().is_none_or(|g| g.split(' ').any(|g| g.eq_ignore_ascii_case(s) || g.eq_ignore_ascii_case(s.rsplit('/').next().unwrap_or(s))));
        if p.provider == Provider::Google {
            let missing: Vec<&str> = GOOGLE_CALENDARS.iter().filter(|s| !given(s.0)).map(|s| lang::tr(s.1)).collect();
            if let [first, more @ ..] = &missing[..] {
                return Err(Error::Invalid(match more { [] => t!("Google did not give Ugot permission {first}. Connect the calendar again and leave that box ticked."), _ => t!("Google did not give Ugot permission {first}, and also not {}. Connect the calendar again and leave both boxes ticked.", more[0]) }))
            }
        } else if !given(GRAPH_CALENDARS) { return Err(Error::Invalid(t!("Microsoft did not give Ugot access to your calendars. Try again and accept it.").into())) }
        let who = if p.provider == Provider::Google { vec![] } else { let c = claims(&t, &p.client)?; [c.email, c.preferred_username].into_iter().flatten().map(|s| s.trim().to_lowercase()).collect() };
        let refresh = t.refresh_token.ok_or_else(|| Error::Invalid(t!("The provider did not grant lasting access. Try again.").into()))?;
        Ok((Kept { refresh, client: p.client }, t.access_token, who))
    }
    /// What to keep of the permission to share, and who gave it.
    pub async fn finish_sharing(&self, p: Pending) -> Result<(Kept, Vec<String>)> {
        let (t, p) = self.exchange(p, "").await?;
        if t.scope.as_deref().is_some_and(|g| !g.split(' ').any(|g| g == GOOGLE_SHARING)) { return Err(Error::Invalid(t!("Google did not give Ugot permission to share your calendars. Try again and leave that box ticked.").into())) }
        let who = claims(&t, &p.client)?.email.into_iter().collect();
        let refresh = t.refresh_token.ok_or_else(|| Error::Invalid(t!("The provider did not grant lasting access. Try again.").into()))?;
        Ok((Kept { refresh, client: p.client }, who))
    }
    /// A working token for the calendars of this source.
    pub async fn calendar_access(&self, shared: &Shared, s: &Source, renew: bool) -> Result<String> { self.kept_access(shared, s, s.id, &s.secret, renew).await }
    /// One for sharing them. `None` when the user has not allowed that, or not any more.
    pub async fn sharing_access(&self, shared: &Shared, s: &Source, renew: bool) -> Result<Option<String>> {
        let key = s.sharing_key();
        if tokio::task::block_in_place(|| shared.secrets.get(&key))?.is_none() { return Ok(None) }
        match self.kept_access(shared, s, -s.id, &key, renew).await { Ok(t) => Ok(Some(t)), Err(Error::SignIn(_)) => Ok(None), Err(e) => Err(e) }
    }
    async fn kept_access(&self, shared: &Shared, s: &Source, slot: i64, key: &str, renew: bool) -> Result<String> {
        let slot = self.calendars.lock().unwrap_or_else(|e| e.into_inner()).entry(slot).or_default().clone();
        let mut slot = slot.lock().await;
        let text = tokio::task::block_in_place(|| shared.secrets.get(key))?.unwrap_or_default();
        let kept: Kept = serde_json::from_str(&text).map_err(|_| Error::SignIn(t!("The sign-in for this calendar is missing. Connect it again.").into()))?;
        if let Some(c) = slot.as_ref().filter(|c| !renew && c.refresh == kept.refresh && c.until > Instant::now()) { return Ok(c.access.clone()) }
        *slot = None;
        let p = if s.origin == Origin::Google { Provider::Google } else { Provider::Microsoft };
        let t = self.renew(p, Some(&kept.client), &kept.refresh, GRAPH_CALENDARS).await?;
        let next = t.refresh_token.unwrap_or_else(|| kept.refresh.clone());
        // Not for one that was removed meanwhile.
        if next != kept.refresh && shared.store.calendar_source(s.id)?.is_some_and(|n| n.secret == s.secret) {
            let text = serde_json::to_string(&Kept { refresh: next.clone(), client: kept.client }).map_err(|e| Error::Invalid(e.to_string()))?;
            tokio::task::block_in_place(|| shared.secrets.set(key, &text))?;
        }
        *slot = Some(Cached { refresh: next, access: t.access_token.clone(), until: Instant::now() + Duration::from_secs(t.expires_in.unwrap_or(300).clamp(60, 86_400) - 60) });
        Ok(t.access_token)
    }
    pub fn forget_calendar(&self, source: i64) { let mut c = self.calendars.lock().unwrap_or_else(|e| e.into_inner()); c.remove(&source); c.remove(&-source); }

    async fn request(&self, p: Provider, client: &OAuthClient, params: &[(&str, &str)]) -> Result<TokenAnswer> {
        let url = Url::parse(&self.services.of(p).token_url).map_err(|e| Error::Invalid(e.to_string()))?;
        if url.scheme() != "https" && url.host_str() != Some("127.0.0.1") { return Err(Error::Invalid(t!("sign-in must be encrypted").into())); }
        let mut form = vec![("client_id", client.id.as_str())];
        if let Some(s) = &client.secret { form.push(("client_secret", s)); }
        form.extend_from_slice(params);
        let offline = |e: reqwest::Error| Error::Network(t!("could not reach the sign-in service: {}", e.without_url()));
        let mut res = self.http.post(url).form(&form).send().await.map_err(offline)?;
        let status = res.status();
        let mut body = vec![];
        while let Some(c) = res.chunk().await.map_err(offline)? {
            body.extend_from_slice(&c);
            if body.len() > 1 << 20 { return Err(Error::Server(t!("the sign-in service sent more than Ugot accepts").into())); }
        }
        if status.is_success() { return serde_json::from_slice(&body).map_err(|_| Error::Server(t!("the sign-in service gave an unreadable answer").into())); }
        let e: TokenError = serde_json::from_slice(&body).unwrap_or_default();
        let renewing = params.contains(&("grant_type", "refresh_token"));
        // Too many at once passes, and is no reason to sign in again.
        if let Some(why) = [&e.error, &e.error_subtype].into_iter().filter(|c| !c.is_empty() && !(renewing && *c == "rate_limit_exceeded")).find_map(|c| refusal(name(p), c)) { return Err(Error::SignIn(why)); }
        // The registration itself is gone. Signing in again uses the one Ugot has now.
        if matches!(e.error.as_str(), "invalid_client" | "deleted_client" | "unauthorized_client") && renewing { return Err(Error::SignIn(t!("The sign-in of this account has ended. Sign in again.").into())); }
        let text = if !e.error_description.is_empty() { one_line(&e.error_description, 300) } else if !e.error.is_empty() { one_line(&e.error, 300) } else { t!("the sign-in service answered {status}") };
        Err(if matches!(e.error.as_str(), "invalid_grant" | "interaction_required") { Error::SignIn(text) } else { Error::Server(text) })
    }

    /// A working access token, and whether it was already in use before.
    pub async fn access(&self, store: &Store, secrets: &dyn SecretStore, account: &Account, renew: bool) -> Result<(String, bool)> {
        // One refresh at a time per account: Microsoft replaces the refresh token on each use.
        let slot = self.cache.lock().unwrap_or_else(|e| e.into_inner()).entry(account.id).or_default().clone();
        let mut slot = slot.lock().await;
        let refresh = tokio::task::block_in_place(|| secrets.get(&account.secret_key()))?.ok_or_else(|| Error::SignIn(t!("Sign in again to use this account").into()))?;
        if let Some(c) = slot.as_ref().filter(|c| !renew && c.refresh == refresh && c.until > Instant::now()) { return Ok((c.access.clone(), true)); }
        *slot = None;
        let t = self.renew(account.provider, account.settings.client.as_ref(), &refresh, MAIL_SCOPES).await.inspect_err(|e| {
            if let Error::SignIn(m) = e { let _ = store.set_account_status(account.id, AccountStatus::SignIn, Some(m)); }
        })?;
        if let (None, Ok(c)) = (&account.settings.client, self.client(account.provider)) { let _ = store.set_account_client(account.id, c); }
        let next = t.refresh_token.unwrap_or_else(|| refresh.clone());
        // Not for an account that was removed meanwhile.
        if next != refresh && store.account(account.id)?.is_some() { tokio::task::block_in_place(|| secrets.set(&account.secret_key(), &next))?; }
        *slot = Some(Cached { refresh: next, access: t.access_token.clone(), until: Instant::now() + Duration::from_secs(t.expires_in.unwrap_or(300).clamp(60, 86_400) - 60) });
        Ok((t.access_token, false))
    }

    async fn renew(&self, p: Provider, with: Option<&OAuthClient>, refresh: &str, scopes: &str) -> Result<TokenAnswer> {
        // Without offline_access Microsoft sends no new refresh token.
        let scope = format!("{scopes} offline_access");
        let mut ask = vec![("grant_type", "refresh_token"), ("refresh_token", refresh)];
        if p == Provider::Microsoft { ask.push(("scope", &scope)); }
        self.request(p, match with { Some(c) => c, None => self.client(p)? }, &ask).await
    }

    /// Whether Microsoft would send for this sign-in without SMTP, and the refresh token that is valid from now on.
    /// "!" is no message, and Microsoft complains about that only to somebody who may send.
    pub async fn graph_works(&self, refresh: &str, with: Option<&OAuthClient>) -> Result<(bool, String)> {
        let t = self.renew(Provider::Microsoft, with, refresh, GRAPH_SCOPE).await?;
        let (status, said) = self.graph(&t.access_token, "!".into()).await?;
        Ok((status == 400 && said.contains("ErrorMimeContentInvalidBase64String"), t.refresh_token.unwrap_or_else(|| refresh.into())))
    }

    /// Sends a finished message through Microsoft Graph, which reads all recipients from its headers and removes Bcc.
    pub async fn graph_send(&self, store: &Store, secrets: &dyn SecretStore, account: &Account, bcc: &[String], raw: &[u8]) -> Result<()> {
        if let Some(bad) = bcc.iter().find(|a| !valid_email(a)) { return Err(Error::Invalid(t!("\"{}\" is not an email address", one_line(bad, 200)))); }
        let mut mail = if bcc.is_empty() { vec![] } else { format!("Bcc: {}\r\n", bcc.join(",\r\n ")).into_bytes() };
        mail.extend_from_slice(raw);
        if mail.len() > GRAPH_MAX { return Err(Error::Server(t!("This message is too large: Microsoft takes at most about 3 MB from this mailbox. Remove or shrink attachments. Nothing was sent.").into())); }
        let access = {
            let slot = self.cache.lock().unwrap_or_else(|e| e.into_inner()).entry(account.id).or_default().clone();
            let mut slot = slot.lock().await;
            let refresh = tokio::task::block_in_place(|| secrets.get(&account.secret_key()))?.ok_or_else(|| Error::SignIn(t!("Sign in again to use this account").into()))?;
            let t = self.renew(Provider::Microsoft, account.settings.client.as_ref(), &refresh, GRAPH_SCOPE).await?;
            if let Some(next) = t.refresh_token.filter(|n| *n != refresh) {
                if store.account(account.id)?.is_some() { tokio::task::block_in_place(|| secrets.set(&account.secret_key(), &next))?; }
                if let Some(c) = slot.as_mut().filter(|c| c.refresh == refresh) { c.refresh = next; }
            }
            t.access_token
        };
        match self.graph(&access, BASE64_STANDARD.encode(&mail)).await? {
            (202, _) => Ok(()),
            (401 | 403, said) => Err(Error::SignIn(t!("Microsoft does not let this account send ({})", one_line(&said, 300)))),
            (429, said) => Err(Error::Busy(t!("Microsoft asks to wait before sending more ({})", one_line(&said, 300)))),
            (s @ 400..=499, said) => Err(Error::Server(t!("Microsoft refused the message ({s}: {})", one_line(&said, 300)))),
            (s, _) => Err(Error::Unsure(t!("Microsoft gave no clear answer ({s}). The message may have been sent, so check Sent before trying again."))),
        }
    }

    async fn graph(&self, access: &str, body: String) -> Result<(u16, String)> {
        let url = Url::parse(&self.services.graph_send).map_err(|e| Error::Invalid(e.to_string()))?;
        if url.scheme() != "https" && url.host_str() != Some("127.0.0.1") { return Err(Error::Invalid(t!("sending must be encrypted").into())); }
        let sent = self.http.post(url).bearer_auth(access).header("content-type", "text/plain").timeout(Duration::from_secs(120)).body(body).send().await;
        let mut res = sent.map_err(|e| if e.is_connect() { Error::Network(t!("could not reach Microsoft: {}", e.without_url())) }
            else { Error::Unsure(t!("The connection to Microsoft broke while sending. The message may have been sent, so check Sent before trying again.").into()) })?;
        let mut said = vec![];
        // The status already decides; the words only explain it.
        while let Ok(Some(c)) = res.chunk().await { said.extend_from_slice(&c); if said.len() > 1 << 16 { break; } }
        #[derive(Deserialize, Default)] struct Problem { #[serde(default)] code: String, #[serde(default)] message: String }
        #[derive(Deserialize, Default)] struct Answer { #[serde(default)] error: Problem }
        let a: Answer = serde_json::from_slice(&said).unwrap_or_default();
        Ok((res.status().as_u16(), format!("{} {}", a.error.code, a.error.message)))
    }

    pub fn forget(&self, account_id: i64) { self.cache.lock().unwrap_or_else(|e| e.into_inner()).remove(&account_id); }
}

/// Answers whatever connects until the browser brings our own `state` back.
async fn wait_for_code(listener: TcpListener, state: &str, name: &'static str) -> Result<String> {
    // Browsers open spare connections and leave them silent, so none may hold up the others.
    let mut open = JoinSet::new();
    loop {
        tokio::select! {
            c = listener.accept() => match c {
                Ok((c, _)) if open.len() < 50 => { let state = state.to_string(); open.spawn(async move { timeout(Duration::from_secs(10), answer(c, &state, name)).await.ok().flatten() }); }
                Ok(_) => {}
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            },
            Some(r) = open.join_next() => if let Ok(Some(r)) = r { return r },
        }
    }
}

async fn answer(mut c: TcpStream, state: &str, name: &str) -> Option<Result<String>> {
    let mut head = vec![];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        if head.len() > 32 * 1024 || c.read_buf(&mut head).await.ok()? == 0 { return None; }
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let path = head.strip_prefix("GET ").and_then(|h| h.split(' ').next()).unwrap_or("/none");
    let url = Url::parse("http://127.0.0.1").ok()?.join(path).ok()?;
    let get = |k: &str| url.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
    let result = if url.path() != "/" || get("state").as_deref() != Some(state) { None }
        else if let Some(code) = get("code") { Some(Ok(code)) }
        else {
            let e = get("error").unwrap_or_default();
            Some(Err(Error::Invalid(refusal(name, &e).unwrap_or_else(|| t!("The sign-in failed: {}", one_line(&get("error_description").unwrap_or(e), 300))))))
        };
    let (status, text) = match &result {
        Some(Ok(_)) => ("200 OK", t!("You can close this tab and go back to Ugot.")),
        Some(Err(_)) => ("200 OK", t!("The sign-in did not finish. You can close this tab and go back to Ugot.")),
        None => ("404 Not Found", "Nothing here."),
    };
    let page = format!("<!doctype html><meta charset=utf-8><title>Ugot</title><p style=\"font:17px system-ui;text-align:center;margin-top:30vh\">{text}</p>");
    let _ = c.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{page}", page.len()).as_bytes()).await;
    let _ = c.shutdown().await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_empty_registration_is_none() {
        assert_eq!((client("", "x"), client("a", ""), client("a", "b").and_then(|c| c.secret)), (None, Some(OAuthClient { id: "a".into(), secret: None }), Some("b".into())));
        assert_eq!(built_in(Provider::Google).is_some(), !GOOGLE_SECRET.is_empty(), "Google wants both");
        assert!(built_in(Provider::Microsoft).is_some() && built_in(Provider::Imap).is_none());
        // It is kept with the account, and its secret is in no log.
        assert!(!format!("{:?}", client("a", "hush")).contains("hush"));
    }
    #[test]
    fn one_mailbox_at_google_has_many_spellings() {
        for (a, b, same) in [("a.b@gmail.com", "AB@googlemail.com", true), ("ab+shop@gmail.com", "ab@gmail.com", true), ("a.b@example.com", "ab@example.com", false), ("a@example.com", "A@example.com", true), ("a@gmail.com", "b@gmail.com", false)] { assert_eq!(same_google(a, b), same, "{a} {b}"); }
    }
    #[test]
    fn refusals_say_what_to_do() {
        assert!(refusal("Google", "access_denied").unwrap().contains("cancelled"));
        assert!(refusal("Google", "admin_policy_enforced").unwrap().contains("administrator"));
        assert!(refusal("Google", "invalid_grant").is_none());
    }
}
