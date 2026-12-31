//! Looking on the mail servers themselves: in every folder, in Trash and Spam, and for mail older than what is kept here.
//!
//! What is found is not stored. It is a [`Row`] in memory for as long as somebody looks at it, so no sync, clean-up, erasing or undo can
//! take it for mail that is here. Only [`Engine::server_to_inbox`] brings one message here, once the server has it in the inbox.
//!
//! Each account has a connection of its own for this, folders are only examined and nothing is marked. The words go to the person's own
//! servers and never into the log.

mod imap;
mod jmap;

use crate::{mime, net, Engine, Error, Result, Shared};
use std::{collections::{HashMap, HashSet}, future::Future, sync::{Arc, Mutex}};
use tokio::{sync::watch, task::JoinHandle, time::timeout};
use ugot_core::{accounts_called, now_ms, search::{Place, Query, What}, zones::Zone, Account, Address, Attachment, IncomingMessage, Message, Protocol, Role};

/// So many rows at first, and so many more each time.
pub const PAGE: usize = 50;
/// A filter that the server does not know, such as the kind of a file, is looked for in so many of the latest messages of a folder.
const LOOKED_THROUGH: usize = 1000;

#[derive(Debug, Clone, PartialEq)]
pub enum Asking { /// Rows may be there already.
    Searching,
    Found, /// No connection, or it broke, or took too long. What was found until then stays. In words for the person.
    Offline(String), /// This server cannot be asked, or not this.
    NotPossible(String) }

/// How it goes with one account.
#[derive(Debug, Clone, PartialEq)]
pub struct Asked { pub account_id: i64, pub state: Asking, /// The newest first.
    pub rows: Vec<Row>, /// There is more, see [`ServerSearch::more`].
    pub more: bool, /// Folders that could not be searched, by name.
    pub missed: Vec<String>, /// What the program or the server said about a trouble. Only for a hint, `state` has the words for the person.
    pub detail: Option<String> }

/// A message on the server.
#[derive(Debug, Clone, PartialEq)]
pub struct Row { pub account_id: i64, /// Where it is, and the name of that for the screen.
    pub place: Role, pub place_name: String, pub subject: String, pub from: Address, pub to: Vec<Address>, pub date: i64, pub seen: bool, pub starred: bool, /// Without those that are pictures in the text.
    pub files: Vec<Attachment>, /// The first words, where the server gives them.
    pub snippet: String, /// The message is in the lists here as well. Then show that one: everything can be done with it as usual.
    pub here: Option<Here>, key: Key }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Here { pub message: i64, pub thread: i64, pub role: Role }
impl Row {
    /// The same for the same message, for a list on a screen.
    pub fn id(&self) -> String { match &self.key.at { At::Imap { path, validity, uid } => format!("{} {} {uid} {path}", self.account_id, validity.unwrap_or(0)), At::Jmap { id } => format!("{} {id}", self.account_id) } }
}
impl Row {
    /// Whether that can be the same mail with the same files, as far as a list tells.
    fn looks_like(&self, from: &Address, subject: &str, date: i64, files: &[Attachment]) -> bool {
        // A date in the future is shown as that of now.
        let recent = now_ms() - 60_000;
        self.from.email.eq_ignore_ascii_case(&from.email) && mime::nearly(&self.subject, subject) && (self.date == date || self.date > recent || date > recent)
            && self.files.iter().map(|f| (&f.filename, f.size)).eq(files.iter().map(|f| (&f.filename, f.size)))
    }
}
#[derive(Debug, Clone, PartialEq)]
struct Key { at: At, message_id: String }
#[derive(Debug, Clone, PartialEq)]
enum At { Imap { path: String, validity: Option<u32>, uid: u32 }, Jmap { id: String } }

/// A search on the servers. Dropping it cancels.
pub struct ServerSearch { shared: Arc<Shared>, handle: tokio::runtime::Handle, ask: Arc<Ask>, all: Arc<watch::Sender<Vec<Asked>>>, running: Mutex<HashMap<i64, (usize, JoinHandle<()>)>> }
impl Drop for ServerSearch { fn drop(&mut self) { for (_, t) in crate::lock(&self.running).values() { t.abort() } } }
impl ServerSearch {
    /// How it goes now, one for each account.
    pub fn asked(&self) -> Vec<Asked> { self.all.borrow().clone() }
    pub fn updates(&self) -> Updates { let mut rx = self.all.subscribe(); rx.mark_changed(); Updates(rx) }
    /// Gets the next rows of this account. Those that are there stay meanwhile.
    pub fn more(&self, account_id: i64) { self.ask(account_id, PAGE) }
    /// Asks this account once more, such as after a broken connection.
    pub fn again(&self, account_id: i64) { self.ask(account_id, 0) }
    fn ask(&self, account_id: i64, more: usize) {
        let mut running = crate::lock(&self.running);
        let Some((limit, old)) = running.get_mut(&account_id) else { return };
        // Pressed twice.
        if !old.is_finished() { return }
        *limit += more;
        *old = self.start(account_id, *limit);
    }
    fn start(&self, account_id: i64, limit: usize) -> JoinHandle<()> {
        let post = Post { all: self.all.clone(), account_id };
        post.change(|a| (a.state, a.detail) = (Asking::Searching, None));
        let (shared, ask) = (self.shared.clone(), self.ask.clone());
        let tasks = self.shared.clone();
        tasks.tasks.keep(self.handle.spawn(async move {
            let pace = &shared.services.pace;
            let run = net::PATIENCE.scope(pace.answer, account(&shared, &ask, &post, limit));
            let (state, detail) = match timeout(pace.search, run).await {
                Ok(Ok(())) => (Asking::Found, None),
                Ok(Err(e)) => {
                    log::info!("account {account_id}: search on the server: {}", e.kind());
                    let (away, server) = (matches!(e, Error::Network(_) | Error::Busy(_) | Error::NoBridge), matches!(e, Error::Server(_)));
                    let offline = matches!(e, Error::Network(_)) && (pace.network)().is_none();
                    let (words, said) = e.plainly();
                    let words = if offline { t!("You are offline").into() } else { words };
                    let said = said.or_else(|| server.then(|| words.clone()));
                    (if away { Asking::Offline(words) } else { Asking::NotPossible(words) }, said)
                }
                Err(_) => { log::info!("account {account_id}: search on the server took too long"); (Asking::Offline(t!("The mail server took too long to search").into()), None) }
            };
            post.change(|a| (a.state, a.detail) = (state, detail));
        }))
    }
}
/// What changes in a [`ServerSearch`], beginning with how it is now. The end comes when that is dropped.
pub struct Updates(watch::Receiver<Vec<Asked>>);
impl Updates {
    pub async fn next(&mut self) -> Option<Vec<Asked>> { self.0.changed().await.ok()?; Some(self.0.borrow_and_update().clone()) }
}

struct Post { all: Arc<watch::Sender<Vec<Asked>>>, account_id: i64 }
impl Post {
    fn change(&self, f: impl FnOnce(&mut Asked)) { self.all.send_modify(|all| if let Some(a) = all.iter_mut().find(|a| a.account_id == self.account_id) { f(a) }) }
}

/// The question, and what is needed to ask it and to check the answers.
struct Ask { query: Query, own: Vec<String>, vips: HashSet<String>, now: i64, zone: Zone }
impl Ask {
    /// Whether mail can be asked for in this place at all. `names`: of a folder or labels.
    fn covers(&self, role: Role, names: &[String]) -> bool {
        let is = |p: &Place| match p {
            Place::Inbox => role == Role::Inbox, Place::Sent => role == Role::Sent, Place::Archive => role == Role::Archive, Place::Trash => role == Role::Trash, Place::Spam => role == Role::Spam, Place::Anywhere => true,
            Place::Folder(v) => { let v = v.to_lowercase(); names.iter().any(|n| { let n = n.to_lowercase(); n == v || n.ends_with(&format!("/{v}")) }) }
        };
        let (mut asked, mut fits) = (false, false);
        for p in &self.query.parts {
            let What::In(place) = &p.what else { continue };
            if p.not { if is(place) { return false } }
            // Folders all have to fit, of the others one is enough.
            else if matches!(place, Place::Folder(_)) { if !is(place) { return false } }
            else { asked = true; fits |= is(place); }
        }
        !asked || fits
    }
    fn folders(&self) -> bool { self.query.places().any(|p| matches!(p, Place::Folder(_))) }
    /// What servers do not know, or only roughly. `files`: `None` if they are not known.
    fn fits(&self, r: &Row, files: Option<&[Attachment]>) -> bool {
        self.query.times(self.now, &self.zone).iter().all(|t| t.not != (t.from.is_none_or(|a| r.date >= a) && t.to.is_none_or(|b| r.date < b)))
            && self.query.parts.iter().all(|p| match &p.what {
                What::Unread => p.not == r.seen,
                What::Starred => p.not != r.starred,
                What::Vip => p.not != self.vips.contains(&r.from.email.to_lowercase()),
                w => files.and_then(|f| w.fits_files(f)).is_none_or(|yes| yes != p.not),
            })
    }
}

async fn account(shared: &Arc<Shared>, ask: &Ask, post: &Post, limit: usize) -> Result<()> {
    let Some(a) = shared.store.account(post.account_id)? else { return Ok(()) };
    // Trying a refused password again and again can lock the mailbox.
    if a.status == ugot_core::AccountStatus::SignIn { return Err(Error::SignIn(t!("Sign in again to use this account").into())) }
    match a.settings.protocol {
        Protocol::Imap => imap::search(shared, &a, ask, post, limit).await,
        Protocol::Jmap => jmap::search(shared, &a, ask, post, limit).await,
        Protocol::Pop => Err(Error::Invalid(t!("Mail servers cannot be searched over POP").into())),
    }
}

/// The rows so far, of which the best copy of each message counts.
#[derive(Default)]
struct Rows { list: Vec<Row>, more: bool, missed: Vec<String> }
impl Rows {
    fn add(&mut self, shared: &Shared, new: Vec<Row>) -> Result<()> {
        for mut r in new {
            if let Some((message, role)) = known(shared, &r)? {
                // Deleted for good here, and the server is about to hear of it.
                if role == Role::Gone { continue }
                let Some(m) = shared.store.message(message)? else { continue };
                r.here = Some(Here { message, thread: m.thread_id, role });
            }
            if !mime::is_made_up(&r.key.message_id) {
                let rank = |r: Role| match r { Role::Inbox => 0, Role::Sent => 1, Role::Archive => 2, Role::Folder => 3, Role::Trash => 4, _ => 5 };
                // Two different ones can have one id, and then both are shown.
                if let Some(old) = self.list.iter_mut().find(|o| o.key.message_id == r.key.message_id && o.looks_like(&r.from, &r.subject, r.date, &r.files)) { if rank(r.place) < rank(old.place) { *old = r } continue }
            }
            self.list.push(r);
        }
        Ok(())
    }
    fn show(&mut self, post: &Post, limit: usize) {
        self.list.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| a.id().cmp(&b.id())));
        self.more |= self.list.len() > limit;
        self.list.truncate(limit);
        // Fewer than there were would make a list jump.
        post.change(|a| { if self.list.len() >= a.rows.len() || a.state != Asking::Searching { a.rows = self.list.clone() } a.more = self.more; a.missed = self.missed.clone(); });
    }
    /// All there is, so what is no longer there goes.
    fn end(&mut self, post: &Post, limit: usize) { self.show(post, limit); post.change(|a| a.rows = std::mem::take(&mut self.list)); }
}

/// The same message in the store. Its place on the server tells, or else its id. Anybody who knows an id can write another mail with it, so that has to look the same.
fn known(shared: &Shared, r: &Row) -> Result<Option<(i64, Role)>> {
    let store = &shared.store;
    let named = !mime::is_made_up(&r.key.message_id);
    let fits = |id: i64| -> Result<Option<(i64, Role)>> { Ok(store.message(id)?.filter(|m| !named || r.looks_like(&m.from, &m.subject, m.date, &m.attachments)).map(|m| (m.id, m.role))) };
    let placed = match &r.key.at {
        At::Imap { path, validity, uid } => validity.map(|v| store.message_at(r.account_id, path, v, *uid)).transpose()?.flatten(),
        At::Jmap { id } => store.remote_message(r.account_id, id)?.map(fits).transpose()?.flatten(),
    };
    if placed.is_some() || !named { return Ok(placed) }
    for id in store.all_called(r.account_id, &r.key.message_id)? { if let Some(m) = fits(id)? { return Ok(Some(m)) } }
    Ok(None)
}
/// Before a message is stored: another one here may have its id already. `own`: the id that it gets then.
/// Also if that one is about to be deleted for good. It must not come back because of this.
fn give_id(shared: &Shared, m: &mut IncomingMessage, own: String) -> Result<()> {
    let gone = shared.store.find_message(m.account_id, &m.message_id)?.is_some_and(|x| x.1 == Role::Gone);
    if gone || mime::is_taken(&shared.store, m)? { mime::rename(m, own) }
    Ok(())
}

/// Signs in, also when nobody waits for it any more: a token that was just renewed would be lost with the old one no longer valid.
async fn connected<T: Send + 'static>(shared: &Shared, f: impl Future<Output = Result<T>> + Send + 'static) -> Result<T> { shared.tasks.keep(tokio::spawn(net::PATIENCE.scope(net::patience(), crate::sync::awaited(f)))).await.unwrap_or(Err(Error::Closed)) }
async fn imap(shared: &Arc<Shared>, a: &Account) -> Result<crate::imap::Imap> { let (s, a) = (shared.clone(), a.clone()); connected(shared, async move { s.imap(&a).await }).await }
async fn jmap(shared: &Arc<Shared>, a: &Account) -> Result<crate::jmap::Jmap> { let (s, a) = (shared.clone(), a.clone()); connected(shared, async move { s.jmap(&a).await }).await }

/// As the store would give it, but it is in no list: its id is 0.
fn message(m: IncomingMessage) -> Message {
    let snippet = crate::one_line(&m.text, 200);
    Message { id: 0, thread_id: 0, account_id: m.account_id, role: m.role, seen: m.seen, starred: m.flagged, message_id: m.message_id, references: m.references, subject: m.subject, from: m.from, reply_to: m.reply_to, to: m.to, cc: m.cc, bcc: Some(m.bcc).filter(|b| !b.is_empty()), date: m.date, snippet, text: m.text, html: m.html, attachments: m.attachments, unsubscribe: m.unsubscribe }
}
fn gone() -> Error { Error::Server(t!("The mail server no longer has this message").into()) }
fn here() -> Error { Error::Invalid(t!("This message is already here. Search again to see where.").into()) }

impl Engine {
    /// Asks the mail servers of these accounts, or of all, for what [`Store::find`](ugot_core::Store::find) looks for here. All at once, each over a connection of its own and
    /// for a limited time. For when somebody asks for it, and not for every letter typed.
    pub fn search_server(&self, query: Query, accounts: Option<Vec<i64>>) -> Result<ServerSearch> {
        let shared = self.inner.shared.clone();
        let mut all: Vec<Account> = shared.store.accounts()?;
        let own = all.iter().map(|a| a.email.clone()).collect();
        for p in &query.parts { if let What::Account(name) = &p.what { let these = accounts_called(&all, name); all.retain(|a| these.contains(&a.id) != p.not); } }
        all.retain(|a| !query.is_empty() && accounts.as_ref().is_none_or(|x| x.contains(&a.id)));
        let ask = Ask { query, own, vips: shared.store.vips()?.into_iter().collect(), now: now_ms(), zone: Zone::here() };
        let (tx, _) = watch::channel(all.iter().map(|a| Asked { account_id: a.id, state: Asking::Searching, rows: vec![], more: false, missed: vec![], detail: None }).collect());
        let s = ServerSearch { shared, handle: self.inner.handle.clone(), ask: Arc::new(ask), all: Arc::new(tx), running: Mutex::default() };
        for a in &all { let t = s.start(a.id, PAGE); crate::lock(&s.running).insert(a.id, (PAGE, t)); }
        Ok(s)
    }

    /// Reads a message that was found on the server. It stays unread there, and is not kept here.
    pub async fn server_message(&self, row: &Row) -> Result<Message> {
        let (shared, row) = (self.inner.shared.clone(), row.clone());
        self.spawn(async move { let a = there(&shared, &row)?; Ok(message(match &row.key.at { At::Imap { .. } => imap::read(&shared, &a, &row).await?, At::Jmap { id } => jmap::read(&shared, &a, &row, id).await?.0 })) }).await
    }
    /// One of its files, by [`Attachment::part`] of what [`Engine::server_message`] gave.
    pub async fn server_file(&self, row: &Row, part: String) -> Result<Vec<u8>> {
        let (shared, row) = (self.inner.shared.clone(), row.clone());
        self.spawn(async move {
            let a = there(&shared, &row)?;
            match &row.key.at { At::Imap { .. } => imap::file(&shared, &a, &row, &part).await, At::Jmap { .. } => crate::jmap_sync::attachments(&shared, &a, &[part]).await?.pop().ok_or_else(gone) }
        }).await
    }
    /// Moves it to the inbox on the server, wherever it is, and brings it here. Gives its conversation, or `None` if it is in the inbox but only the next sync
    /// will show it. Goes on when the future is dropped.
    /// Not for a row that is [`here`](Row::here): that takes the usual way, which can be undone.
    pub async fn server_to_inbox(&self, row: &Row) -> Result<Option<i64>> {
        let (shared, row) = (self.inner.shared.clone(), row.clone());
        let mut task = self.spawn(async move {
            let a = there(&shared, &row)?;
            // Since the search it may have come here by itself, and then the ordinary sync has it in hand.
            if known(&shared, &row)?.is_some() { return Err(here()) }
            let new = match &row.key.at { At::Imap { .. } => imap::to_inbox(&shared, &a, &row).await?, At::Jmap { id } => jmap::to_inbox(&shared, &a, &row, id).await? };
            shared.store.emit(ugot_core::Event::Changed);
            shared.wake(a.id);
            let id = shared.store.find_message(a.id, &new)?.map(|m| m.0);
            Ok(id.map(|id| shared.store.message(id)).transpose()?.flatten().map(|m| m.thread_id))
        });
        task.keep = true;
        task.await
    }
}
fn there(shared: &Shared, r: &Row) -> Result<Account> { shared.store.account(r.account_id)?.ok_or_else(gone) }
