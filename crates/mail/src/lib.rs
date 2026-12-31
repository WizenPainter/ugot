//! Everything Ugot does over the network with mail: finding servers,
//! signing in, keeping mail in step over IMAP, or JMAP, fetching it over POP, and sending over SMTP.
//!
//! [`Engine`] has its own runtime. Its futures can be awaited from any executor.

#![allow(clippy::result_large_err)] // `Refused` holds three errors and is rare.

#[macro_use]
extern crate ugot_say;

mod bcc;
pub mod calendar;
pub mod check;
mod discover;
pub mod flights;
pub mod hosts;
pub mod health;
mod imap;
mod jmap;
mod jmap_sync;
mod mime;
mod net;
mod oauth;
mod outbox;
pub use outbox::SentCopy;
pub mod pair;
mod pop;
mod pop_sync;
pub mod rich;
pub mod seek;
pub mod server;
mod smtp;
mod sync;
mod trust;
mod unsubscribe;

use ugot_core::{Account, AuthKind, Endpoint, Event, NewAccount, Protocol, Provider, SecretStore, ServerSettings, Store};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    pin::Pin,
    sync::{atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst}, Arc, Mutex, MutexGuard},
    task::{Context, Poll},
    time::Duration,
};
use tokio::{runtime::{Handle, Runtime}, sync::{broadcast::{error::RecvError, Receiver}, Notify}, task::{AbortHandle, JoinHandle}};

pub use outbox::quote_head;
pub use unsubscribe::Unsubscribed;
#[doc(hidden)]
pub use oauth::{built_in, Service, Services};
pub use ugot_core::OAuthClient;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The server or provider refused the credentials: the user has to act.
    #[error("{0}")]
    SignIn(String),
    /// The connection failed; trying again later may help.
    #[error("{0}")]
    Network(String),
    /// Nobody listens where Proton Mail Bridge was. The user has to start it.
    #[error("{}", t!("Proton Mail Bridge is not running. Start it on this computer, and mail works again."))]
    NoBridge,
    /// The server is there and asks to come back later. Nothing was done.
    #[error("{0}")]
    Busy(String),
    /// The server answered, but not with what was needed.
    #[error("{0}")]
    Server(String),
    /// A send that may or may not have happened.
    #[error("{0}")]
    Unsure(String),
    #[error("{0}")]
    Invalid(String),
    /// No authority vouches for the server. The user may trust this one certificate through [`Endpoint::trusted`].
    #[error("{0}")]
    Certificate(Box<Certificate>),
    #[error("Ugot is shutting down")]
    Closed,
    #[error(transparent)]
    Core(#[from] ugot_core::Error),
}
impl Error {
    /// For the log, which must not hold anything a server or message said.
    fn kind(&self) -> &'static str {
        match self {
            Error::SignIn(_) => "sign-in refused",
            Error::Network(_) => "connection failed",
            Error::NoBridge => "Bridge not running",
            Error::Busy(_) => "server busy",
            Error::Server(_) => "server problem",
            Error::Unsure(_) => "send interrupted",
            Error::Invalid(_) => "invalid request",
            Error::Certificate(_) => "certificate not trusted",
            Error::Closed => "closed",
            Error::Core(_) => "store problem",
        }
    }
    /// For the person, and what the program or the server said, if that is something else.
    pub fn plainly(self) -> (String, Option<String>) {
        let e = self.explained();
        let said = e.to_string();
        match e {
            Error::Network(_) => (t!("The mail server is not answering").into(), Some(said)),
            Error::Busy(_) => (t!("The mail server is busy. Try again in a few minutes").into(), Some(said)),
            _ => (said, None),
        }
    }
    /// Refusals that providers word for administrators, in words that say what to do.
    fn explained(self) -> Self {
        let (Error::SignIn(m) | Error::Server(m)) = &self else { return self };
        let m = m.to_lowercase();
        let known = [("authenticated but not connected", IMAP_OFF), ("smtpclientauthentication is disabled", NO_SENDING), ("application-specific password", APP_PASSWORD), ("web login required", WEB_LOGIN), ("webloginrequired", WEB_LOGIN)];
        known.iter().find(|(k, _)| m.contains(k)).map_or(self, |(_, v)| Error::SignIn(v.to_string()))
    }
}
const IMAP_OFF: &str = "IMAP is switched off for this mailbox. Switch it on at Outlook.com under Settings, Mail, Forwarding and IMAP, then try again. For a work account, ask its administrator.";
const NO_SENDING: &str = "This account can receive mail but not send it, because sending from mail apps is switched off for it. For a work account, ask its administrator to allow authenticated SMTP.";
const APP_PASSWORD: &str = "Google needs an app password here instead of your usual one. Create it at myaccount.google.com/apppasswords, or use Sign in with Google.";
const WEB_LOGIN: &str = "Google wants to see you in the browser first. Use Sign in with Google, or sign in at mail.google.com and try again with an app password.";

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, Clone)]
pub struct Config {
    pub google: Option<OAuthClient>,
    pub microsoft: Option<OAuthClient>,
    /// Whether Google may be asked for calendars. Google wants to approve an app for that first, so it is on only in a build made with
    /// `UGOT_GOOGLE_CALENDAR=1`.
    pub google_calendar: bool,
    /// Whether Google may be asked for the permission to share them as well, which has to be approved too. `UGOT_GOOGLE_SHARING=1`.
    pub google_sharing: bool,
    /// How far back the first sync reads.
    pub sync_days: u32,
    /// Where the page of a Ugot Server is looked for. 443 is often taken, and then setup.sh there goes on from 8443.
    pub pages: Vec<u16>,
}
impl Default for Config {
    fn default() -> Self { Self { google: built_in(Provider::Google), microsoft: built_in(Provider::Microsoft), google_calendar: option_env!("UGOT_GOOGLE_CALENDAR") == Some("1"), google_sharing: option_env!("UGOT_GOOGLE_SHARING") == Some("1"), sync_days: 90, pages: [443].into_iter().chain(8443..=8450).chain([9443]).collect() } }
}

/// Why a server's certificate was refused, for the user to judge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Certificate { pub host: String, pub problem: CertificateProblem, pub issued_to: String, pub issued_by: String, pub expires: Option<i64>, pub sha256: String }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CertificateProblem { SelfSigned, UnknownIssuer, OtherName, Expired, NotYetValid,
    /// Not the one that was trusted before.
    Changed }
impl CertificateProblem {
    /// Whether trusting it anyway is a choice to offer.
    pub fn may_be_trusted(self) -> bool { !matches!(self, Self::Expired | Self::NotYetValid) }
}
impl std::fmt::Display for Certificate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "The certificate of {} is not trusted", self.host) }
}

/// Where settings came from, best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source { Known, Published, Dns, Directory,
    /// Usual names for which a mail server answered.
    Probed }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found { pub settings: ServerSettings, pub source: Source }

#[derive(Debug, Clone)]
pub struct Discovery {
    pub provider: Provider,
    /// Who runs the mail, when a source says so: "Fastmail".
    pub name: Option<String>,
    /// Best first, at most one per protocol. Empty when nothing was found.
    pub options: Vec<Found>,
    /// Something the user should know or do first.
    pub note: Option<String>,
}

/// Where a server that runs Proton Mail Bridge for its people has their mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeServer { pub incoming: Endpoint, pub outgoing: Endpoint,
    /// Its own page, where the device password comes from.
    pub setup: Option<String> }

#[derive(Clone)]
pub struct Login { pub email: String, pub name: String, pub password: String, pub outgoing_password: Option<String>, pub settings: ServerSettings }

/// What kept an account from being added. A half without an error signed in.
#[derive(Debug, Default)]
pub struct Refused { pub incoming: Option<Error>, pub outgoing: Option<Error>, pub other: Option<Error> }

/// Cheap to clone. Everything stops when the last clone is dropped or on [`Engine::shutdown`].
#[derive(Clone)]
pub struct Engine { inner: Arc<Inner> }
struct Inner { shared: Arc<Shared>, handle: Handle, runtime: Mutex<Option<Runtime>> }
impl Drop for Inner {
    fn drop(&mut self) { if let Some(r) = lock(&self.runtime).take() { finish(&self.shared, r, Duration::ZERO); } }
}
/// Everything that runs has to end before the clock of the runtime stops. What is in the middle of a step finishes it, and would panic at its next pause.
/// A step can take long, when the system asks the person about a password. Then it ends by itself, and nothing comes after it.
fn finish(shared: &Arc<Shared>, runtime: Runtime, longest: Duration) {
    if shared.tasks.end(longest) { return runtime.shutdown_background(); }
    let shared = shared.clone();
    std::thread::spawn(move || { while !shared.tasks.end(Duration::from_secs(1)) {} runtime.shutdown_background(); });
}

/// All that runs in the engine, and whether it is over.
#[derive(Default)]
struct Tasks(Mutex<(bool, Vec<AbortHandle>)>);
impl Tasks {
    fn keep<T>(&self, task: JoinHandle<T>) -> JoinHandle<T> {
        let mut all = lock(&self.0);
        if all.0 { task.abort(); }
        all.1.retain(|t| !t.is_finished());
        all.1.push(task.abort_handle());
        task
    }
    /// Lets none begin another step. True once none is in one any more.
    fn end(&self, longest: Duration) -> bool {
        { let mut all = lock(&self.0); all.0 = true; for t in &all.1 { t.abort(); } }
        let until = std::time::Instant::now() + longest;
        loop {
            if lock(&self.0).1.iter().all(|t| t.is_finished()) { return true }
            if std::time::Instant::now() >= until { return false }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

struct Shared {
    store: Store,
    secrets: Arc<dyn SecretStore>,
    config: Config,
    services: Services,
    tokens: oauth::Tokens,
    workers: Mutex<HashMap<i64, Running>>,
    schemes: Mutex<HashMap<String, jmap::Scheme>>,
    turns: Mutex<HashMap<String, Arc<pop_sync::Turn>>>,
    /// Failed tries per message, and per account (negative) to reach its sending server.
    tries: Mutex<HashMap<i64, u32>>,
    /// Copies for Sent that are being put there, or wait for it.
    filing: Mutex<HashMap<i64, outbox::Filing>>,
    /// Sent, but that could not be written down.
    loose: Mutex<Vec<outbox::Loose>>,
    probing: Mutex<HashSet<i64>>,
    checks: Mutex<HashMap<i64, check::Check>>,
    outbox: Notify,
    calendars: Notify,
    system_changed: Arc<Notify>,
    calendar_turns: Mutex<HashMap<i64, Arc<tokio::sync::Mutex<()>>>>,
    sending: AtomicUsize,
    closing: AtomicBool,
    tasks: Tasks,
}

struct Running { wake: Arc<sync::Wake>, task: JoinHandle<()> }

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }

impl Shared {
    /// The credentials, and whether they are a token that may have gone stale.
    async fn auth(&self, a: &Account, renew: bool) -> Result<(imap::Auth, bool)> {
        if a.auth == AuthKind::OAuth {
            let (token, used) = self.tokens.access(&self.store, &*self.secrets, a, renew).await?;
            return Ok((imap::Auth::Token(token), used));
        }
        Ok((imap::Auth::Password(self.password(a)?), false))
    }
    fn password(&self, a: &Account) -> Result<String> {
        tokio::task::block_in_place(|| self.secrets.get(&a.secret_key()))?.ok_or_else(|| Error::SignIn(t!("The password for this account is missing. Sign in again.").into()))
    }
    async fn imap(&self, a: &Account) -> Result<imap::Imap> { self.imap_there(a).await.map_err(|e| without_bridge(e, &a.email, &a.settings, &a.settings.incoming)) }
    async fn smtp(&self, a: &Account) -> Result<smtp::Smtp> { self.smtp_there(a).await.map_err(|e| without_bridge(e, &a.email, &a.settings, &a.settings.outgoing)) }
    async fn imap_there(&self, a: &Account) -> Result<imap::Imap> {
        let (auth, stale) = self.auth(a, false).await?;
        match imap::Imap::connect(&a.settings.incoming, &a.settings.username, &auth).await {
            Err(Error::SignIn(_)) if stale => imap::Imap::connect(&a.settings.incoming, &a.settings.username, &self.auth(a, true).await?.0).await,
            r => r,
        }
    }
    async fn smtp_there(&self, a: &Account) -> Result<smtp::Smtp> {
        let s = &a.settings;
        let user = s.outgoing_username.as_ref().unwrap_or(&s.username);
        if let Some(own) = tokio::task::block_in_place(|| self.secrets.get(&a.outgoing_secret_key()))? { return smtp::Smtp::connect(&s.outgoing, user, &imap::Auth::Password(own)).await; }
        let (auth, stale) = self.auth(a, false).await?;
        match smtp::Smtp::connect(&s.outgoing, user, &auth).await {
            Err(Error::SignIn(_)) if stale => smtp::Smtp::connect(&s.outgoing, user, &self.auth(a, true).await?.0).await,
            r => r,
        }
    }

    /// Signs in to both servers at once, so that one answer covers everything that is wrong.
    async fn prove(&self, email: &str, s: &ServerSettings, auth: &imap::Auth, own: &imap::Auth) -> Result<(), Refused> {
        if s.protocol == Protocol::Jmap {
            let jmap = self.jmap_with(s, auth, false).await.map_err(|e| Refused { incoming: Some(e), ..Refused::default() })?;
            return jmap_sync::identity(&jmap, email).await.map(drop).map_err(|e| Refused { outgoing: Some(e), ..Refused::default() });
        }
        let incoming = async {
            match s.protocol {
                // Microsoft lets people sign in to a mailbox where IMAP is off and only then says so.
                Protocol::Imap => { let mut c = imap::Imap::connect(&s.incoming, &s.username, auth).await?; c.examine("INBOX").await?; let _ = c.run(imap::Cmd::new("LOGOUT")).await; Ok(()) }
                Protocol::Pop => {
                    let imap::Auth::Password(p) = auth else { return Err(Error::Invalid(t!("POP needs a password").into())) };
                    let turn = self.turn(s);
                    let _inside = turn.wait().await;
                    let mut c = pop::Pop::connect(&s.incoming, &s.username, p).await?;
                    c.list().await?;
                    c.quit().await;
                    Ok(())
                }
                Protocol::Jmap => Ok(()),
            }
        };
        let outgoing = async {
            smtp::Smtp::connect(&s.outgoing, s.outgoing_username.as_ref().unwrap_or(&s.username), own).await?.quit().await;
            Ok(())
        };
        match tokio::join!(incoming, outgoing) {
            (Ok(()), Ok(())) => Ok(()),
            (i, o) => {
                let said = |e: Option<Error>, at| e.map(|e| without_bridge(e.explained(), email, s, at));
                Err(Refused { incoming: said(i.err(), &s.incoming), outgoing: said(o.err(), &s.outgoing), other: None })
            }
        }
    }

    /// Why this account can receive but not send, if its provider said so.
    fn cannot_send(&self, id: i64) -> Option<String> { self.store.setting(&format!("cannot_send:{id}")).ok().flatten().flatten() }
    fn set_cannot_send(&self, id: i64, why: Option<&str>) -> Result<()> {
        if self.cannot_send(id).as_deref() != why { self.store.set_setting(&format!("cannot_send:{id}"), &why)?; }
        Ok(())
    }

    fn wake(&self, account_id: i64) { if let Some(w) = lock(&self.workers).get(&account_id) { w.wake.now(); } }

    async fn stop_worker(&self, id: i64) {
        let worker = lock(&self.workers).remove(&id);
        if let Some(w) = worker { w.task.abort(); let _ = w.task.await; }
    }
    /// Starts the account's worker, replacing one that runs with older settings.
    async fn start_worker(self: &Arc<Self>, id: i64) {
        self.stop_worker(id).await;
        self.file_anew(id);
        let wake = Arc::new(sync::Wake::default());
        let task = self.tasks.keep(tokio::spawn(net::PATIENCE.scope(self.services.pace.answer, sync::run(self.clone(), id, wake.clone()))));
        if let Some(old) = lock(&self.workers).insert(id, Running { wake, task }) { old.task.abort(); }
    }

    /// Adds the account, or gives a known address its new login and servers and keeps its mail.
    async fn save(self: &Arc<Self>, a: NewAccount, secret: &str, outgoing: Option<&str>, cannot_send: Option<&str>) -> Result<Account> {
        let email = a.email.to_lowercase();
        let known = self.store.accounts()?.into_iter().find(|x| x.email == email);
        if let Some(k) = &known { self.stop_worker(k.id).await; self.tokens.forget(k.id); }
        let account = self.store.save_account(a)?;
        self.set_cannot_send(account.id, cannot_send)?;
        // With another login or server, what went wrong before says nothing.
        self.store.update_health(account.id, |h| (h.receiving, h.sending) = Default::default())?;
        if let Some(why) = cannot_send { self.not_sent(&account, &Error::SignIn(why.into()), self.services.pace.rejected); }
        let kept = tokio::task::block_in_place(|| {
            self.secrets.set(&account.secret_key(), secret)?;
            match outgoing { Some(p) => self.secrets.set(&account.outgoing_secret_key(), p), None => self.secrets.delete(&account.outgoing_secret_key()) }
        });
        if kept.is_err() && known.is_none() { self.store.delete_account(account.id)?; }
        if kept.is_ok() || known.is_some() { self.start_worker(account.id).await; }
        kept?;
        Ok(account)
    }
}

impl Engine {
    /// Starts a worker per account, the outbox sender and the snooze ticker.
    pub fn start(store: Store, secrets: Arc<dyn SecretStore>, config: Config) -> Result<Engine> { Self::start_with(store, secrets, config, Services::default()) }

    #[doc(hidden)]
    pub fn start_with(store: Store, secrets: Arc<dyn SecretStore>, config: Config, services: Services) -> Result<Engine> {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(3).thread_name("ugot-mail").enable_all().build().map_err(|e| Error::Invalid(t!("could not start: {e}")))?;
        let handle = runtime.handle().clone();
        let _in_runtime = handle.enter();
        let tokens = oauth::Tokens::new(&config, services.clone())?;
        let shared = Arc::new(Shared { store, secrets, config, services, tokens, workers: Mutex::default(), schemes: Mutex::default(), turns: Mutex::default(), tries: Mutex::default(), filing: Mutex::default(), loose: Mutex::default(), probing: Mutex::default(), checks: Mutex::default(), outbox: Notify::new(), calendars: Notify::new(), system_changed: Arc::default(), calendar_turns: Mutex::default(), sending: AtomicUsize::new(0), closing: AtomicBool::new(false), tasks: Tasks::default() });
        shared.store.recover_outbox()?;
        // What was so when Ugot was last open is not known to be so now. What failed is still to be mended.
        for a in shared.store.accounts()? { shared.store.update_health(a.id, |h| { if h.receiving.trouble.is_none() { h.receiving.state = ugot_core::health::State::Connecting; } h.progress = None; })?; }
        shared.tasks.keep(handle.spawn(listen(shared.clone(), shared.store.subscribe())));
        shared.tasks.keep(handle.spawn(outbox::run(shared.clone())));
        shared.tasks.keep(handle.spawn(wake_snoozed(shared.store.clone())));
        shared.tasks.keep(handle.spawn(health::watch(shared.clone())));
        shared.tasks.keep(handle.spawn(calendar::run(shared.clone())));
        shared.tasks.keep(handle.spawn(flights::run(shared.clone())));
        for a in shared.store.accounts()? { let s = shared.clone(); shared.tasks.keep(handle.spawn(async move { s.start_worker(a.id).await })); }
        drop(_in_runtime);
        Ok(Engine { inner: Arc::new(Inner { shared, handle, runtime: Mutex::new(Some(runtime)) }) })
    }

    fn spawn<T: Send + 'static>(&self, f: impl Future<Output = Result<T>> + Send + 'static) -> Task<T> { Task { handle: self.inner.shared.tasks.keep(self.inner.handle.spawn(f)), keep: false } }

    pub async fn discover(&self, email: String) -> Result<Discovery> {
        let shared = self.inner.shared.clone();
        self.spawn(async move { discover::discover(&email, &shared.services, &discover::Internet::new()?).await }).await
    }

    /// Where a server that runs Proton Mail Bridge has the mail. Asks that server alone, and only by its name.
    pub async fn bridge_server(&self, typed: String) -> Result<BridgeServer> {
        self.find_server(typed).await.map(|f| f.mail)
    }

    /// Signs in to both servers first and stores nothing unless both agree. Runs to
    /// completion even if the future is dropped. An address that is already here gets
    /// the new login and servers and keeps its mail.
    pub async fn add_account(&self, login: Login) -> Result<Account, Refused> {
        let shared = self.inner.shared.clone();
        let mut task = self.spawn(async move {
            let mut l = Login { email: login.email.trim().to_lowercase(), ..login };
            if !ugot_core::actions::valid_email(&l.email) { return Err(Error::Invalid(t!("That is not an email address").into())); }
            hosts::prove_bridge(&mut l.settings);
            if l.settings.protocol == Protocol::Jmap {
                match jmap::locate(&l.settings).await {
                    Ok(url) => {
                        l.settings.incoming.host = url.host_str().unwrap_or_default().into();
                        l.settings.incoming.port = url.port_or_known_default().unwrap_or(443);
                        l.settings.jmap_url = Some(url.into());
                    }
                    Err(e) => return Ok(Err(Refused { incoming: Some(e), ..Refused::default() })),
                }
            }
            let (auth, own) = (imap::Auth::Password(l.password.clone()), imap::Auth::Password(l.outgoing_password.clone().unwrap_or_else(|| l.password.clone())));
            if let Err(r) = shared.prove(&l.email, &l.settings, &auth, &own).await { return Ok(Err(r)); }
            let provider = shared.services.provider(&l.settings);
            let new = NewAccount { email: l.email, name: l.name, provider, auth: AuthKind::Password, settings: l.settings };
            shared.save(new, &l.password, l.outgoing_password.as_deref(), None).await.map(Ok)
        });
        task.keep = true;
        task.await.unwrap_or_else(|e| Err(Refused { other: Some(e), ..Refused::default() }))
    }

    /// Open [`OAuthFlow::url`] in the browser, then await [`OAuthFlow::finish`].
    pub fn begin_oauth(&self, provider: Provider, login_hint: Option<String>) -> Result<OAuthFlow> { self.oauth(provider, login_hint, None) }
    /// The same for an account that is here already, also one that had an app password until now.
    pub fn begin_oauth_again(&self, a: &Account) -> Result<OAuthFlow> { self.oauth(a.provider, Some(a.email.clone()), Some(a.id)) }
    fn oauth(&self, provider: Provider, login_hint: Option<String>, again: Option<i64>) -> Result<OAuthFlow> {
        let shared = self.inner.shared.clone();
        let pending = shared.tokens.begin(provider, login_hint.as_deref())?;
        let url = pending.url.clone();
        let task = self.spawn(async move {
            let (provider, mut who) = shared.tokens.finish(pending).await?;
            // Another mailbox must not take the place of this one, nor quietly become an account of its own.
            if let Some(a) = again.filter(|_| provider == Provider::Google).map(|id| shared.store.account(id)).transpose()?.flatten() {
                if !oauth::same_google(&a.email, &who.email) { return Err(Error::Invalid(t!("You signed in as {}, but this account is {}. Choose that one on Google’s page.", who.email, a.email))); }
                if a.settings.username.eq_ignore_ascii_case(&who.settings.username) { who.settings.username = a.settings.username; }
                (who.email, who.name) = (a.email, a.name);
            }
            let token = imap::Auth::Token(who.access_token);
            let mut refresh = who.refresh_token;
            let cannot_send = match shared.prove(&who.email, &who.settings, &token, &token).await {
                Ok(()) => None,
                // Microsoft refuses SMTP to many mailboxes, new Outlook.com ones among them, and sends for them through Graph.
                Err(Refused { incoming: None, outgoing: Some(Error::SignIn(m)), .. }) if provider == Provider::Microsoft => {
                    let (works, next) = shared.tokens.graph_works(&refresh, who.settings.client.as_ref()).await.unwrap_or((false, refresh));
                    refresh = next;
                    if works { None } else if m == NO_SENDING { Some(m) } else { return Err(Error::SignIn(m)) }
                }
                Err(Refused { incoming: None, outgoing: Some(Error::SignIn(m)), .. }) if m == NO_SENDING => Some(m),
                Err(r) => return Err(r.incoming.or(r.outgoing).or(r.other).unwrap_or(Error::Closed)),
            };
            shared.save(NewAccount { email: who.email, name: who.name, provider, auth: AuthKind::OAuth, settings: who.settings }, &refresh, None, cannot_send.as_deref()).await
        });
        Ok(OAuthFlow { url, task })
    }

    /// Stops the worker, then deletes the local mail, then the credentials. Finishes even if the future is dropped.
    /// The name of a server of one's own that still counts this computer as a device.
    pub async fn remove_account(&self, id: i64) -> Result<Option<String>> {
        let shared = self.inner.shared.clone();
        let mut task = self.spawn(async move {
            let Some(account) = shared.store.account(id)? else { return Ok(None) };
            shared.stop_worker(id).await;
            lock(&shared.checks).remove(&id);
            let still = shared.leave_server(&account).await;
            shared.forget_calendars(&shared.store.calendar_sources()?.into_iter().filter(|s| s.account_id == Some(id)).collect::<Vec<_>>())?;
            shared.store.delete_account(id)?;
            shared.tokens.forget(id);
            tokio::task::block_in_place(|| shared.secrets.delete(&account.secret_key()).and(shared.secrets.delete(&account.outgoing_secret_key())))?;
            Ok(still)
        });
        task.keep = true;
        task.await
    }

    /// Check all accounts now. Accounts waiting for a new sign-in stay quiet, because repeating a rejected login can lock them.
    pub fn sync_now(&self) {
        let shared = &self.inner.shared;
        for (id, w) in lock(&shared.workers).iter() {
            let l = shared.store.health(*id).receiving;
            if l.state == ugot_core::health::State::SignIn && l.trouble.is_some() { shared.check_refused(*id, l.state, l.detail.unwrap_or_default()) } else { shared.check_asked(*id) }
            w.wake.hurry();
            w.wake.now();
        }
        let _ = shared.store.hurry_postponed(None);
    }

    /// The user wants to know how this account is doing: tries getting and sending at once, also after a refused sign-in.
    pub fn check(&self, id: i64) {
        let shared = &self.inner.shared;
        shared.check_asked(id);
        shared.file_anew(id);
        if let Some(w) = lock(&shared.workers).get(&id) { w.wake.hurry(); w.wake.insist(); }
        let _ = shared.store.hurry_postponed(Some(id));
        shared.tasks.keep(self.inner.handle.spawn(net::PATIENCE.scope(shared.services.pace.answer, shared.clone().try_sending(id))));
    }

    /// What was sent and is not in Sent yet, oldest first.
    pub fn unfiled(&self) -> Result<Vec<SentCopy>> { outbox::waiting(&self.inner.shared) }
    /// Tries at once to put that copy in Sent. Whether it worked shows in [`Engine::unfiled`], after [`Event::Changed`].
    pub fn file_again(&self, id: i64) { outbox::file_again(&self.inner.shared, id); }
    /// The whole message, to be saved as an .eml file. `None` if it is in Sent by now.
    pub fn unfiled_source(&self, id: i64) -> Result<Option<Vec<u8>>> { Ok(self.inner.shared.store.unfiled_copy(id)?.map(|c| c.raw)) }

    /// How the last [`Engine::check`] or [`Engine::sync_now`] of every account goes or went.
    pub fn checks(&self) -> HashMap<i64, check::Check> { lock(&self.inner.shared.checks).clone() }

    /// Downloads over its own connection, so a running sync never delays it.
    pub async fn attachment(&self, message_id: i64, part: String) -> Result<Vec<u8>> {
        let shared = self.inner.shared.clone();
        self.spawn(async move {
            let gone = || Error::Invalid(t!("This attachment is no longer here").into());
            let m = shared.store.message(message_id)?.filter(|m| m.attachments.iter().any(|a| a.part == part)).ok_or_else(gone)?;
            let account = shared.store.account(m.account_id)?.ok_or_else(gone)?;
            sync::fetch_parts(&shared, &account, message_id, &[part]).await?.pop().ok_or_else(gone)
        }).await
    }

    /// Whom a sent message went to blind, from the server's copy. `None` when that does not say.
    pub async fn blind_copies(&self, message_id: i64) -> Result<Option<Vec<ugot_core::Address>>> {
        let shared = self.inner.shared.clone();
        self.spawn(async move { bcc::fetch(&shared, message_id).await }).await
    }

    /// Leaves the mailing list this message came from, or says how the user can. Only the user's own key press may lead here.
    pub async fn unsubscribe(&self, message_id: i64) -> Result<Unsubscribed> {
        let shared = self.inner.shared.clone();
        self.spawn(async move { unsubscribe::unsubscribe(&shared, message_id).await }).await
    }

    /// The whole message with all its headers, as it came.
    pub async fn source(&self, message_id: i64) -> Result<Vec<u8>> {
        let shared = self.inner.shared.clone();
        self.spawn(async move {
            let gone = || Error::Invalid(t!("This message is no longer here").into());
            let m = shared.store.message(message_id)?.ok_or_else(gone)?;
            let account = shared.store.account(m.account_id)?.ok_or_else(gone)?;
            sync::fetch_source(&shared, &account, message_id).await
        }).await
    }

    /// Sends nothing more, and waits for what is on its way. False when that takes longer than `longest`; then all goes on as before.
    pub fn pause_sending(&self, longest: Duration) -> bool {
        self.inner.shared.closing.store(true, SeqCst);
        let end = std::time::Instant::now() + longest;
        while self.inner.shared.sending.load(SeqCst) != 0 {
            if std::time::Instant::now() > end { self.go_on_sending(); return false }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }
    pub fn go_on_sending(&self) { self.inner.shared.closing.store(false, SeqCst); self.inner.shared.outbox.notify_one(); }

    /// Stops everything. Waits up to five seconds for a message that is being sent right now.
    pub fn shutdown(&self) {
        let Some(runtime) = lock(&self.inner.runtime).take() else { return };
        self.inner.shared.closing.store(true, SeqCst);
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while self.inner.shared.sending.load(SeqCst) != 0 && std::time::Instant::now() < end { std::thread::sleep(Duration::from_millis(20)); }
        // Or what is in the middle of a step would still write when the next engine has begun.
        finish(&self.inner.shared, runtime, Duration::from_millis(300));
    }
}

/// A sign-in in progress. Dropping it cancels.
pub struct OAuthFlow { pub url: String, task: Task<Account> }
impl OAuthFlow {
    /// Resolves once the user is done in the browser, after five minutes at the latest.
    pub async fn finish(self) -> Result<Account> { self.task.await }
}

struct Task<T> { handle: JoinHandle<Result<T>>, keep: bool }
impl<T> Future for Task<T> {
    type Output = Result<T>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> { Pin::new(&mut self.handle).poll(cx).map(|r| r.unwrap_or(Err(Error::Closed))) }
}
impl<T> Drop for Task<T> {
    fn drop(&mut self) { if !self.keep { self.handle.abort(); } }
}

/// Carries out at once what the user did.
async fn listen(shared: Arc<Shared>, mut events: Receiver<Event>) {
    loop {
        match events.recv().await {
            Ok(Event::LocalChange { account_id }) => if let Some(w) = lock(&shared.workers).get(&account_id) { w.wake.local_change(); },
            Ok(Event::Outbox) => shared.outbox.notify_one(),
            Ok(_) => {}
            Err(RecvError::Lagged(_)) => { shared.outbox.notify_one(); for w in lock(&shared.workers).values() { w.wake.local_change(); } }
            Err(RecvError::Closed) => return,
        }
    }
}

async fn wake_snoozed(store: Store) {
    loop {
        if let Err(e) = store.wake_snoozed(ugot_core::now_ms()) { log::warn!("snooze: {e}"); }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// A failed connection to Bridge on this computer, where the reason is usually that it was quit.
fn without_bridge(e: Error, email: &str, s: &ServerSettings, at: &Endpoint) -> Error {
    use std::net::{TcpStream, ToSocketAddrs};
    if !matches!(e, Error::Network(_)) || !hosts::is_here(&at.host) || !hosts::of(email, s).is_some_and(hosts::Host::is_bridge) { return e }
    // This computer answers at once.
    let there = (at.host.as_str(), at.port).to_socket_addrs().is_ok_and(|mut all| all.any(|a| TcpStream::connect_timeout(&a, Duration::from_millis(300)).is_ok()));
    if there { e } else { Error::NoBridge }
}

/// Text from outside, safe for a header, a log line or a label: no line breaks or control characters.
fn one_line(s: &str, max: usize) -> String {
    let words = s.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty());
    let mut out = String::new();
    for w in words {
        if !out.is_empty() { out.push(' '); }
        out.extend(w.chars().take(max));
        if out.len() >= max { break; }
    }
    if out.chars().count() > max { out = out.chars().take(max).collect(); }
    out
}

fn escape_html(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }

#[cfg(test)]
mod over {
    use super::*;
    use ugot_core::{health::State, AuthKind, MemorySecrets, NewAccount, Security};

    /// What an engine still writes after its end stands above what the next one has found out.
    #[test]
    fn an_engine_that_is_over_writes_nothing_more() {
        let store = Store::open_in_memory().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let at = Endpoint::new("127.0.0.1", port, Security::None);
        let a = store.save_account(NewAccount { email: "me@test.dev".into(), name: "Jay".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(at.clone(), at, "u") }).unwrap();
        secrets.set(&a.secret_key(), "p").unwrap();
        let mut late = 0;
        for i in 0..400 {
            let pace = health::Pace { retry: Duration::ZERO, longest: Duration::ZERO, ..Default::default() };
            let e = Engine::start_with(store.clone(), secrets.clone(), Config::default(), Services { pace, ..Services::default() }).unwrap();
            std::thread::sleep(Duration::from_micros(500 + i * 37 % 5000));
            e.shutdown();
            store.update_health(a.id, |h| h.receiving.ok(1)).unwrap();
            std::thread::sleep(Duration::from_millis(5));
            late += (store.health(a.id).receiving.state != State::Ok) as usize;
        }
        assert_eq!(late, 0, "of 400");
    }

    /// The password takes its time, as when the system asks the person whether Ugot may read it.
    struct Slow(Duration, AtomicUsize);
    impl SecretStore for Slow {
        fn get(&self, _: &str) -> ugot_core::Result<Option<String>> { self.1.fetch_add(1, SeqCst); std::thread::sleep(self.0); self.1.fetch_add(1, SeqCst); Ok(Some("p".into())) }
        fn set(&self, _: &str, _: &str) -> ugot_core::Result<()> { Ok(()) }
        fn delete(&self, _: &str) -> ugot_core::Result<()> { Ok(()) }
    }
    /// What is in the middle of a step when the engine ends must not find its clock gone after that: it panicked there.
    #[test]
    fn an_engine_ends_before_its_clock() {
        static FELL: AtomicUsize = AtomicUsize::new(0);
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |p| { if p.to_string().contains("being shutdown") { FELL.fetch_add(1, SeqCst); } before(p) }));
        // Shorter and longer than the end waits, and by dropping it.
        for (ms, dropped) in [(100, false), (600, false), (100, true)] {
            let store = Store::open_in_memory().unwrap();
            // Nobody answers there, so the next thing is a wait with an end.
            let door = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let at = Endpoint::new("127.0.0.1", door.local_addr().unwrap().port(), Security::None);
            let a = store.save_account(NewAccount { email: "me@test.dev".into(), name: "Jay".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(at.clone(), at, "u") }).unwrap();
            let secrets = Arc::new(Slow(Duration::from_millis(ms), AtomicUsize::new(0)));
            let e = Engine::start_with(store.clone(), secrets.clone(), Config::default(), Services::default()).unwrap();
            let end = std::time::Instant::now() + Duration::from_secs(10);
            while secrets.1.load(SeqCst) == 0 { assert!(std::time::Instant::now() < end, "it never asked for the password of {}", a.id); std::thread::sleep(Duration::from_millis(1)); }
            let began = std::time::Instant::now();
            if dropped { drop(e) } else { e.shutdown() }
            assert!(began.elapsed() < Duration::from_millis(500), "it held up the person for {:?}", began.elapsed());
            std::thread::sleep(Duration::from_millis(ms + 100));
            assert_eq!((FELL.load(SeqCst), secrets.1.load(SeqCst)), (0, 2), "after {ms} ms, dropped: {dropped}");
        }
    }
    /// The same with a search on the servers. Its sign-in goes on by itself, and what it is at is over when the next engine begins.
    #[test]
    fn a_search_ends_before_the_clock() {
        static FELL: AtomicUsize = AtomicUsize::new(0);
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |p| { if p.to_string().contains("being shutdown") { FELL.fetch_add(1, SeqCst); } before(p) }));
        for (ms, left) in [(100, false), (600, false), (100, true)] {
            let store = Store::open_in_memory().unwrap();
            let door = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let at = Endpoint::new("127.0.0.1", door.local_addr().unwrap().port(), Security::None);
            let secrets = Arc::new(Slow(Duration::from_millis(ms), AtomicUsize::new(0)));
            let e = Engine::start_with(store.clone(), secrets.clone(), Config::default(), Services::default()).unwrap();
            // Added past the engine, so nobody but the search asks for the password.
            store.save_account(NewAccount { email: "me@test.dev".into(), name: "Jay".into(), provider: Provider::Imap, auth: AuthKind::Password, settings: ServerSettings::imap(at.clone(), at, "u") }).unwrap();
            let search = e.search_server(ugot_core::search::Query::read("plan"), None).unwrap();
            let end = std::time::Instant::now() + Duration::from_secs(10);
            while secrets.1.load(SeqCst) == 0 { assert!(std::time::Instant::now() < end, "it never asked for the password"); std::thread::sleep(Duration::from_millis(1)); }
            let search = (!left).then_some(search);
            e.shutdown();
            if ms < 300 { assert_eq!(secrets.1.load(SeqCst), 2, "the end did not wait for the sign-in, left: {left}"); }
            std::thread::sleep(Duration::from_millis(ms + 100));
            assert_eq!((FELL.load(SeqCst), secrets.1.load(SeqCst)), (0, 2), "after {ms} ms, left: {left}");
            // Nothing begins any more, and nothing falls over that either.
            if let Some(s) = search { for a in s.asked() { s.again(a.account_id) } }
        }
    }
}
