//! Bringing in new mail over POP. Nothing on the server is ever changed or
//! deleted, and what happens to mail here stays here.

use crate::{mime, pop::Pop, sync::Wake, Error, Result, Shared};
use ugot_core::{now_ms, Account, AccountStatus, Event, IncomingMessage, Role, ServerSettings};
use std::{
    collections::{HashMap, HashSet},
    sync::{atomic::{AtomicUsize, Ordering::SeqCst}, Arc},
    time::{Duration, Instant},
};
use tokio::{sync::{Mutex, MutexGuard}, time::timeout};

/// Messages larger than this come without their attachments.
const MAX_MESSAGE: usize = 50 << 20;
/// So many old messages in a row mean that the rest is older still.
const OLD_ENOUGH: usize = 20;
/// This many new messages and none we know: the server has renamed everything.
const RENAMED: usize = 20;

/// A POP server lets one connection at a time into a mailbox, so everyone here takes turns.
#[derive(Default)]
pub struct Turn { inside: Mutex<()>, waiting: AtomicUsize }
impl Turn {
    pub async fn wait(&self) -> MutexGuard<'_, ()> {
        struct Waiting<'a>(&'a AtomicUsize);
        impl Drop for Waiting<'_> { fn drop(&mut self) { self.0.fetch_sub(1, SeqCst); } }
        self.waiting.fetch_add(1, SeqCst);
        let _waiting = Waiting(&self.waiting);
        self.inside.lock().await
    }
    fn wanted(&self) -> bool { self.waiting.load(SeqCst) > 0 }
}

pub fn mailbox(s: &ServerSettings) -> String { format!("{}\n{}", s.incoming.host.to_lowercase(), s.username) }

fn place(shared: &Shared, account_id: i64, role: Role) -> Result<mime::Place> {
    for r in &Role::NEEDED { shared.store.add_folder(account_id, r.as_str(), *r)?; }
    let folder = shared.store.folders(account_id)?.into_iter().find(|f| f.role == role).ok_or(Error::Closed)?;
    Ok(mime::Place { account_id, folder_id: folder.id, role })
}

/// Returns only on failure.
pub async fn session(shared: &Shared, account: &Account, wake: &Wake, passes: &mut usize) -> Result<std::convert::Infallible> {
    loop {
        wake.asked();
        shared.check_begins(account.id);
        // Between two parts of a long pass, whoever waits for an attachment gets a turn.
        let notice = loop { if let Some(notice) = pass(shared, account).await? { break notice; } };
        *passes += 1;
        wake.served();
        shared.store.prune()?;
        shared.store.set_account_status(account.id, AccountStatus::Ok, notice.clone().or_else(|| shared.cannot_send(account.id)).as_deref())?;
        shared.received(account.id);
        shared.check_done(account.id, notice);
        let _ = timeout(shared.services.pace.poll, wake.asked_for()).await;
    }
}

/// `None` when it was interrupted and has to go on, otherwise what the user should know, if anything.
async fn pass(shared: &Shared, account: &Account) -> Result<Option<Option<String>>> {
    let store = &shared.store;
    let place = place(shared, account.id, Role::Inbox)?;
    let inbox = store.folders(account.id)?.into_iter().find(|f| f.id == place.folder_id).ok_or(Error::Closed)?;
    if inbox.last_uid.is_none() { store.set_account_status(account.id, AccountStatus::Syncing, None)?; }

    let turn = shared.turn(&account.settings);
    let _inside = turn.wait().await;
    let mut pop = shared.pop(account).await?;
    shared.check_at(account.id, Role::Inbox, "");
    let known = store.remote(account.id)?;
    let mut listed = HashSet::new();
    let mut new: Vec<(u32, String)> = pop.list().await?.into_iter().filter(|(_, id)| listed.insert(id.clone()) && !known.contains_key(id)).collect();
    let first = inbox.last_uid.is_none() || new.len() >= RENAMED && !known.is_empty() && !listed.iter().any(|id| known.contains_key(id));
    if first && inbox.last_uid.is_some() { store.reset_folder(inbox.id, 1)?; }
    // Servers list the oldest first. The newest are wanted most, but later on their order matters.
    if first { new.reverse(); }
    let sizes = if new.is_empty() { HashMap::new() } else { pop.sizes().await? };
    let since = now_ms() - i64::from(shared.config.sync_days) * 86_400_000;

    let (mut old, mut left_out, mut shown) = (0, 0, Instant::now());
    let total = new.len();
    if first { shared.fetching(account.id, 0, total); }
    let mut it = new.into_iter();
    while let Some((n, id)) = it.next() {
        if first {
            let date = pop.top(n, 0).await?.and_then(|head| mime::received_at(&head));
            if date.is_some_and(|d| d < since) {
                store.link_remote(account.id, &id, None)?;
                old += 1;
                if old < OLD_ENOUGH { continue; }
                for (_, id) in it.by_ref() { store.link_remote(account.id, &id, None)?; }
                break;
            }
            old = 0;
        }
        let size = sizes.get(&n).copied().unwrap_or(0);
        let raw = if size > MAX_MESSAGE { pop.top(n, 5000).await?.ok_or_else(|| Error::Server(String::new())) } else { pop.fetch(n, MAX_MESSAGE).await };
        shared.check_moves(account.id);
        let raw = match raw {
            Ok(raw) => raw,
            // One damaged message must not hold up the others. It is asked for again next time.
            Err(Error::Server(_)) => { left_out += 1; continue }
            Err(e) => return Err(e),
        };
        let mut m = mime::read_whole(&place, &raw);
        if first && m.date < since { store.link_remote(account.id, &id, None)?; continue; }
        let mut before = store.find_message(account.id, &m.message_id)?;
        // Another mail with an id that is known here, such as what a mailing list made of one's own. Anybody can write one who knows the id. It is a message
        // of its own then, or it would take the place of the first, or never be seen.
        if let Some((id, _)) = before { if !store.is_it(id, &m)? {
            mime::rename(&mut m, mime::made_up(&raw));
            before = store.find_message(account.id, &m.message_id)?;
        } }
        // Mail to yourself is already here as sent mail, and has now arrived too.
        let new = if before.is_none_or(|(_, role)| role == Role::Sent) { store.ingest(&m)? } else { None };
        if let Some((id, _)) = before { if store.source(id)?.is_none() { store.set_attachments(id, &m.attachments)?; } }
        let row = new.or(store.find_message(account.id, &m.message_id)?.map(|(id, _)| id));
        // Opened is always the first one, as long as the server has it. A later one may be a forgery whose file has the same size.
        let first_there = match row { Some(r) if new.is_none() => store.remote_of(r)?.iter().any(|n| listed.contains(n)), _ => false };
        store.link_remote(account.id, &id, row.filter(|_| !first_there))?;
        if let Some(id) = new.filter(|_| !first) { store.announce(id)?; shared.check_brings(account.id); }
        if !first || shown.elapsed() > Duration::from_millis(500) { if first { shared.fetching(account.id, total - it.len(), total); } store.emit(Event::Changed); shown = Instant::now(); }
        if turn.wanted() { pop.quit().await; store.emit(Event::Changed); return Ok(None); }
    }
    pop.quit().await;
    if first { store.set_folder_progress(inbox.id, 1)?; store.emit(Event::Changed); }
    Ok(Some((left_out > 0).then(|| n!(left_out, "The mail server could not deliver {n} message", "The mail server could not deliver {n} messages"))))
}

/// The whole message from the server.
pub async fn source(shared: &Shared, account: &Account, message_id: i64) -> Result<Vec<u8>> {
    let gone = || Error::Server(t!("The mail server no longer has this message, so its attachments cannot be downloaded").into());
    let names = shared.store.remote_of(message_id)?;
    if names.is_empty() { return Err(gone()); }
    let turn = shared.turn(&account.settings);
    let _inside = turn.wait().await;
    let mut pop = shared.pop(account).await?;
    let n = pop.list().await?.into_iter().find(|(_, id)| names.contains(id)).ok_or_else(gone)?.0;
    let raw = pop.fetch(n, crate::net::HARD_LIMIT).await?;
    pop.quit().await;
    Ok(raw)
}

/// Sent mail has no other home than here.
pub fn file_sent(shared: &Shared, account: &Account, raw: &[u8]) -> Result<()> {
    let m = IncomingMessage { seen: true, ..mime::read_whole(&place(shared, account.id, Role::Sent)?, raw) };
    let id = match shared.store.ingest(&m)? { Some(id) => Some(id), None => shared.store.find_message(account.id, &m.message_id)?.map(|(id, _)| id) };
    // Also when the last try broke off right before this.
    if let Some(id) = id.filter(|_| !m.attachments.is_empty()) { shared.store.keep_source(id, raw)?; }
    shared.store.emit(Event::Changed);
    Ok(())
}

impl Shared {
    pub fn turn(&self, s: &ServerSettings) -> Arc<Turn> { crate::lock(&self.turns).entry(mailbox(s)).or_default().clone() }
    async fn pop(&self, a: &Account) -> Result<Pop> { Pop::connect(&a.settings.incoming, &a.settings.username, &self.password(a)?).await }
}
