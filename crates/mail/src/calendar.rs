//! Calendars that live elsewhere. Every service says what it has in the words of `ugot_core::calendar::sync`; what follows from
//! that is decided in the database, the same for all.
//!
//! No server mails a guest unless the user pressed the button that says so ([`Push::tell`]).

pub(crate) mod caldav;
#[cfg(target_os = "macos")]
mod eventkit;
pub(crate) mod google;
pub(crate) mod graph;
pub(crate) mod link;
pub mod share;
pub mod system;

use crate::{jmap::is_safe, lock, one_line, trust::Judge, Engine, Error, Result, Shared};
use reqwest::{header, Method, StatusCode};
use std::{collections::{HashMap, HashSet}, future::Future, sync::Arc, time::{Duration, Instant}};
use ugot_core::{calendar::{invitations::MAX_INVITATION, sync::{Item, Push, Remote, Source}, Answer as Reply, Calendar, EventUndo, Found, Invitation, InvitationState, Origin}, AuthKind, Draft, Event, OAuthClient, Provider, Store};
use url::Url;

pub use caldav::CalendarServer;
pub use system::Access;

/// What became of a change.
#[derive(Debug)]
pub(crate) enum Up {
    Done(There),
    /// The service has another version than the one that was changed, or has it no more.
    Clash(Option<Item>),
    /// It understood and does not want it. With what it has instead.
    No(String, Option<Item>),
}
#[derive(Debug, Default)]
pub(crate) struct There { pub id: String, pub etag: String, pub raw: Option<String>, pub served: bool, /// Single times: start by the rule, name, version.
    pub times: Vec<(i64, String, String)>,
    /// How the event is there now, for the link of its online meeting, and why it has none.
    pub made: Option<Found>, pub trouble: Option<String>,
    /// All that was sent, as the service has it now.
    pub now: Vec<Item> }
#[derive(Debug, Default)]
pub(crate) struct Down { pub items: Vec<Item>, /// The names of everything there is, if this was all of it.
    pub all: Option<HashSet<String>>, pub sync: String }

pub(crate) trait Calendars: Sync {
    fn list(&self) -> impl Future<Output = Result<Vec<Remote>>> + Send;
    fn down(&self, calendar: &str, sync: &str, known: &HashMap<String, String>) -> impl Future<Output = Result<Down>> + Send;
    fn up(&self, calendar: &str, p: &Push) -> impl Future<Output = Result<Up>> + Send;
}

/// How long to wait each time for a link that the service has promised.
const PROMISED: [u64; 4] = [300, 700, 1500, 2500];
async fn moment(ms: u64) { tokio::time::sleep(Duration::from_millis(ms)).await }

/// Everything of one source, once: what was changed here first.
pub(crate) async fn step(store: &Store, source: &Source, s: &impl Calendars) -> Result<()> {
    let list = s.list().await?;
    let mut trouble = None;
    for k in store.found_calendars(source.id, &list)? {
        let r = async {
            for p in store.calendar_uploads(k.id)? {
                let Some(p) = store.about_to_send(&p)? else { continue };
                match s.up(&k.remote_id, &p).await? {
                    Up::Done(t) => {
                        store.went_up(&p, &t.id, &t.etag, t.raw.as_deref(), t.served, &t.times)?;
                        if p.meets() && !p.gone { store.meeting_answered(&p, t.made.as_ref(), t.trouble.map(|w| one_line(&w, 300)).as_deref())? }
                        if !p.gone { store.confirmed(&p, &t.now)? }
                    }
                    Up::Clash(theirs) => store.lost_to(&p, theirs.as_ref())?,
                    Up::No(why, theirs) => store.turned_down(&p, theirs.as_ref(), &one_line(&why, 300))?,
                }
            }
            let known = store.known_events(k.id)?;
            let d = s.down(&k.remote_id, &store.calendar_sync(k.id)?, &known).await?;
            store.came_down(k.id, &d.items, d.all.as_ref(), &d.sync)?;
            Ok(())
        }.await;
        match r {
            // The others have the same trouble.
            Err(e @ (Error::SignIn(_) | Error::Network(_) | Error::Busy(_) | Error::Certificate(_) | Error::Closed)) => return Err(e),
            Err(e) => trouble = trouble.or(Some(e)),
            Ok(()) => {}
        }
    }
    trouble.map_or(Ok(()), Err)
}

// ----------------------------------------------------------------- asking a server

pub(crate) struct Web { http: reqwest::Client, judge: Judge }
pub(crate) enum Auth<'a> { None, Basic(&'a str, &'a str), Token(&'a str) }
pub(crate) struct Answer { pub status: StatusCode, pub heads: header::HeaderMap, pub body: String }
impl Answer {
    pub fn head(&self, name: &str) -> &str { self.heads.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default() }
    pub fn json(&self) -> Result<serde_json::Value> { serde_json::from_str(&self.body).map_err(|_| Error::Server(t!("the calendar server gave an unreadable answer").into())) }
    /// For what nobody expected.
    pub fn failed(&self, said: &str) -> Error {
        let text = if said.is_empty() { t!("the calendar server answered {}", self.status) } else { one_line(said, 300) };
        match self.status.as_u16() { 401 => Error::SignIn(text), 429 | 503 => Error::Busy(text), 502 | 504 => Error::Network(text), _ => Error::Server(text) }
    }
}
const MOST: usize = 64 << 20;
impl Web {
    pub fn new(host: &str) -> Result<Self> { Self::with(host, |b| b) }
    pub fn with(host: &str, more: impl FnOnce(reqwest::ClientBuilder) -> reqwest::ClientBuilder) -> Result<Self> {
        let judge = Judge::new(host, None)?;
        // Nothing is followed by itself: a password must not go where an answer points.
        let http = more(reqwest::Client::builder().tls_backend_preconfigured(judge.config()?).redirect(reqwest::redirect::Policy::none()).referer(false).connect_timeout(Duration::from_secs(20)).read_timeout(Duration::from_secs(60)).timeout(Duration::from_secs(300))).build();
        Ok(Self { http: http.map_err(|e| Error::Server(e.to_string()))?, judge })
    }
    pub async fn ask(&self, method: &str, url: &Url, auth: &Auth<'_>, heads: &[(&str, &str)], body: Option<String>) -> Result<Answer> {
        if !is_safe(url) { return Err(Error::Invalid(t!("A calendar address has to start with https://").into())) }
        let mut r = self.http.request(Method::from_bytes(method.as_bytes()).map_err(|e| Error::Invalid(e.to_string()))?, url.clone());
        r = match auth { Auth::None => r, Auth::Basic(u, p) => r.basic_auth(u, Some(p)), Auth::Token(t) => r.bearer_auth(t) };
        for (k, v) in heads { r = r.header(*k, *v) }
        if let Some(b) = body { r = r.body(b) }
        let mut res = r.send().await.map_err(|e| self.offline(&e))?;
        let (status, heads, mut all) = (res.status(), res.headers().clone(), vec![]);
        while let Some(c) = res.chunk().await.map_err(|e| self.offline(&e))? {
            all.extend_from_slice(&c);
            if all.len() > MOST { return Err(Error::Server(t!("the calendar server sent more than Ugot accepts").into())) }
        }
        Ok(Answer { status, heads, body: String::from_utf8(all).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()) })
    }
    fn offline(&self, e: &reqwest::Error) -> Error {
        if let Some(e) = self.judge.objection() { return e }
        let mut why: &dyn std::error::Error = e;
        while let Some(s) = why.source() { why = s }
        // Never the address: the one of a link is a secret.
        Error::Network(if e.is_timeout() { t!("the calendar server stopped answering").into() } else { t!("could not reach the calendar server: {}", one_line(&why.to_string(), 200)) })
    }
}

// ----------------------------------------------------------------- the engine

const OFTEN: Duration = Duration::from_secs(5 * 60);
const SELDOM: Duration = Duration::from_secs(30 * 60);
/// So that several changes, or one and its undo, go up together.
const PAUSE: Duration = Duration::from_millis(1500);

/// How a calendar sign-in is kept: it renews only with the registration that got it.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Kept { pub refresh: String, pub client: OAuthClient }

impl Shared {
    pub(crate) fn secret_of(&self, s: &Source) -> Result<String> {
        let missing = || Error::SignIn(t!("The sign-in for this calendar is missing. Connect it again.").into());
        // With its mail account's own password.
        let key = if s.secret.is_empty() { self.store.account(s.account_id.ok_or_else(missing)?)?.ok_or_else(missing)?.secret_key() } else { s.secret.clone() };
        tokio::task::block_in_place(|| self.secrets.get(&key))?.ok_or_else(missing)
    }
    async fn step_calendar(&self, s: &Source) -> Result<()> {
        let store = &self.store;
        match s.origin {
            Origin::CalDav => { let password = self.secret_of(s)?; let dav = caldav::CalDav::new(&s.address, &s.username, &password).await?; store.server_serves(s.id, dav.serves)?; step(store, s, &dav).await }
            Origin::Link => { let link = self.secret_of(s)?; step(store, s, &link::Link::new(&link, &s.title, self.services.any_address)?).await }
            Origin::System => step(store, s, &system::OnThisMac(self.services.system.clone(), store.clone())).await,
            Origin::Google | Origin::Microsoft => {
                let mut token = self.tokens.calendar_access(self, s, false).await?;
                for again in [true, false] {
                    let r = if s.origin == Origin::Google { step(store, s, &google::Google::new(&self.services.google_calendar, &token)?).await } else { step(store, s, &graph::Graph::new(&self.services.graph_calendar, &token, &s.username)?).await };
                    match r { Err(Error::SignIn(_)) if again => token = self.tokens.calendar_access(self, s, true).await?, r => return r }
                }
                Ok(())
            }
            Origin::Ugot => Ok(()),
        }
    }
    /// Sharing does not wait until the sync is through.
    fn sharing_turn(&self, k: &Calendar) -> Arc<tokio::sync::Mutex<()>> { self.calendar_turn(-1 - k.source_id.unwrap_or(0)) }
    fn calendar_turn(&self, id: i64) -> Arc<tokio::sync::Mutex<()>> { lock(&self.calendar_turns).entry(id).or_default().clone() }
    async fn look_at_calendar(&self, s: &Source) -> Result<()> {
        // One at a time, whoever asked.
        let turn = self.calendar_turn(s.id);
        let _inside = turn.lock().await;
        let r = tokio::time::timeout(Duration::from_secs(600), self.step_calendar(s)).await.unwrap_or_else(|_| Err(Error::Network(t!("the calendar server stopped answering").into())));
        if let Err(e) = &r { log::warn!("calendar {}: {}", s.id, e.kind()) }
        self.store.calendar_checked(s.id, r.as_ref().err().map(|e| e.to_string()).as_deref())?;
        r
    }
    /// Stores the secret, reads everything once, and keeps nothing if that fails.
    async fn connect_calendar(&self, mut s: Source, secret: Option<&str>) -> Result<Source> {
        if let Some(v) = secret { s.secret = format!("calendar:{}", crate::oauth::random()?); tokio::task::block_in_place(|| self.secrets.set(&s.secret, v))?; }
        let known = self.store.calendar_sources()?;
        let new = self.store.save_calendar_source(&s)?;
        let old = known.iter().find(|k| k.id == new.id);
        // The same one again: its old secret is of no use now.
        if let Some(old) = old { if old.secret != new.secret { self.forget_secrets(old)? } self.tokens.forget_calendar(new.id); }
        let r = self.look_at_calendar(&new).await;
        if r.is_err() && old.is_none() { self.forget_calendars(std::slice::from_ref(&new))?; }
        r?;
        Ok(self.store.calendar_source(new.id)?.unwrap_or(new))
    }
    pub(crate) fn forget_calendars(&self, all: &[Source]) -> Result<()> {
        for s in all {
            self.store.remove_calendar_source(s.id)?;
            self.tokens.forget_calendar(s.id);
            self.forget_secrets(s)?;
        }
        Ok(())
    }
    fn forget_secrets(&self, s: &Source) -> Result<()> {
        if s.secret.is_empty() { return Ok(()) }
        tokio::task::block_in_place(|| { if s.origin == Origin::Google { self.secrets.delete(&s.sharing_key())? } self.secrets.delete(&s.secret) })?;
        Ok(())
    }
}

fn source(origin: Origin, account_id: Option<i64>, title: &str, address: &str, username: &str, mails: bool) -> Source { Source { id: 0, origin, account_id, title: title.into(), address: address.into(), username: username.into(), secret: String::new(), mails, checked_at: None, error: None } }

/// Keeps all calendars in step: from time to time, and at once when something was changed here.
pub(crate) async fn run(shared: Arc<Shared>) {
    let mut events = shared.store.subscribe();
    let mut last: HashMap<i64, Instant> = HashMap::new();
    // Those that failed wait for their next time, however much is changed.
    let mut waits: HashSet<i64> = HashSet::new();
    let mut asked = false;
    let mut watching = false;
    let urgent = |waits: &HashSet<i64>, last: &HashMap<i64, Instant>| shared.store.calendar_sources().unwrap_or_default().iter().any(|s| !last.contains_key(&s.id) || !waits.contains(&s.id) && shared.store.source_uploads(s.id).is_ok_and(|n| n > 0));
    loop {
        let all = shared.store.calendar_sources().unwrap_or_default();
        if let (false, true, Some(s)) = (watching, all.iter().any(|s| s.origin == Origin::System), shared.services.system.0.clone()) {
            let changed = shared.system_changed.clone();
            watching = tokio::task::spawn_blocking(move || { let yes = s.access() == Access::Allowed; if yes { s.watch(Box::new(move || changed.notify_one())) } yes }).await.unwrap_or(false);
        }
        last.retain(|id, _| all.iter().any(|s| s.id == *id));
        let due = all.iter().filter(|s| {
            let changed = shared.store.source_uploads(s.id).is_ok_and(|n| n > 0);
            let pause = if s.origin == Origin::Link { SELDOM } else { OFTEN };
            asked || last.get(&s.id).is_none_or(|t| t.elapsed() >= pause) || changed && !waits.contains(&s.id)
        });
        let done = futures_util::future::join_all(due.map(|s| { let shared = &shared; async move { (s.id, shared.look_at_calendar(s).await.is_ok()) } })).await;
        for (id, fine) in done { last.insert(id, Instant::now()); if fine { waits.remove(&id); } else { waits.insert(id); } }
        asked = false;
        let next = tokio::time::sleep(Duration::from_secs(30));
        tokio::pin!(next);
        loop {
            tokio::select! {
                () = &mut next => break,
                () = shared.calendars.notified() => { asked = true; break }
                // Several at once, as after a sync, are one.
                () = shared.system_changed.notified() => { tokio::time::sleep(PAUSE).await; last.retain(|id, _| !all.iter().any(|s| s.id == *id && s.origin == Origin::System)); break }
                e = events.recv() => match e {
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                    Ok(Event::Changed) | Err(_) => if urgent(&waits, &last) { tokio::time::sleep(PAUSE).await; break },
                    Ok(_) => {}
                }
            }
        }
    }
}

/// A sign-in in progress that asks for calendars and nothing else. Dropping it cancels.
pub struct CalendarFlow { pub url: String, task: crate::Task<Source> }
impl CalendarFlow { pub async fn finish(self) -> Result<Source> { self.task.await } }

/// What stands behind "Add calendar". Whatever goes wrong comes as an [`Error`] whose text says what to do, and then nothing was added.
/// What is here already is in `Store::calendar_sources`, with the trouble it has now in `error`.
impl Engine {
    fn keep_on<T: Send + 'static>(&self, f: impl Future<Output = Result<T>> + Send + 'static) -> crate::Task<T> { let mut t = self.spawn(f); t.keep = true; t }

    /// Looks at every calendar now. Trouble is in `Source::error` afterwards.
    pub fn sync_calendars(&self) { self.inner.shared.calendars.notify_one() }
    /// Looks at one source now, and says how it went.
    pub async fn refresh_calendars(&self, source_id: i64) -> Result<Source> {
        let shared = self.inner.shared.clone();
        self.keep_on(async move {
            let gone = || Error::Invalid(t!("These calendars are gone").into());
            let s = shared.store.calendar_source(source_id)?.ok_or_else(gone)?;
            shared.look_at_calendar(&s).await?;
            shared.store.calendar_source(source_id)?.ok_or_else(gone)
        }).await
    }
    /// Takes the calendars away from here. Nothing changes where they come from. `Store::source_uploads` says how many changes would be lost.
    pub async fn remove_calendars(&self, source_id: i64) -> Result<()> {
        let shared = self.inner.shared.clone();
        self.spawn(async move {
            let turn = shared.calendar_turn(source_id);
            let _inside = turn.lock().await;
            let s = shared.store.calendar_source(source_id)?;
            shared.forget_calendars(s.as_slice())
        }).await
    }

    /// Whether this build may ask Google or Microsoft for calendars at all. When not, do not show the button.
    pub fn can_connect_calendar(&self, p: Provider) -> bool {
        let c = &self.inner.shared.config;
        match p { Provider::Google => c.google_calendar && c.google.is_some(), Provider::Microsoft => c.microsoft.is_some(), Provider::Imap => false }
    }
    /// Asks Google or Microsoft for the calendars of an account that is here already. That is a permission of its own; the one for mail
    /// stays as it is. Open [`CalendarFlow::url`] in the browser, then await [`CalendarFlow::finish`].
    pub fn begin_calendar_oauth(&self, account_id: i64) -> Result<CalendarFlow> {
        let shared = self.inner.shared.clone();
        let a = shared.store.account(account_id)?.ok_or_else(|| Error::Invalid(t!("This account is gone").into()))?;
        if !self.can_connect_calendar(a.provider) { return Err(Error::Invalid(t!("This version of Ugot cannot connect the calendars of this account yet").into())) }
        let pending = shared.tokens.begin_calendar(a.provider, &a.email)?;
        let url = pending.url.clone();
        let task = self.spawn(async move {
            let (kept, access, who) = shared.tokens.finish_calendar(pending).await?;
            let google = a.provider == Provider::Google;
            // The first calendar of a Google account is called like the account.
            let who = if google { vec![google::Google::new(&shared.services.google_calendar, &access)?.owner().await?] } else { who };
            if !who.iter().any(|w| w.eq_ignore_ascii_case(&a.email) || w.eq_ignore_ascii_case(&a.settings.username) || google && crate::oauth::same_google(w, &a.email)) {
                return Err(Error::Invalid(t!("You signed in as {}, but this account is {}. Choose that one in the browser.", who.first().map_or("?", |w| w), a.email)))
            }
            let s = source(if google { Origin::Google } else { Origin::Microsoft }, Some(a.id), &a.email, "", &a.email, true);
            shared.connect_calendar(s, Some(&serde_json::to_string(&kept).map_err(|e| Error::Invalid(e.to_string()))?)).await
        });
        Ok(CalendarFlow { url, task })
    }

    /// Finds the calendar server for an email address, a server name or a pasted address. No password goes anywhere:
    /// show [`CalendarServer::host`] before asking for one.
    pub async fn calendar_server(&self, typed: String) -> Result<CalendarServer> { self.spawn(async move { caldav::find(&typed, &crate::discover::Internet::new()?).await }).await }
    /// The calendar server of this account, if the password that is here for its mail may be used there: only where that server is known
    /// to be the provider's own. The password can still be refused, because some providers want another one for calendars.
    pub fn calendar_server_of(&self, account_id: i64) -> Result<Option<CalendarServer>> { Ok(self.inner.shared.store.account(account_id)?.and_then(|a| caldav::own_server(&a))) }
    /// With `password` `None` the one of the mail account is used, and only for what [`Engine::calendar_server_of`] gave.
    pub async fn add_caldav(&self, server: CalendarServer, account_id: Option<i64>, username: String, password: Option<String>) -> Result<Source> {
        let shared = self.inner.shared.clone();
        self.keep_on(async move {
            let username = username.trim().to_string();
            if password.is_none() {
                let a = account_id.map(|id| shared.store.account(id)).transpose()?.flatten();
                if a.filter(|a| a.auth == AuthKind::Password).and_then(|a| caldav::own_server(&a)).is_none_or(|s| s != server) { return Err(Error::Invalid(t!("This server needs its own password").into())) }
            }
            let s = source(Origin::CalDav, account_id, if server.name.is_empty() { &server.host } else { &server.name }, &server.url, &username, false);
            shared.connect_calendar(s, password.as_deref()).await
        }).await
    }

    /// A calendar that somebody shares under a secret address. It can only be read. An empty `name` takes the calendar's own.
    pub async fn add_calendar_link(&self, link: String, name: String) -> Result<Source> {
        let shared = self.inner.shared.clone();
        self.keep_on(async move {
            let url = link::clean(&link, shared.services.any_address)?;
            for s in shared.store.calendar_sources()?.into_iter().filter(|s| s.origin == Origin::Link) { if shared.secret_of(&s).is_ok_and(|l| l == url.as_str()) { return Err(Error::Invalid(t!("This calendar is here already").into())) } }
            let s = source(Origin::Link, None, name.trim(), url.host_str().unwrap_or_default(), "", false);
            shared.connect_calendar(s, Some(url.as_str())).await
        }).await
    }

    /// Whether macOS lets Ugot see the calendars of this Mac. Never asks the user anything.
    pub fn system_calendar_access(&self) -> Access { self.inner.shared.services.system.access() }
    /// Asks macOS for the calendars of this Mac. The system shows its question the first time, so only the user's own click may lead here.
    pub async fn add_system_calendars(&self) -> Result<Source> {
        let shared = self.inner.shared.clone();
        self.keep_on(async move {
            let system = shared.services.system.clone();
            match tokio::task::spawn_blocking(move || system.ask()).await.unwrap_or(Access::Unavailable) {
                Access::Allowed => shared.connect_calendar(source(Origin::System, None, &t!("On this Mac"), "", "", false), None).await,
                Access::Unavailable => Err(Error::Invalid(t!("There are no calendars of the system that Ugot could show here").into())),
                _ => Err(system::refused()),
            }
        }).await
    }

    /// What this message says about an event. Asks the mail server only for mail that came before Ugot kept invitations.
    pub async fn invitation(&self, message_id: i64) -> Result<Option<Invitation>> {
        let shared = self.inner.shared.clone();
        self.spawn(async move {
            if let Some(i) = shared.store.invitation(message_id)? { return Ok(Some(i)) }
            let Some(m) = shared.store.message(message_id)? else { return Ok(None) };
            let Some(part) = m.attachments.iter().find(|a| matches!(a.mime.as_str(), "text/calendar" | "application/ics") && a.size <= 2 * MAX_INVITATION as u64).map(|a| a.part.clone()) else { return Ok(None) };
            let Some(a) = shared.store.account(m.account_id)? else { return Ok(None) };
            let data = crate::sync::fetch_parts(&shared, &a, message_id, &[part]).await?;
            shared.store.keep_invitation(message_id, &String::from_utf8_lossy(data.first().map_or(&[][..], |d| d)))?;
            Ok(shared.store.invitation(message_id)?)
        }).await
    }
    /// [`Store::answer_invitation`], after a look whether the account's own service has the event already, as Google and Microsoft do.
    pub async fn answer_invitation(&self, message_id: i64, answer: Reply, calendar_id: Option<i64>) -> Result<(Draft, EventUndo)> { self.on_invitation(message_id, move |s| s.answer_invitation(message_id, answer, calendar_id)).await }
    /// [`Store::answer_event`], after the same look. The draft is only given back, like there.
    pub async fn answer_event(&self, event_id: i64, original_start: Option<i64>, answer: Reply) -> Result<(Draft, EventUndo)> {
        let mail = self.inner.shared.store.event_invitation(event_id, original_start)?.message_id;
        self.on_invitation(mail, move |s| s.answer_event(event_id, original_start, answer)).await
    }
    /// [`Store::take_invitation`], after the same look.
    pub async fn take_invitation(&self, message_id: i64, calendar_id: Option<i64>) -> Result<EventUndo> { self.on_invitation(message_id, move |s| s.take_invitation(message_id, calendar_id)).await }
    async fn on_invitation<T: Send + 'static>(&self, message_id: i64, f: impl FnOnce(&Store) -> ugot_core::Result<T> + Send + 'static) -> Result<T> {
        let shared = self.inner.shared.clone();
        self.keep_on(async move {
            let (i, m) = (shared.store.invitation(message_id)?, shared.store.message(message_id)?);
            if let (Some(InvitationState::New | InvitationState::Changed), Some(m)) = (i.map(|i| i.state), m) {
                let own = shared.store.calendar_sources()?.into_iter().find(|s| s.account_id == Some(m.account_id) && matches!(s.origin, Origin::Google | Origin::Microsoft));
                // Without the network it is answered all the same.
                if let Some(s) = own { let _ = tokio::time::timeout(Duration::from_secs(10), shared.look_at_calendar(&s)).await; }
            }
            Ok(f(&shared.store)?)
        }).await
    }
}
