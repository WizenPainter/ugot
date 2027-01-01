//! Keeping one account in step with its server, over one connection.

use crate::{
    imap::{copied_uids, copied_under, envelope_id, erase::{Kept, Placed, There}, uid_set, Cmd, Imap, Item, ListEntry},
    jmap_sync, mime, pop_sync, Error, Result, Shared,
};
mod bins;
mod folders;
mod names;
/// What the user sees when the server says no.
pub(crate) fn folder_kept(change: Option<ugot_core::FolderChange>, name: &str, why: &str) -> String {
    let why = crate::one_line(why, 200);
    match change {
        Some(ugot_core::FolderChange::Create) => t!("The mail server did not make the folder {name}: {why}"),
        Some(ugot_core::FolderChange::Rename) => t!("The mail server did not rename the folder to {name}: {why}"),
        _ => t!("The mail server did not delete the folder {name}: {why}"),
    }
}

use ugot_core::{actions::{Copying, DirtyMessage}, folders::Adopted, now_ms, store::Lost, Account, AccountStatus, Category, Event, Folder, Protocol, Role, Store};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{atomic::{AtomicBool, AtomicI64, Ordering::SeqCst}, Arc},
    time::{Duration, Instant},
};
use tokio::{sync::Notify, time::sleep};

/// How much of one message is downloaded. The rest is attachments, fetched when opened.
pub const MAX_SOURCE: usize = 1_500_000;
const BATCH: usize = 25;
/// People re-sort mail in Gmail itself, so stored categories are checked again now and then.
const RECHECK: Duration = Duration::from_secs(10 * 60);
/// How often changed mail without a place is looked for while a folder cannot be asked. With the growing pauses that is about ten minutes.
const TRIES: u32 = 6;
/// So often in a row may the line drop over the same thing before the rest goes on without it.
const DROPS: u32 = 3;

/// Nothing stands still for so long unless the app does.
const ASIDE: i64 = 3000;
/// Does this, and tells whether the app stood still meanwhile, as a phone lets it while another one is open. What the line does then says nothing about the server.
async fn aside<T>(f: impl std::future::Future<Output = T>) -> (T, bool) {
    tokio::pin!(f);
    let (mut seen, mut stood) = (now_ms(), false);
    loop {
        let r = tokio::select! { biased; r = &mut f => Some(r), _ = sleep(Duration::from_secs(1)) => None };
        stood |= now_ms() - seen > ASIDE;
        seen = now_ms();
        if let Some(r) = r { return (r, stood); }
    }
}

/// Setting: how often in a row the line dropped while changes were sent.
fn held_key(account: i64) -> String { format!("held:{account}") }

#[derive(Default)]
pub struct Wake { notify: Notify, pub local: AtomicBool, asked: AtomicBool, insisted: AtomicBool, afresh: Notify, awaited: AtomicBool, hurry: Notify, /// Folders that were left alone before this are tried again.
    anew: AtomicI64 }
tokio::task_local! { static WAKE: Arc<Wake>; }
/// Ends when a line that has not said anything yet is better given up for a new one: after a third of the usual patience,
/// or after a twelfth if somebody pressed Refresh and is waiting. Some lines have no other end, as after a change of network,
/// and nothing tells us so.
async fn stuck() {
    let (began, all) = (tokio::time::Instant::now(), crate::net::patience());
    let asked = async { match WAKE.try_with(Arc::clone) { Ok(w) => while !w.awaited.load(SeqCst) { w.hurry.notified().await }, Err(_) => std::future::pending().await } };
    tokio::select! { _ = asked => tokio::time::sleep_until(began + all / 12).await, _ = sleep(all / 3) => {} }
}
/// Somebody waits for this from the start, as for a search: see [`stuck`].
pub(crate) async fn awaited<T>(f: impl std::future::Future<Output = T>) -> T { let w = Arc::new(Wake::default()); w.hurry(); WAKE.scope(w, f).await }
/// Everything up to the sign-in, tried twice at most. A line that stays silent is given up once, long before the server has to
/// answer. The second gets all the time there is, so that one who is always slow is still reached.
pub(crate) async fn reach<T>(first: impl std::future::Future<Output = Result<T>>, second: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    tokio::select! { r = first => return r, _ = stuck() => {} }
    second.await
}
impl Wake {
    /// Somebody waits for what comes of this, until the next look has worked.
    pub fn hurry(&self) { self.awaited.store(true, SeqCst); self.hurry.notify_one(); }
    pub fn now(&self) { self.asked.store(true, SeqCst); self.notify.notify_one(); }
    /// Also after a refused sign-in, which [`Wake::now`] does not repeat.
    pub fn insist(&self) { self.anew.store(now_ms(), SeqCst); self.insisted.store(true, SeqCst); self.now(); }
    /// Drop the connection, which may be dead, and try again at once.
    pub fn renew(&self) { self.afresh.notify_one(); }
    pub(crate) fn served(&self) { self.awaited.store(false, SeqCst); }
    pub fn local_change(&self) { self.local.store(true, SeqCst); self.notify.notify_one(); }
    pub async fn notified(&self) { self.notify.notified().await; }
    /// Whether [`Wake::now`] was called since the last time.
    pub fn asked(&self) -> bool { self.asked.swap(false, SeqCst) }
    /// Waits for that, whatever else happens.
    pub async fn asked_for(&self) { while !self.asked() { self.notify.notified().await; } }
}

pub async fn run(shared: Arc<Shared>, account_id: i64, wake: Arc<Wake>) {
    let mut failures = 0;
    wake.anew.store(now_ms(), SeqCst);
    loop {
        let account = match shared.store.account(account_id) {
            Ok(Some(a)) => a,
            Ok(None) => return,
            Err(_) => { sleep(Duration::from_secs(10)).await; continue }
        };
        let pace = &shared.services.pace;
        let started = Instant::now();
        shared.receiving_starts(account_id);
        shared.check_begins(account_id);
        // Dropped at any point, as when the account is removed: what is not finished is done again.
        let (e, passes) = tokio::select! { r = WAKE.scope(wake.clone(), stay(&shared, account.clone(), &wake)) => r, _ = wake.afresh.notified() => { failures = 0; continue } };
        let e = e.explained();
        log::info!("account {account_id}: {}", e.kind());
        if let Error::SignIn(m) = &e {
            let _ = shared.store.set_account_status(account_id, AccountStatus::SignIn, Some(m));
            shared.not_received(&account, &e, pace.rejected);
            shared.check_stops(account_id, &e);
            wake.insisted.store(false, SeqCst);
            let end = sleep(pace.rejected);
            tokio::pin!(end);
            loop { tokio::select! { _ = &mut end => break, _ = wake.notify.notified() => if wake.insisted.swap(false, SeqCst) { break } else { shared.check_stops(account_id, &e) } } }
            continue;
        }
        // Servers end long sessions as a matter of course; that is no reason to show an error.
        let routine = passes > 0 && started.elapsed() > Duration::from_secs(60);
        failures = if routine { 0 } else { failures + 1 };
        // One lost line is no trouble yet. If the next cannot be made, it is.
        let trouble = passes == 0 || failures >= 3;
        if trouble { let _ = shared.store.set_account_status(account_id, AccountStatus::Error, Some(&e.to_string())); }
        let pause = if trouble { pace.pause(failures) } else { Duration::from_secs(1).min(pace.retry) };
        // A check is answered by a new line, which comes next. That the old one was dead says nothing about the server.
        if trouble { shared.not_received(&account, &e, pause); if passes == 0 { shared.check_failed(account_id, &e); } }
        // Asked for while this try was already failing: the person waits for one that begins now.
        if wake.insisted.swap(false, SeqCst) { continue; }
        tokio::select! { _ = sleep(pause) => {} _ = wake.notify.notified() => {} _ = wake.afresh.notified() => failures = 0 }
    }
}

/// Keeps the account in step until something goes wrong. Also tells how often that worked before.
async fn stay(shared: &Arc<Shared>, account: Account, wake: &Wake) -> (Error, usize) {
    let mut passes = 0;
    match account.settings.protocol {
        Protocol::Pop => { let Err(e) = pop_sync::session(shared, &account, wake, &mut passes).await; return (e, passes) }
        Protocol::Jmap => { let Err(e) = jmap_sync::session(shared, &account, wake, &mut passes).await; return (e, passes) }
        Protocol::Imap => {}
    }
    let mut w = Worker { shared, store: &shared.store, account, wake, passes: 0, row: 0, changed: false, again: false, notice: None, missed: None, left: None, held: 0, sending: false, missing: HashMap::new(), next: None, pruned: None, categories: HashMap::new(), categorized: None, own: folders::Own::default(), junked: None, sought: false };
    let Err(e) = w.session().await;
    (e, w.passes)
}

struct Worker<'a> {
    shared: &'a Arc<Shared>,
    store: &'a Store,
    account: Account,
    wake: &'a Wake,
    passes: usize,
    /// How many of them in a row asked for another.
    row: usize,
    changed: bool,
    /// Something is known to be left over, so do not rest yet.
    again: bool,
    /// Changes the server would not take.
    notice: Option<String>,
    /// A folder that could not be read this time, in words.
    missed: Option<String>,
    /// The same of one that is left alone for now, because it costs the line.
    left: Option<String>,
    /// How often in a row the line dropped while changes were sent, as known when this pass began.
    held: u32,
    /// Changes are being sent.
    sending: bool,
    /// Changed messages that no folder has, since when.
    missing: HashMap<i64, Instant>,
    /// When they are looked for again.
    next: Option<Instant>,
    pruned: Option<Instant>,
    /// Gmail's verdict per message, as last written to the store.
    categories: HashMap<i64, Category>,
    categorized: Option<Instant>,
    /// The user's folders.
    own: folders::Own,
    /// When the junk folder was last read, and whether this server was asked for one.
    junked: Option<Instant>,
    sought: bool,
}

impl Worker<'_> {
    /// Returns only when the connection is lost.
    async fn session(&mut self) -> Result<std::convert::Infallible> {
        let mut imap = self.shared.imap(&self.account).await?;
        self.store.look_anew(self.account.id)?;
        loop {
            self.again = false;
            self.shared.check_begins(self.account.id);
            // An app that is closed meanwhile never gets to the note, so that does not count either.
            let (done, stood) = aside(self.pass(&mut imap)).await;
            self.note(&imap, !stood)?;
            done?;
            self.passes += 1;
            self.wake.served();
            let notice = self.notice.clone().or_else(|| self.shared.cannot_send(self.account.id)).or_else(|| self.left.clone());
            self.store.set_account_status(self.account.id, AccountStatus::Ok, notice.as_deref())?;
            self.shared.received(self.account.id);
            if self.again { self.row += 1; continue; }
            self.row = 0;
            self.shared.check_done(self.account.id, self.missed.take().or_else(|| self.notice.clone()));
            imap.idle(&self.wake.notify, self.shared.services.pace.poll).await?;
        }
    }

    fn show(&mut self) { if std::mem::take(&mut self.changed) { self.store.emit(Event::Changed); } }

    async fn pass(&mut self, imap: &mut Imap) -> Result<()> {
        let folders = self.folders(imap).await?;
        let of = |r| folders.iter().find(|f| f.role == r).cloned().ok_or_else(|| Error::Server(t!("a mail folder is missing").into()));
        // Archive last: on Gmail it is All Mail, which repeats the other two.
        let order = [of(Role::Inbox)?, of(Role::Sent)?, of(Role::Archive)?];
        if order.iter().any(|f| f.last_uid.is_none()) { self.store.set_account_status(self.account.id, AccountStatus::Syncing, None)?; }
        self.held = self.store.setting(&held_key(self.account.id))?.unwrap_or(0);
        self.arrange(imap, &folders).await?;
        // What the server says about one folder must not keep the others from being read. It is told in the end.
        let mut trouble = None;
        // If the line dropped the last time changes were sent, new mail comes first. If it does so each time, all else does.
        // A move that was cut off is finished before that, as long as the numbers it was noted with hold. That ends by itself.
        if self.held == 0 { self.send(imap, &folders, &mut trouble).await?; } else { match self.finish_moves(imap, &folders).await { Err(Error::Server(e)) if !imap.lost => trouble = Some(e), r => r? } }
        let mut inbox = None;
        for f in &order {
            match self.pull(imap, f, &folders).await {
                Ok(seen) => if f.role == Role::Inbox { inbox = Some(seen); },
                Err(Error::Server(e)) if !imap.lost => { log::warn!("account {}: the folder with the role {} could not be read: {e}", self.account.id, f.role.as_str()); trouble.get_or_insert(e); }
                Err(e) => return Err(e),
            }
            if f.role == Role::Inbox && (1..DROPS).contains(&self.held) { self.show(); self.send(imap, &folders, &mut trouble).await?; }
        }
        self.show();
        match self.look_for(imap, &folders).await { Err(Error::Server(e)) if !imap.lost => { trouble.get_or_insert(e); } r => r? }
        self.junk(imap, &folders).await?;
        self.sweep(imap, &folders).await?;
        if self.held >= DROPS { self.show(); self.send(imap, &folders, &mut trouble).await?; }
        if self.pruned.is_none_or(|t| t.elapsed() > Duration::from_secs(3600)) {
            self.store.prune()?;
            // Those with something still missing are looked at once more, to give it up in the end.
            self.own.doubt(self.store)?;
            self.pruned = Some(Instant::now());
        }
        self.show();
        if let Some(e) = trouble { return Err(Error::Server(e)); }
        // Rest in the inbox. Whatever arrived while the other folders were read is picked up at once.
        if Some(imap.select(&order[0].path).await?) != inbox { self.again |= self.may_repeat(); }
        Ok(())
    }

    async fn send(&mut self, imap: &mut Imap, folders: &[Folder], trouble: &mut Option<String>) -> Result<()> {
        match self.push(imap, folders).await { Err(Error::Server(e)) if !imap.lost => { log::warn!("account {}: changes could not be sent: {e}", self.account.id); trouble.get_or_insert(e); Ok(()) } r => r }
    }

    /// A server whose numbers never hold still must not keep us running in circles.
    fn may_repeat(&mut self) -> bool { self.row % 5 != 4 }

    /// The four folders, found or created once, and the junk folder if there is one.
    async fn folders(&mut self, imap: &mut Imap) -> Result<Vec<Folder>> {
        let known = self.store.folders(self.account.id)?;
        let spam = known.iter().any(|f| f.role == Role::Spam);
        if Role::NEEDED.iter().all(|r| known.iter().any(|f| f.role == *r)) && (spam || self.sought) { return Ok(known); }
        let list = imap.list().await?;
        let mut taken: Vec<String> = known.iter().map(|f| f.path.clone()).collect();
        for role in [Role::Inbox, Role::Sent, Role::Trash, Role::Archive] {
            if known.iter().any(|f| f.role == role) { continue; }
            let path = match find_folder(&list, role, &taken) {
                Some(p) => p,
                None => {
                    let path = new_folder_path(&list, role);
                    let made = imap.run(Cmd::new("CREATE ").string(&path)).await?;
                    if made.code("ALREADYEXISTS").is_none() { made.expect("Could not create a folder")?; }
                    imap.run(Cmd::new("SUBSCRIBE ").string(&path)).await?;
                    path
                }
            };
            self.store.add_folder(self.account.id, &path, role)?;
            taken.push(path);
        }
        self.sought = true;
        if let Some(path) = find_folder(&list, Role::Spam, &taken).filter(|_| !spam) { self.store.add_folder(self.account.id, &path, Role::Spam)?; }
        Ok(self.store.folders(self.account.id)?)
    }

    // ----------------------------------------------------------------- push

    /// Make the server match every message changed here. What it says about one folder does not hold up the rest, and is told in the end.
    async fn push(&mut self, imap: &mut Imap, folders: &[Folder]) -> Result<()> {
        self.wake.local.store(false, SeqCst);
        let (key, any) = (held_key(self.account.id), !self.store.dirty(self.account.id)?.is_empty() || !self.store.folder_changes(self.account.id)?.is_empty() || self.store.copying(self.account.id) != Copying::default());
        self.sending = any;
        let r = self.push_all(imap, folders).await;
        // Otherwise the line is gone, see `note`.
        if r.is_ok() || matches!(r, Err(Error::Server(_))) && !imap.lost { self.sending = false; if any || self.held > 0 { self.store.set_setting(&key, &0u32)?; } }
        r
    }
    async fn push_all(&mut self, imap: &mut Imap, folders: &[Folder]) -> Result<()> {
        self.notice = None;
        // First, so that a message can go into a folder made a moment ago.
        self.push_folders(imap, false).await?;
        let mut trouble = None;
        self.push_mail(imap, folders, &mut trouble).await?;
        self.push_folders(imap, true).await?;
        trouble.map_or(Ok(()), |e| Err(Error::Server(e)))
    }
    async fn push_mail(&mut self, imap: &mut Imap, folders: &[Folder], trouble: &mut Option<String>) -> Result<()> {
        self.finish_moves(imap, folders).await?;
        // Messages in the same place that want the same thing go in one command.
        let mut groups: BTreeMap<_, Vec<Placed>> = BTreeMap::new();
        let (gone, dirty): (Vec<_>, Vec<_>) = self.store.dirty(self.account.id)?.into_iter().partition(|m| m.role == Role::Gone);
        let mut folders = folders.to_vec();
        if dirty.iter().any(|m| m.role == Role::Spam) && !folders.iter().any(|f| f.role == Role::Spam) { folders.extend(self.make_junk(imap).await?); }
        let folders = &folders[..];
        for mut m in dirty {
            // What has lost its place is looked for later, see `look_for`.
            let Some((folder, uid)) = m.folder_id.zip(m.uid) else { continue };
            self.missing.remove(&m.id);
            // Bridge does not list this folder or label just now. The change waits for it.
            if self.own.bridge() && m.filed.iter().any(|f| self.own.get(f.0).is_none() && (f.1 != 0 || !self.own.tags.contains(&f.0))) { continue; }
            // Labels that were given or taken, and the folder it goes to. One that is nowhere but under a label stays there.
            let into = if m.role == Role::Folder { m.filed.iter().map(|f| f.0).find(|f| !self.own.tags.contains(f)).or(self.own.tags.contains(&folder).then_some(folder)) } else { None };
            // It was only under a label, and taken from there by something that was undone. The label is given again, and the mail itself goes to the archive.
            if m.role == Role::Folder && into.is_none() && m.filed.iter().any(|f| f.1 >= 0) && self.store.into_archive(m.id, m.version)? { m.role = Role::Archive; }
            let labels: Vec<(i64, i64)> = m.filed.iter().filter(|f| f.1 != 0 && Some(f.0) != into).copied().collect();
            groups.entry((folder, m.role.as_str(), m.seen, m.flagged, into, labels)).or_default().push((uid, m));
        }
        for ((folder, _, seen, flagged, into, labels), all) in groups {
            let role = all[0].1.role;
            let from = folders.iter().find(|f| f.id == folder).or(self.own.get(folder)).cloned();
            let to = if role == Role::Folder { into.and_then(|f| self.own.get(f)).cloned() } else { folders.iter().find(|f| f.role == role).cloned() };
            let Some(from) = from else { self.own.look_again(); continue };
            if to.is_none() && role == Role::Spam { self.put_back(if imap.has("X-GM-EXT-1") { ugot_core::lang::tr(bins::HIDDEN_SPAM) } else { t!("it has no junk folder") }, &from, &all)?; continue; }
            let Some(to) = to else { self.put_back(t!("the folder is gone"), &from, &all)?; continue };
            for batch in all.chunks(200) {
                match self.push_batch(imap, &from, &to, (seen, flagged), &labels, batch).await { Err(Error::Server(e)) if !imap.lost => { trouble.get_or_insert(e); self.finish_moves(imap, folders).await?; } r => r? }
            }
        }
        self.erase_all(imap, folders, gone).await
    }
    /// Looks for changed mail that has no place, as when another app moved it: once for all of it, and only after new mail was read. A folder that cannot be asked
    /// may have it, so the change waits, longer each time. In the end it is dropped, and the person is told.
    async fn look_for(&mut self, imap: &mut Imap, folders: &[Folder]) -> Result<()> {
        let waits: Vec<DirtyMessage> = self.store.dirty(self.account.id)?.into_iter().filter(|m| m.role != Role::Gone && (m.uid.is_none() || m.folder_id.is_none())).collect();
        let key = format!("looked_for:{}", self.account.id);
        // How often in vain, and since when, by message.
        let before: BTreeMap<i64, (u32, i64)> = self.store.setting(&key)?.unwrap_or_default();
        if waits.is_empty() { self.next = None; if !before.is_empty() { self.store.set_setting(&key, &BTreeMap::<i64, (u32, i64)>::new())?; } return Ok(()); }
        if self.next.is_some_and(|t| Instant::now() < t) && waits.iter().all(|m| self.missing.contains_key(&m.id)) { return Ok(()); }
        let grace = self.shared.services.pace.grace;
        // Before it is given up, every folder is asked. Another app may have made one just now and filed it there, or in one that was read while it still had its old
        // place here.
        let last = waits.iter().any(|m| self.missing.get(&m.id).is_some_and(|t| t.elapsed() > grace));
        let (mut order, mut why) = (folders.to_vec(), None);
        if !self.own.labels {
            if last {
                self.learn(imap, folders).await?;
                let (there, unasked) = self.unlisted(imap, "").await?;
                // Nothing can be done to mail in there until it is listed again.
                why = unasked.or(there.first().map(|f| self.unread(f)));
            }
            order.extend(self.own.list.iter().filter(|f| waits.iter().any(|m| Some(f.id) == m.folder_id || m.role == Role::Folder && m.filed.iter().any(|x| x.0 == f.id)) || last).cloned());
        }
        // Where they were comes first, and labels last: what is under one is mostly in a folder as well.
        order.sort_by_key(|f| (self.own.tags.contains(&f.id), !waits.iter().any(|m| m.folder_id == Some(f.id)), match f.role { Role::Trash => 0, Role::Inbox => 1, Role::Sent => 2, Role::Archive => 3, Role::Spam => 4, Role::Folder | Role::Gone => 5 }));
        let (mut alone, mut together, mut trouble) = (vec![], vec![], None);
        for m in &waits { if mime::is_made_up(&m.message_id) || self.store.is_shared(self.account.id, &m.message_id)? { alone.push(m); } else { together.push(m); } }
        let mut hits: HashMap<i64, (i64, At)> = HashMap::new();
        for f in order {
            alone.retain(|m| !hits.contains_key(&m.id));
            together.retain(|m| !hits.contains_key(&m.id));
            if alone.is_empty() && together.is_empty() || why.is_some() && self.own.tags.contains(&f.id) { break; }
            let found = async {
                let mut found = vec![];
                let at = imap.everywhere(std::slice::from_ref(&f), &together.iter().map(|m| m.message_id.clone()).collect()).await?;
                for m in &together { if let Some(&(_, validity, uid)) = at.get(&m.message_id).and_then(|v| v.last()) { found.push((m.id, At { uid, validity })); } }
                // Where the id does not say which one it is, each is looked at.
                for m in &alone { if let Some(at) = locate(imap, self.store, &f, m.id, &m.message_id).await? { found.push((m.id, at)); } }
                Ok(found)
            }.await;
            match found {
                Err(Error::Server(e)) if !imap.lost => { why = Some(self.unread(&f)); if f.role == Role::Folder { self.own.look_again(); } else { trouble.get_or_insert(e); } }
                r => hits.extend(r?.into_iter().map(|(id, at)| (id, (f.id, at)))),
            }
        }
        let (any, mut tried, mut over) = (!hits.is_empty(), BTreeMap::new(), vec![]);
        for m in waits {
            if let Some((f, at)) = hits.remove(&m.id) {
                self.missing.remove(&m.id);
                if !self.store.found_shown(m.id, f, at.uid, at.validity)? { self.again |= self.may_repeat(); }
                continue;
            }
            // Counted only below, but not forgotten before that, as right after a start.
            if let Some(x) = before.get(&m.id) { tried.insert(m.id, *x); }
            // It may only not be there yet.
            if self.store.refilling(self.account.id, now_ms())? { self.missing.remove(&m.id); continue; }
            // With no known place, it came from a server this account no longer uses. There is nothing to change here, and it may be the only copy.
            if m.folder_id.is_none() { if self.own.unsettled() { self.again |= self.may_repeat(); } else { self.store.settle(m.id, m.version)?; } continue; }
            // Without an id it cannot be looked for, so it would wait for ever.
            if mime::is_made_up(&m.message_id) { if let Some(f) = folders.iter().chain(&self.own.list).find(|f| Some(f.id) == m.folder_id).cloned() { self.unsure(&f, [&(0, m)])?; } continue; }
            if self.own.unsettled() { self.again |= self.may_repeat(); continue; }
            // Was every folder asked only now, or already the last time?
            let due = self.overdue(&m);
            if why.is_none() { if due && last { self.given_up(&m)?; } continue; }
            tried.remove(&m.id);
            let (n, since) = before.get(&m.id).map_or((1, now_ms()), |x| (x.0 + 1, x.1));
            if n > TRIES && now_ms() - since > grace.as_millis() as i64 * 60 { over.push(m); } else { tried.insert(m.id, (n, since)); }
        }
        if tried != before { self.store.set_setting(&key, &tried)?; }
        self.next = Some(Instant::now() + grace * (1 << tried.values().map(|x| x.0 - 1).min().unwrap_or(0).min(TRIES)));
        if let Some(why) = why.filter(|_| !over.is_empty()) {
            let mut n = 0;
            for m in over {
                self.missing.remove(&m.id);
                if !self.store.put_back(m.id, m.version)? { continue; }
                n += 1;
                // Still looked for, but nothing waits for it any more.
                if !self.own.labels { self.store.set_adrift(m.id)?; }
            }
            if n > 0 { self.took_back(not_accepted(&why, n)); self.changed = true; }
        }
        if any && self.held < DROPS { self.push(imap, folders).await?; }
        trouble.map_or(Ok(()), |e| Err(Error::Server(e)))
    }
    /// Whether it has been looked for long enough, counted from the first time.
    fn overdue(&mut self, m: &DirtyMessage) -> bool { self.missing.entry(m.id).or_insert_with(Instant::now).elapsed() > self.shared.services.pace.grace }
    /// A changed message that is in no folder. It stays pending and is looked for again, because some servers find moved mail only
    /// after a while. Then it was deleted in another app before our change got there.
    fn given_up(&mut self, m: &DirtyMessage) -> Result<()> {
        if !self.overdue(m) { return Ok(()); }
        self.store.clear_dirty(m.id, m.version)?;
        self.store.removed_elsewhere(m.id)?;
        // Deleted for good only a moment ago, it still has to be looked for in every folder.
        if m.role == Role::Gone { self.store.purged(m.id)?; }
        self.changed = true;
        Ok(())
    }

    async fn push_batch(&mut self, imap: &mut Imap, from: &Folder, to: &Folder, (seen, flagged): (bool, bool), labels: &[(i64, i64)], batch: &[Placed]) -> Result<()> {
        let own = from.role == Role::Folder;
        let now = match imap.select(&from.path).await {
            // Renamed or deleted in another app. Its mail is looked for before the next try. If it is there and only never opens, the change does not wait for ever.
            Err(Error::Server(_)) if own && !imap.lost => {
                self.own.look_again();
                if self.barred(from, true)? { return self.put_back(&self.unread(from), from, batch); }
                self.again = self.may_repeat();
                return Ok(());
            }
            r => r?,
        };
        if own { self.barred(from, false)?; }
        if from.uid_validity.is_some_and(|v| v != now.validity) {
            // The folder was renumbered, so these numbers now mean other messages. Reading it again finds the right ones.
            self.again = self.may_repeat();
            return Ok(());
        }
        let mut batch: Vec<&Placed> = batch.iter().collect();
        // Nothing tells whether numbers in this folder still hold.
        if from.uid_validity.is_none() { batch = self.certain(imap, from, batch).await?; }
        if batch.is_empty() { return Ok(()); }
        let set = uid_set(&batch.iter().map(|(u, _)| *u).collect::<Vec<_>>());
        for (on, flag) in [(seen, "\\Seen"), (flagged, "\\Flagged")] {
            let r = imap.run(Cmd::new(format!("UID STORE {set} {}FLAGS.SILENT ({flag})", if on { '+' } else { '-' }))).await?;
            if !r.ok { self.refused(&r.text, batch.len()); return Ok(()); }
        }
        // With Proton a label is taken off by erasing what is under it, and that may be the only place. So this comes last.
        let off: Vec<Folder> = if self.own.labels { vec![] } else { labels.iter().filter(|l| l.1 < 0 && self.own.tags.contains(&l.0)).filter_map(|l| self.own.get(l.0)).cloned().collect() };
        let refused = if labels.is_empty() { None } else if self.own.labels { self.store_labels(imap, &set, labels).await? } else { self.tag(imap, &set, labels).await? };
        if let Some(why) = refused { return self.put_back(&why, from, batch.iter().copied()); }
        let there = if from.id == to.id { batch.iter().map(|(u, m)| (*u, m.clone())).collect() } else { self.carry(imap, from, to, batch).await? };
        if !off.is_empty() && !there.is_empty() { return self.take_off(imap, to, &off, there).await; }
        for (_, m) in there { self.store.clear_dirty(m.id, m.version)?; }
        Ok(())
    }

    /// Of messages in the open folder those that are certainly the chosen ones: by Message-ID, or without one by a number that still holds.
    async fn certain<'b>(&mut self, imap: &mut Imap, from: &Folder, batch: Vec<&'b Placed>) -> Result<Vec<&'b Placed>> {
        let set = uid_set(&batch.iter().map(|(u, _)| *u).collect::<Vec<_>>());
        let there: HashMap<u32, Option<String>> = imap.fetch(&set, "(UID ENVELOPE)").await?.0.iter().map(|i| (i.uid(), envelope_id(i))).collect();
        let (mut sure, mut unsure) = (vec![], vec![]);
        for p in batch {
            let (uid, m) = p;
            match (there.get(uid), mime::is_made_up(&m.message_id)) {
                (Some(Some(id)), _) if *id == m.message_id => sure.push(p),
                // Whatever its header says: it may be one whose own id was taken.
                (Some(_), true) if m.validity.is_some() && m.validity == imap.validity => sure.push(p),
                (_, false) => { self.store.set_position(m.id, from.id, None)?; self.again |= self.may_repeat(); }
                _ => unsure.push(p),
            }
        }
        self.unsure(from, unsure)?;
        Ok(sure)
    }
    /// There is no other way to find them, or more than one could be meant, so nothing is done to them, and the user is told.
    fn unsure<'b>(&mut self, from: &Folder, all: impl IntoIterator<Item = &'b Placed>) -> Result<()> {
        let all: Vec<&Placed> = all.into_iter().collect();
        for (_, m) in &all { self.store.set_position(m.id, from.id, None)?; }
        self.put_back(t!("it can no longer be told apart from other mail"), from, all)
    }

    /// Moves messages from the open folder to another, and returns those that arrived there, with their new numbers. They still wait to be confirmed.
    async fn carry(&mut self, imap: &mut Imap, from: &Folder, to: &Folder, batch: Vec<&Placed>) -> Result<Vec<Placed>> {
        // Moved out of a label it would lose that.
        let tag = self.own.tags.contains(&from.id);
        let mut arrived = vec![];
        if !tag && !imap.has("MOVE") && !imap.has("UIDPLUS") {
            if to.role == Role::Folder { self.put_back("this server has no safe way to move them", from, batch)?; } else { self.refused("this server has no safe way to move them", batch.len()); }
            return Ok(arrived);
        }
        let copies = tag || !imap.has("MOVE");
        let (r, there) = if copies {
            let done = imap.copy_over(self.store, from, to, &batch, tag).await?;
            if !tag { self.store.set_copying(from.account_id, &Default::default())?; }
            // Not again and again, or each time leaves one more copy. Of the one that is left the person has to know: deleted for good later, that one stays (seed 20071073).
            if let Some(why) = done.stuck { let left = batch.iter().filter(|(u, _)| done.there.contains_key(u)).count(); self.put_back(&why, from, batch)?; self.look_in(to, left)?; return Ok(arrived); }
            (done.reply, done.there)
        } else {
            let set = uid_set(&batch.iter().map(|(u, _)| *u).collect::<Vec<_>>());
            self.store.set_copying(from.account_id, &Copying { from: from.id, to: to.id, tries: self.store.copying(from.account_id).tries, all: batch.iter().map(|(u, m)| (m.id, *u, None)).collect(), ..Default::default() })?;
            let r = imap.run(Cmd::new(format!("UID MOVE {set} ")).string(&to.path)).await?;
            let (map, under) = (copied_uids(&r).unwrap_or_default(), copied_under(&r));
            self.store.set_copying(from.account_id, &Default::default())?;
            (r, map.into_iter().map(|(old, new)| (old, (new, under, true))).collect())
        };
        if !r.ok {
            if to.role == Role::Folder { self.own.look_again(); self.put_back(&r.text, from, batch)?; return Ok(arrived); }
            if r.code("TRYCREATE").is_some() { imap.run(Cmd::new("CREATE ").string(&to.path)).await?; }
            self.refused(&r.text, batch.len());
            return Ok(arrived);
        }
        for p in batch {
            let (uid, m) = p;
            if let Some((new, validity, named)) = there.get(uid).copied() {
                if named { self.store.set_place(m.id, to.id, Some(new), validity)?; } else { self.found(m.id, to, new, validity)?; }
                arrived.push((new, DirtyMessage { validity, traced: m.traced || !named, folder_id: Some(to.id), uid: Some(new), ..m.clone() }));
                continue;
            }
            // Where the copy is nobody can tell. The original is still where it was.
            if copies { self.store.put_back(m.id, m.version)?; self.look_in(to, 1)?; continue; }
            // With UIDPLUS, silence means that nothing was there to move, so another app was faster: find out where it is now, then try again.
            if imap.has("UIDPLUS") && !mime::is_made_up(&m.message_id) { self.store.set_position(m.id, from.id, None)?; self.again = self.may_repeat(); continue; }
            match locate(imap, self.store, to, m.id, &m.message_id).await? {
                Some(at) => { self.found(m.id, to, at.uid, at.validity)?; arrived.push((at.uid, DirtyMessage { validity: at.validity, traced: true, folder_id: Some(to.id), uid: Some(at.uid), ..m.clone() })); }
                None => { self.store.set_position(m.id, to.id, None)?; self.store.clear_dirty(m.id, m.version)?; }
            }
        }
        Ok(arrived)
    }

    /// The line dropped, or Ugot was closed, while messages were moved. What the server had said by then is finished. Of the rest nobody can tell
    /// whether something in the other folder came from here, so that is left alone, and the person is told to look. They are moved once more, but
    /// not again and again, because each time may leave a copy, and mail cannot be received before this is over.
    async fn finish_moves(&mut self, imap: &mut Imap, folders: &[Folder]) -> Result<()> {
        let mut c = self.store.copying(self.account.id);
        if c == Copying::default() { return Ok(()); }
        let of = |id| folders.iter().chain(&self.own.list).find(|f| f.id == id).cloned();
        let all: Vec<Placed> = self.store.dirty(self.account.id)?.into_iter().filter(|m| m.folder_id == Some(c.from)).filter_map(|m| Some((m.uid?, m))).filter(|(u, m)| c.all.iter().any(|x| (x.0, x.1) == (m.id, *u))).collect();
        let (Some(from), Some(to), false) = (of(c.from), of(c.to), all.is_empty()) else { return Ok(self.store.set_copying(self.account.id, &Default::default())?) };
        let all: Vec<&Placed> = all.iter().collect();
        c.tries += 1;
        self.store.set_copying(self.account.id, &c)?;
        let (mut look, mut stop) = (vec![], c.tries > 2);
        if !stop {
            match self.finish(imap, &from, &to, &all, &c).await {
                Err(Error::Server(e)) if !imap.lost => { log::warn!("account {}: a move could not be finished: {e}", self.account.id); stop = true; }
                r => look = r?,
            }
        }
        if stop {
            if c.next.is_some() && c.tries < 4 { imap.unmark(&from, &all).await?; }
            look = all;
        }
        let n = look.len();
        // The second time as well: then it stays where it is.
        if stop || c.tries > 1 { for (_, m) in look { self.store.put_back(m.id, m.version)?; } }
        self.look_in(&to, n)?;
        // How often it was tried counts until they have arrived.
        Ok(self.store.set_copying(self.account.id, &if stop { Copying::default() } else { Copying { tries: c.tries, ..Default::default() } })?)
    }
    /// What a folder is called here.
    fn name(&self, f: &Folder) -> Result<String> { Ok(match f.role.name() { Some(n) => n.into(), None => self.store.user_folders()?.into_iter().find(|x| x.id == f.id).map_or(f.path.clone(), |x| x.name) }) }
    fn look_in(&mut self, to: &Folder, n: usize) -> Result<()> {
        if n > 0 {
            let name = self.name(to)?;
            self.took_back(n!(n, "It is not certain whether {n} message was moved. Please look in “{name}”: it may be there twice, or only there", "It is not certain whether {n} messages were moved. Please look in “{name}”: they may be there twice, or only there"));
            self.changed = true;
        }
        Ok(())
    }
    fn found(&self, id: i64, to: &Folder, uid: u32, validity: Option<u32>) -> Result<()> {
        if !self.store.found_shown(id, to.id, uid, validity)? { self.store.set_position(id, to.id, None)?; }
        Ok(())
    }
    /// Returns those that may have left something in the other folder.
    async fn finish<'b>(&mut self, imap: &mut Imap, from: &Folder, to: &Folder, all: &[&'b Placed], c: &Copying) -> Result<Vec<&'b Placed>> {
        let r = imap.resume(self.store, from, to, all, c).await?;
        let (done, rest): (Vec<_>, Vec<_>) = all.iter().copied().zip(r.there).partition(|(p, _)| r.done.contains_key(&p.0));
        if let Some(why) = r.stuck { let left = done.len(); self.put_back(&why, from, done.into_iter().map(|x| x.0))?; self.look_in(to, left)?; } else { for ((u, m), _) in done { self.store.set_place(m.id, to.id, Some(r.done[u]), Some(c.validity))?; } }
        // Moved by the server they are either gone from there or were never touched.
        let rest: Vec<(&Placed, There)> = rest.into_iter().filter(|(_, t)| c.next.is_some() || *t == There::Nothing).collect();
        if rest.is_empty() { return Ok(vec![]); }
        let found = imap.everywhere(std::slice::from_ref(to), &rest.iter().map(|(p, _)| p.1.message_id.clone()).collect()).await?;
        imap.enter(&to.path).await?;
        let next = c.next.filter(|_| imap.validity == Some(c.validity)).unwrap_or(1);
        let other = rest.iter().any(|(p, _)| mime::is_made_up(&p.1.message_id)) && imap.search(Cmd::new(format!("UID {next}:*"))).await?.iter().any(|u| *u >= next);
        let mut look = vec![];
        for (p, t) in rest {
            let m = &p.1;
            let new: Vec<_> = found.get(&m.message_id).into_iter().flatten().filter(|x| x.2 >= next).collect();
            if new.is_empty() && !(other && mime::is_made_up(&m.message_id)) { continue; }
            let wants = |f: &Folder| m.role == f.role && (f.role != Role::Folder || m.filed.iter().any(|x| x.0 == f.id && x.1 >= 0));
            // It went, and it is wanted where one with its id is now. Nothing has to be moved for that, least of all another one with its id.
            if let (There::Nothing, true, [.., (_, validity, uid)]) = (t, wants(to), &new[..]) {
                // Deleted for good meanwhile: another app may have saved the chosen one, so every folder is asked first, see `find_again`.
                self.found(m.id, to, *uid, *validity)?;
                continue;
            }
            // From one bin to the other, deleted for good meanwhile, and without an id to search for: it would pass for erased. From elsewhere `find_again` tells.
            let lost = new.is_empty() && bins::is_bin(from.role) && !(from.role == Role::Spam && self.own.bridge()) && self.store.message(m.id)?.is_some_and(|m| m.role == Role::Gone);
            if t != There::Nothing || wants(from) || lost { look.push(p); }
        }
        Ok(look)
    }

    /// Takes labels off messages, once each was seen where it is. If the line drops before that, the messages still wait and this is done over.
    async fn take_off(&mut self, imap: &mut Imap, at: &Folder, off: &[Folder], all: Vec<Placed>) -> Result<()> {
        imap.select(&at.path).await?;
        let all = self.certain(imap, at, all.iter().collect()).await?;
        if all.is_empty() { return Ok(()); }
        let there = imap.recognise(self.store, at, &all).await?;
        if there.iter().any(|t| *t != There::Same) { return self.put_back(t!("it can no longer be told apart from other mail"), at, all); }
        let kept = imap.kept(self.store, at, &all).await?;
        for f in off { if let Some(why) = self.untag(imap, f, &kept).await? { return self.put_back(&why, at, all); } }
        for (_, m) in all { self.store.clear_dirty(m.id, m.version)?; }
        Ok(())
    }

    fn refused(&mut self, why: &str, n: usize) {
        self.notice = Some(not_accepted(why, n));
    }

    /// The server will not file these, so they go back to where they are. Whatever else changed, it has.
    fn put_back<'b>(&mut self, why: &str, from: &Folder, all: impl IntoIterator<Item = &'b Placed>) -> Result<()> {
        let mut n = 0;
        for (_, m) in all { n += usize::from(self.store.put_back(m.id, m.version)?); }
        log::info!("account {}: {n} put back into a folder with the role {}", self.account.id, from.role.as_str());
        if n > 0 { self.took_back(not_accepted(&crate::one_line(why, 200), n)); self.changed = true; }
        Ok(())
    }

    // ----------------------------------------------------------------- pull

    async fn pull(&mut self, imap: &mut Imap, folder: &Folder, folders: &[Folder]) -> Result<crate::imap::Selected> {
        self.shared.check_at(self.account.id, folder.role, "");
        let mut selected = match imap.select(&folder.path).await {
            // Deleted in another app: make it again. Its new UIDVALIDITY starts it afresh.
            Err(Error::Server(_)) if folder.role != Role::Inbox => { imap.run(Cmd::new("CREATE ").string(&folder.path)).await?; imap.select(&folder.path).await? }
            r => r?,
        };
        // Mail that is here already has to be found again, also when that was interrupted.
        let mut reread = folder.uid_validity.is_some() && folder.last_uid.is_none();
        let fresh = folder.uid_validity.is_none();
        let mut last = folder.last_uid;
        if folder.uid_validity != Some(selected.validity) {
            reread = folder.uid_validity.is_some();
            self.store.reset_folder(folder.id, selected.validity)?;
            last = None;
        }
        let first = last.is_none();
        let lost = self.store.lost(folder.id, now_ms())?;
        let window = now_ms() - i64::from(self.shared.config.sync_days) * 86_400_000;
        let have = self.store.known_uids(folder.id)?;
        let mut uids = match last {
            None => {
                // Mail kept from before a change of servers, or of numbers, has to find its place again.
                let old = [self.store.oldest_unplaced(self.account.id)?, self.store.oldest_lost(folder.id)?].into_iter().flatten().map(|d| d - 86_400_000).min();
                imap.search(Cmd::new(format!("SINCE {}", imap_date(old.map_or(window, |d| d.min(window)))))).await?
            }
            // Always asked, never derived from UIDNEXT, which goes stale while a folder stays selected.
            Some(n) => imap.after(&folder.path, &mut selected, n).await?,
        };
        uids.retain(|u| last.is_none_or(|l| *u > l) && *u != 0);
        let top = if first { selected.next.map_or(0, |n| n.saturating_sub(1)) } else { 0 };
        let newest = uids.last().copied().unwrap_or(0).max(top).max(last.unwrap_or(0));
        uids.retain(|u| !have.contains(u));
        // Newest first, so a first sync is useful within seconds.
        uids.reverse();
        if reread || lost != Lost::None { uids = self.refind(imap, folder, uids).await?; }
        // Where a folder fills bit by bit, that is not only new mail but all there ever was.
        // What is known here is shown wherever it goes, and so is old mail that somebody moves here later on.
        let old = reread || !first && (self.store.renumbered(folder.id)? || self.own.bridge() && self.store.young(folder.id, now_ms())?);
        if old && !uids.is_empty() && self.store.oldest_unplaced(self.account.id)?.is_none() {
            let late: std::collections::HashSet<u32> = imap.search(Cmd::new(format!("SINCE {}", imap_date(window)))).await?.into_iter().collect();
            let gone: Vec<u32> = uids.iter().copied().filter(|u| !late.contains(u)).collect();
            let mut known = std::collections::HashSet::new();
            for chunk in gone.chunks(500) { for i in imap.fetch(&uid_set(chunk), "(UID ENVELOPE)").await?.0 { if let Some(id) = envelope_id(&i) { if self.store.find_message(self.account.id, &id)?.is_some() { known.insert(i.uid()); } } } }
            uids.retain(|u| late.contains(u) || known.contains(u));
        }
        if folder.role == Role::Archive && !uids.is_empty() { uids = self.unknown(imap, &uids).await?; }
        // Before anything is announced, so a promotion never causes a notification.
        let categories = if folder.role == Role::Inbox && !uids.is_empty() { gmail_categories(imap, &uids).await? } else { HashMap::new() };

        if first { self.shared.fetching(self.account.id, 0, uids.len()); }
        for (n, batch) in uids.chunks(BATCH).enumerate() {
            if first && n > 0 { self.shared.fetching(self.account.id, n * BATCH, uids.len()); }
            self.download(imap, folder, batch, &categories, !fresh).await?;
            self.show();
            if self.wake.local.load(SeqCst) && self.held < DROPS {
                self.push(imap, folders).await?;
                if imap.select(&folder.path).await?.validity != selected.validity { return Err(Error::Server(t!("a folder changed while it was read").into())); }
            }
        }
        if last != Some(newest) { self.store.set_folder_progress(folder.id, newest)?; }
        self.follow(imap, folder, folders, selected.exists).await?;
        self.store.looked(folder.id, now_ms())?;
        if self.store.lost(folder.id, now_ms())? == Lost::Over { self.store.drop_unplaced(folder.id)?; self.store.give_up(folder.id)?; self.changed = true; }
        Ok(selected)
    }

    /// Of a folder that was renumbered: gives the messages that are here their new numbers, and returns the others.
    async fn refind(&mut self, imap: &mut Imap, folder: &Folder, mut uids: Vec<u32>) -> Result<Vec<u32>> {
        let mut here = std::collections::HashSet::new();
        for chunk in uids.chunks(500) {
            for i in imap.fetch(&uid_set(chunk), "(UID FLAGS ENVELOPE)").await?.0 {
                let Some(id) = envelope_id(&i).filter(|_| !i.flag("\\Draft")) else { continue };
                if self.store.is_shared(self.account.id, &id)? { continue; }
                if self.store.adopt(self.account.id, &id, folder, i.uid(), i.flag("\\Seen"), i.flag("\\Flagged"))? == Adopted::Here { here.insert(i.uid()); }
            }
            self.changed |= !here.is_empty();
        }
        uids.retain(|u| !here.contains(u));
        Ok(uids)
    }

    /// All Mail repeats what the inbox and Sent already gave; do not download it twice.
    async fn unknown(&mut self, imap: &mut Imap, uids: &[u32]) -> Result<Vec<u32>> {
        let mut keep = vec![];
        for chunk in uids.chunks(500) {
            for i in imap.fetch(&uid_set(chunk), "(UID FLAGS ENVELOPE)").await?.0 {
                if i.flag("\\Draft") { continue; }
                match envelope_id(&i) {
                    Some(id) if self.store.has_message(self.account.id, &id)? && !self.store.is_shared(self.account.id, &id)? => {}
                    _ => keep.push(i.uid()),
                }
            }
        }
        keep.sort_unstable_by(|a, b| b.cmp(a));
        keep.dedup();
        Ok(keep)
    }

    async fn download(&mut self, imap: &mut Imap, folder: &Folder, uids: &[u32], categories: &HashMap<u32, Category>, announce: bool) -> Result<()> {
        let slim = format!("UID FLAGS INTERNALDATE BODY.PEEK[]<0.{MAX_SOURCE}>");
        let full = format!("({slim} BODYSTRUCTURE)");
        let (mut got, skipped) = match imap.fetch(&uid_set(uids), &full).await {
            // Some servers refuse a whole batch over one damaged message.
            Err(Error::Server(_)) => (vec![], uids.len()),
            r => r?,
        };
        if skipped > 0 {
            let have: Vec<u32> = got.iter().map(Item::uid).collect();
            'message: for u in uids.iter().filter(|u| !have.contains(u)) {
                // The description of its parts may be what is wrong, and mail without attachments beats none.
                for items in [&full, &format!("({slim})")] {
                    match imap.fetch(&u.to_string(), items).await {
                        Ok((v, _)) if v.iter().any(|i| i.uid() == *u) => { got.extend(v); continue 'message; }
                        Ok(_) | Err(Error::Server(_)) => {}
                        Err(e) => return Err(e),
                    }
                }
                log::warn!("account {}: the server cannot deliver message {u}", self.account.id);
            }
        }
        got.sort_by_key(Item::uid);
        self.shared.check_moves(self.account.id);
        let place = mime::Place { account_id: self.account.id, folder_id: folder.id, role: folder.role };
        let known_to = self.store.known_to(folder.id)?;
        for mut item in got {
            if !uids.contains(&item.uid()) { continue; }
            let Some((mut m, own)) = mime::read_named(&place, &mut item) else { continue };
            if self.is_taken(&m)? { mime::rename(&mut m, own); } else if self.is_double(imap, folder, &m).await? { continue; }
            // Old mail can turn up late: when a server fills its folders bit by bit, or when somebody puts it back.
            let news = announce && mime::received(&item).is_none_or(|t| t >= known_to);
            m.category = categories.get(&m.uid).copied();
            let new = self.store.ingest(&m)?;
            self.changed = true;
            let Some(id) = new else { continue };
            if let Some(c) = m.category { self.categories.insert(id, c); }
            if news && folder.role == Role::Inbox { self.store.announce(id)?; self.shared.check_brings(self.account.id); }
        }
        Ok(())
    }

    /// Whether another mail has the id of this one. Both are shown then, and the first keeps its place, or it would open the files of the second.
    fn is_taken(&self, m: &ugot_core::IncomingMessage) -> Result<bool> {
        let Some((id, role)) = self.store.find_message(self.account.id, &m.message_id)? else { return Ok(false) };
        // Of one that has no place yet, such as what was sent from here, this may be the copy on the server, and servers change things in it.
        if role != Role::Gone && self.store.location(id)?.is_none() && !self.store.is_shared(self.account.id, &m.message_id)? { return Ok(false); }
        mime::is_taken(self.store, m)
    }
    /// A second copy in the same folder of a mail with files. While the first is there it stays the one that Ugot opens them from.
    async fn is_double(&self, imap: &mut Imap, folder: &Folder, m: &ugot_core::IncomingMessage) -> Result<bool> {
        if m.attachments.is_empty() { return Ok(false); }
        let Some((id, _)) = self.store.find_message(self.account.id, &m.message_id)? else { return Ok(false) };
        let Some(uid) = self.store.location(id)?.filter(|(path, uid)| *path == folder.path && *uid != m.uid).map(|p| p.1) else { return Ok(false) };
        Ok(imap.search(Cmd::new(format!("UID {uid}"))).await?.contains(&uid))
    }

    /// Changes made in other mail apps: flags, and messages that left this folder.
    async fn follow(&mut self, imap: &mut Imap, folder: &Folder, folders: &[Folder], exists: Option<u32>) -> Result<()> {
        let mine = self.store.placed(folder.id)?;
        let Some(low) = mine.iter().map(|m| m.uid).min() else { return Ok(()) };
        let (items, skipped) = match imap.fetch(&format!("{low}:*"), if self.own.labels { "(UID FLAGS X-GM-LABELS)" } else { "(UID FLAGS)" }).await {
            // Refused because there is nothing, which SELECT has just counted.
            Err(Error::Server(_)) if exists == Some(0) => (vec![], 0),
            r => r?,
        };
        // Bridge answers nothing when only older mail is left, where others name the last message. So that one is asked for, and has to be older.
        let none = items.is_empty() && (exists == Some(0) || { let (last, lost) = imap.fetch("*", "(UID)").await?; lost == 0 && !last.is_empty() && last.iter().all(|i| i.uid() < low) });
        // An answer with holes must not look like deleted mail.
        if skipped > 0 || items.is_empty() && !none { return Err(Error::Server(t!("the folder could not be read completely").into())); }
        let flags: HashMap<u32, (bool, bool)> = items.iter().filter(|i| i.get("FLAGS").is_some()).map(|i| (i.uid(), (i.flag("\\Seen"), i.flag("\\Flagged")))).collect();
        let (mut gone, mut here) = (vec![], vec![]);
        for m in mine {
            let Some(&(seen, flagged)) = flags.get(&m.uid) else { gone.push(m); continue };
            if (seen, flagged) != (m.seen, m.flagged) { self.store.set_server_flags(m.id, seen, flagged)?; self.changed = true; }
            here.push(m);
        }
        // Some answers are short without a sign of it. What is said to be gone is asked for once more, by number, and stays as it is while the server still has it.
        let mut listed = std::collections::HashSet::new();
        for chunk in gone.chunks(500) {
            let uids: Vec<u32> = chunk.iter().map(|m| m.uid).collect();
            listed.extend(imap.search(Cmd::new(format!("UID {}", uid_set(&uids)))).await?);
        }
        gone.retain(|m| !listed.contains(&m.uid));
        if self.own.labels { self.follow_labels(folder, &items, &here)?; }
        if folder.role == Role::Inbox && self.categorized.is_none_or(|t| t.elapsed() > RECHECK) {
            let now = gmail_categories(imap, &here.iter().map(|m| m.uid).collect::<Vec<_>>()).await?;
            for m in &here {
                let Some(&c) = now.get(&m.uid) else { continue };
                if self.categories.insert(m.id, c) != Some(c) { self.store.set_server_category(self.account.id, &m.message_id, c)?; self.changed = true; }
            }
            self.categorized = Some(Instant::now());
        }
        // Binned or archived if it can be found there, otherwise deleted.
        for m in gone {
            let mut home = None;
            for role in [Role::Trash, Role::Spam, Role::Archive] {
                let Some(f) = folders.iter().find(|f| f.role == role && f.id != folder.id) else { continue };
                if let Some(at) = locate(imap, self.store, f, m.id, &m.message_id).await? { home = Some((at.of(f), at.uid)); break; }
            }
            match home {
                Some((f, uid)) => self.store.moved_elsewhere(m.id, &f, uid)?,
                // It may be in a folder of the user, see `hunt`.
                None if !self.own.labels && (!self.own.list.is_empty() || self.store.refilling(self.account.id, now_ms())?) => self.store.set_adrift(m.id)?,
                // Another one like it may be in this folder, under a number that was passed over because the id was known.
                None => match locate(imap, self.store, folder, m.id, &m.message_id).await? {
                    Some(at) => self.store.moved_elsewhere(m.id, &at.of(folder), at.uid)?,
                    None => self.store.removed_elsewhere(m.id)?,
                },
            }
            self.changed = true;
        }
        Ok(())
    }
}

pub fn not_accepted(why: &str, n: usize) -> String { n!(n, "The mail server did not accept a change to {n} message: {why}", "The mail server did not accept a change to {n} messages: {why}") }

/// Where a message was found by its id. Good enough to show, move or restore it, but not to erase it.
pub struct At { pub uid: u32, pub validity: Option<u32> }
impl At { fn of(&self, f: &Folder) -> Folder { Folder { uid_validity: self.validity, ..f.clone() } } }
pub async fn locate(imap: &mut Imap, store: &Store, folder: &Folder, id: i64, message_id: &str) -> Result<Option<At>> {
    let made_up = mime::is_made_up(message_id);
    // One whose own id was taken is called by that on the server.
    let named = if made_up { store.message(id)?.and_then(|m| m.references.last().cloned()) } else { Some(message_id.to_string()) };
    let Some(named) = named else { return Ok(None) };
    let shared = store.is_shared(folder.account_id, &named)?;
    imap.enter(&folder.path).await?;
    match imap.search(Cmd::new("HEADER Message-ID ").string(&named)).await {
        // Whether it was that id or only one it refers to shows what is there. The other one with it may be deleted already.
        Ok(v) if shared || made_up => {
            let Some(known) = store.message(id)? else { return Ok(None) };
            let place = mime::Place { account_id: folder.account_id, folder_id: folder.id, role: folder.role };
            for u in v.iter().rev().take(20) {
                for mut i in imap.fetch(&u.to_string(), &format!("(UID FLAGS INTERNALDATE BODY.PEEK[]<0.{MAX_SOURCE}> BODYSTRUCTURE)")).await?.0 {
                    if i.uid() != *u { continue; }
                    let Some((m, own)) = mime::read_named(&place, &mut i) else { continue };
                    if if made_up { own == message_id } else { mime::same_content(&known, &m) } { return Ok(Some(At { uid: *u, validity: imap.validity })); }
                }
            }
            Ok(None)
        }
        Ok(v) => Ok(v.last().map(|u| At { uid: *u, validity: imap.validity })),
        // Not every server can search for an id with odd letters in it.
        Err(Error::Server(_)) if !named.is_ascii() => Ok(None),
        Err(e) => Err(e),
    }
}

/// Gmail's inbox tabs, for these messages of the selected inbox. Empty when the server is not Gmail or does not say.
async fn gmail_categories(imap: &mut Imap, uids: &[u32]) -> Result<HashMap<u32, Category>> {
    let mut map = HashMap::new();
    if !imap.has("X-GM-EXT-1") { return Ok(map); }
    for chunk in uids.chunks(500) {
        let set = uid_set(chunk);
        let mut found: HashMap<u32, Category> = chunk.iter().map(|u| (*u, Category::Primary)).collect();
        for c in [Category::Social, Category::Promotions, Category::Updates, Category::Forums] {
            match imap.search(Cmd::new(format!("UID {set} X-GM-RAW ")).string(&format!("category:{}", c.as_str()))).await {
                Ok(v) => found.extend(v.into_iter().filter(|u| chunk.contains(u)).map(|u| (u, c))),
                Err(Error::Server(_)) => return Ok(HashMap::new()),
                Err(e) => return Err(e),
            }
        }
        map.extend(found);
    }
    Ok(map)
}

pub fn find_folder(list: &[ListEntry], role: Role, taken: &[String]) -> Option<String> {
    if role == Role::Inbox { return Some(list.iter().find(|l| l.path.eq_ignore_ascii_case("INBOX")).map_or("INBOX", |l| &l.path).to_string()); }
    let (uses, names) = match role {
        Role::Archive => (&["\\Archive", "\\All"][..], names::ARCHIVE),
        Role::Sent => (&["\\Sent"][..], names::SENT),
        Role::Spam => (&["\\Junk"][..], names::SPAM),
        _ => (&["\\Trash"][..], names::TRASH),
    };
    let usable = || list.iter().filter(|l| !l.has("\\Noselect") && !l.has("\\NonExistent") && !l.path.eq_ignore_ascii_case("INBOX") && !taken.contains(&l.path));
    let by_use = uses.iter().find_map(|u| usable().find(|l| l.has(u)));
    // One of the user's own that is called Junk, somewhere inside another, is not the server's.
    let top = |l: &ListEntry| { let p = l.path.get(..5).filter(|p| p.eq_ignore_ascii_case("INBOX")).map_or(&*l.path, |_| l.path[5..].trim_start_matches(&l.delimiter)); l.delimiter.is_empty() || !p.contains(&l.delimiter) };
    let found = by_use.or_else(|| names.iter().find_map(|n| usable().find(|l| ugot_core::folders::decode(l.name()).to_lowercase() == *n && (role != Role::Spam || top(l)))));
    found.map(|l| l.path.clone())
}

/// Some servers keep every folder inside INBOX.
fn new_folder_path(list: &[ListEntry], role: Role) -> String {
    let name = match role { Role::Archive => "Archive", Role::Sent => "Sent", Role::Spam => "Junk", _ => "Trash" };
    let nested = list.iter().find(|l| !l.delimiter.is_empty() && l.path.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("INBOX")) && l.path[5..].starts_with(&l.delimiter));
    nested.map_or(name.to_string(), |l| format!("{}{}{name}", &l.path[..5], l.delimiter))
}

/// 1-Feb-2026
pub fn imap_date(ms: i64) -> String {
    let d = mail_parser::DateTime::from_timestamp(ms.max(0) / 1000);
    let month = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][(d.month.clamp(1, 12) - 1) as usize];
    format!("{}-{month}-{}", d.day, d.year)
}

/// The message as the server has it, over a connection of its own.
pub async fn fetch_source(shared: &Shared, account: &Account, message_id: i64) -> Result<Vec<u8>> {
    const CHUNK: usize = 1 << 20;
    const MAX: usize = 150 << 20;
    if let Some(raw) = shared.store.source(message_id)? { return Ok(raw); }
    match account.settings.protocol {
        Protocol::Pop => return pop_sync::source(shared, account, message_id).await,
        Protocol::Jmap => return jmap_sync::source(shared, account, message_id).await,
        Protocol::Imap => {}
    }
    let moving = || Error::Server(t!("The message is being moved. Try again in a moment.").into());
    let known = shared.store.message(message_id)?.ok_or_else(moving)?;
    let (path, uid) = shared.store.location(message_id)?.ok_or_else(moving)?;
    let mut imap = shared.imap(account).await?;
    imap.examine(&path).await?;
    let items = imap.fetch(&uid.to_string(), "(UID ENVELOPE)").await?.0;
    items.iter().find(|i| i.uid() == uid && mime::answers_to(&known, envelope_id(i))).ok_or_else(moving)?;
    let mut out = vec![];
    loop {
        let got = imap.fetch(&uid.to_string(), &format!("(UID BODY.PEEK[]<{}.{CHUNK}>)", out.len())).await?.0.iter_mut().find(|i| i.uid() == uid).and_then(Item::body).unwrap_or_default();
        out.extend_from_slice(&got);
        if out.len() > MAX { return Err(Error::Server(t!("This message is too large").into())); }
        if got.len() < CHUNK { break; }
    }
    let _ = imap.run(Cmd::new("LOGOUT")).await;
    if out.is_empty() { return Err(Error::Server(t!("The mail server did not deliver this message").into())); }
    Ok(out)
}

/// Fetch parts of one message over a connection of its own, so a long sync never delays it.
pub async fn fetch_parts(shared: &Shared, account: &Account, message_id: i64, parts: &[String]) -> Result<Vec<Vec<u8>>> {
    // Sent over POP: the only copy is here.
    let kept = shared.store.source(message_id)?;
    if account.settings.protocol == Protocol::Jmap && kept.is_none() { return jmap_sync::attachments(shared, account, parts).await; }
    if account.settings.protocol == Protocol::Pop || kept.is_some() {
        let raw = match kept { Some(raw) => raw, None => pop_sync::source(shared, account, message_id).await? };
        return parts.iter().map(|p| mime::part_of(&raw, p).ok_or_else(|| Error::Server(t!("This attachment could not be read").into()))).collect();
    }
    let moving = || Error::Server(t!("The message is being moved. Try again in a moment.").into());
    let known = shared.store.message(message_id)?.ok_or_else(moving)?;
    let (path, uid) = shared.store.location(message_id)?.ok_or_else(moving)?;
    let mut imap = shared.imap(account).await?;
    imap.examine(&path).await?;
    parts_at(&mut imap, uid, |i| mime::answers_to(&known, envelope_id(i)), parts, moving).await
}

/// The same of a message in the open folder, if `is` recognises it there.
pub async fn parts_at(imap: &mut Imap, uid: u32, is: impl Fn(&Item) -> bool, parts: &[String], other: impl Fn() -> Error) -> Result<Vec<Vec<u8>>> {
    const CHUNK: usize = 1 << 20;
    const MAX: usize = 150 << 20;
    let items = imap.fetch(&uid.to_string(), "(UID ENVELOPE BODYSTRUCTURE)").await?.0;
    let item = items.iter().find(|i| i.uid() == uid && is(i)).ok_or_else(other)?;
    let mut out = vec![];
    for part in parts {
        let (encoding, size) = item.get("BODYSTRUCTURE").and_then(|s| mime::encoding_of(s, part)).ok_or_else(|| Error::Server(t!("The mail server no longer has this attachment").into()))?;
        let mut body = vec![];
        loop {
            let query = format!("(UID BODY.PEEK[{part}]<{}.{CHUNK}>)", body.len());
            let got = imap.fetch(&uid.to_string(), &query).await?.0.iter_mut().find(|i| i.uid() == uid).and_then(Item::body).unwrap_or_default();
            body.extend_from_slice(&got);
            if body.len() > MAX { return Err(Error::Server(t!("This attachment is too large").into())); }
            // Neither a short answer nor the announced size can be trusted alone.
            if got.is_empty() || got.len() < CHUNK && body.len() as u64 >= size { break; }
        }
        if body.is_empty() && size > 0 { return Err(Error::Server(t!("The mail server did not deliver this attachment").into())); }
        out.push(mime::decode(&encoding, body));
    }
    let _ = imap.run(Cmd::new("LOGOUT")).await;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entry(path: &str, flags: &[&str]) -> ListEntry { ListEntry { path: path.into(), delimiter: ".".into(), flags: flags.iter().map(|f| f.to_string()).collect() } }

    #[test]
    fn picks_folders_by_use_then_name() {
        let list = [entry("INBOX", &[]), entry("Archive", &["\\Noselect"]), entry("Work.Sent Items", &[]), entry("Bin", &["\\Trash"]), entry("Trash", &[]), entry("All", &["\\All"])];
        assert_eq!(find_folder(&list, Role::Archive, &[]).unwrap(), "All");
        assert_eq!(find_folder(&list, Role::Trash, &[]).unwrap(), "Bin");
        assert_eq!(find_folder(&list, Role::Sent, &[]).unwrap(), "Work.Sent Items");
        assert_eq!(new_folder_path(&list, Role::Archive), "Archive");
        assert_eq!(new_folder_path(&[entry("INBOX", &[]), entry("INBOX.Drafts", &[])], Role::Archive), "INBOX.Archive");
        assert_eq!(imap_date(1_770_000_000_000), "2-Feb-2026");
    }
    #[test]
    fn folders_in_other_languages() {
        for (sent, spam, trash) in [("已发送", "垃圾邮件", "已删除"), ("보낸편지함", "스팸메일함", "휴지통"), ("送信済みアイテム", "迷惑メール", "ごみ箱"), ("Éléments envoyés", "Courrier indésirable", "Corbeille"), ("Gesendet", "Spamverdacht", "Papierkorb"), ("Enviados", "Correo no deseado", "Papelera"), ("Отправленные", "Спам", "Корзина")] {
            // As servers write them.
            let list = [sent, spam, trash].map(|n| entry(&ugot_core::folders::encode(n), &[]));
            for (i, role) in [Role::Sent, Role::Spam, Role::Trash].into_iter().enumerate() { assert_eq!(find_folder(&list, role, &[]).as_ref(), Some(&list[i].path), "{sent} {i}") }
        }
    }
}
