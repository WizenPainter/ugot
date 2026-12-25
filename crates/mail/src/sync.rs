//! Keeping one account in step with its server, over one connection.

use crate::{
    imap::{copied_uids, uid_set, Cmd, Imap, Item, ListEntry, Reply},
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

use ugot_core::{actions::DirtyMessage, now_ms, Account, AccountStatus, Category, Event, Folder, Protocol, Role, Store};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{atomic::{AtomicBool, Ordering::SeqCst}, Arc},
    time::{Duration, Instant},
};
use tokio::{sync::Notify, time::sleep};

/// How much of one message is downloaded. The rest is attachments, fetched when opened.
pub const MAX_SOURCE: usize = 1_500_000;
const BATCH: usize = 25;
/// People re-sort mail in Gmail itself, so stored categories are checked again now and then.
const RECHECK: Duration = Duration::from_secs(10 * 60);

const GRACE: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct Wake { notify: Notify, pub local: AtomicBool, asked: AtomicBool, insisted: AtomicBool, afresh: Notify }
impl Wake {
    pub fn now(&self) { self.asked.store(true, SeqCst); self.notify.notify_one(); }
    /// Also after a refused sign-in, which [`Wake::now`] does not repeat.
    pub fn insist(&self) { self.insisted.store(true, SeqCst); self.now(); }
    /// Drop the connection, which may be dead, and try again at once.
    pub fn renew(&self) { self.afresh.notify_one(); }
    pub fn local_change(&self) { self.local.store(true, SeqCst); self.notify.notify_one(); }
    pub async fn notified(&self) { self.notify.notified().await; }
    /// Whether [`Wake::now`] was called since the last time.
    pub fn asked(&self) -> bool { self.asked.swap(false, SeqCst) }
    /// Waits for that, whatever else happens.
    pub async fn asked_for(&self) { while !self.asked() { self.notify.notified().await; } }
}

pub async fn run(shared: Arc<Shared>, account_id: i64, wake: Arc<Wake>) {
    let mut failures = 0;
    loop {
        let account = match shared.store.account(account_id) {
            Ok(Some(a)) => a,
            Ok(None) => return,
            Err(_) => { sleep(Duration::from_secs(10)).await; continue }
        };
        let pace = &shared.services.pace;
        let started = Instant::now();
        shared.receiving_starts(account_id);
        // Dropped at any point, as when the account is removed: what is not finished is done again.
        let (e, passes) = tokio::select! { r = stay(&shared, account.clone(), &wake) => r, _ = wake.afresh.notified() => { failures = 0; continue } };
        let e = e.explained();
        log::info!("account {account_id}: {}", e.kind());
        if let Error::SignIn(m) = &e {
            let _ = shared.store.set_account_status(account_id, AccountStatus::SignIn, Some(m));
            shared.not_received(&account, &e, pace.rejected);
            wake.insisted.store(false, SeqCst);
            let end = sleep(pace.rejected);
            tokio::pin!(end);
            loop { tokio::select! { _ = &mut end => break, _ = wake.notify.notified() => if wake.insisted.swap(false, SeqCst) { break } } }
            continue;
        }
        // Servers end long sessions as a matter of course; that is no reason to show an error.
        let routine = passes > 0 && started.elapsed() > Duration::from_secs(60);
        failures = if routine { 0 } else { failures + 1 };
        // One lost line is no trouble yet. If the next cannot be made, it is.
        let trouble = passes == 0 || failures >= 3;
        if trouble { let _ = shared.store.set_account_status(account_id, AccountStatus::Error, Some(&e.to_string())); }
        let pause = if trouble { pace.pause(failures) } else { Duration::from_secs(1).min(pace.retry) };
        if trouble { shared.not_received(&account, &e, pause); }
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
    let mut w = Worker { shared, store: &shared.store, account, wake, passes: 0, changed: false, again: false, notice: None, missing: HashMap::new(), pruned: None, categories: HashMap::new(), categorized: None, own: folders::Own::default(), junked: None, sought: false };
    let Err(e) = w.session().await;
    (e, w.passes)
}

/// A changed message and its number on the server.
type Placed = (u32, DirtyMessage);

struct Worker<'a> {
    shared: &'a Arc<Shared>,
    store: &'a Store,
    account: Account,
    wake: &'a Wake,
    passes: usize,
    changed: bool,
    /// Something is known to be left over, so do not rest yet.
    again: bool,
    /// Changes the server would not take.
    notice: Option<String>,
    /// Changed messages that no folder has, since when.
    missing: HashMap<i64, Instant>,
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
        loop {
            self.again = false;
            self.pass(&mut imap).await?;
            self.passes += 1;
            let notice = self.notice.clone().or_else(|| self.shared.cannot_send(self.account.id));
            self.store.set_account_status(self.account.id, AccountStatus::Ok, notice.as_deref())?;
            self.shared.received(self.account.id);
            if self.again { continue; }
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
        self.arrange(imap, &folders).await?;
        self.push(imap, &folders).await?;
        let mut inbox = None;
        for f in &order {
            let seen = self.pull(imap, f, &folders).await?;
            if f.role == Role::Inbox { inbox = Some(seen); }
        }
        self.show();
        self.junk(imap, &folders).await?;
        self.sweep(imap, &folders).await?;
        if self.pruned.is_none_or(|t| t.elapsed() > Duration::from_secs(3600)) {
            self.store.prune()?;
            self.pruned = Some(Instant::now());
        }
        self.show();
        // Rest in the inbox. Whatever arrived while the other folders were read is picked up at once.
        if Some(imap.select(&order[0].path).await?) != inbox { self.again |= self.may_repeat(); }
        Ok(())
    }

    /// A server whose numbers never hold still must not keep us running in circles.
    fn may_repeat(&mut self) -> bool { self.passes % 5 != 4 }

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

    /// Make the server match every message changed here.
    async fn push(&mut self, imap: &mut Imap, folders: &[Folder]) -> Result<()> {
        self.wake.local.store(false, SeqCst);
        self.notice = None;
        // First, so that a message can go into a folder made a moment ago.
        self.push_folders(imap, false).await?;
        // Messages in the same place that want the same thing go in one command.
        let mut groups: BTreeMap<_, Vec<Placed>> = BTreeMap::new();
        let dirty = self.store.dirty(self.account.id)?;
        let mut folders = folders.to_vec();
        if dirty.iter().any(|m| m.role == Role::Spam) && !folders.iter().any(|f| f.role == Role::Spam) { folders.extend(self.make_junk(imap).await?); }
        let folders = &folders[..];
        for m in dirty {
            let place = match (m.folder_id, m.uid) {
                (Some(f), Some(u)) => Some((f, u)),
                _ => self.search_all(imap, folders, &m).await?,
            };
            let Some((folder, uid)) = place else {
                // It stays pending and is looked for again, because some servers find moved mail only
                // after a while. Then it was deleted in another app before our change got there.
                // With no known place, it came from a server this account no longer uses. There is nothing to change here, and it may be the only copy.
                if m.folder_id.is_none() && m.role == Role::Gone { self.store.purged(m.id)?; continue; }
                if m.folder_id.is_none() { if !self.own.unsettled() { self.store.settle(m.id, m.version)?; } continue; }
                if m.role == Role::Gone && mime::is_made_up(&m.message_id) { self.store.purged(m.id)?; continue; }
                if !mime::is_made_up(&m.message_id) && self.missing.entry(m.id).or_insert_with(Instant::now).elapsed() > GRACE {
                    self.store.clear_dirty(m.id, m.version)?;
                    self.store.removed_elsewhere(m.id)?;
                    self.store.purged(m.id)?;
                    self.changed = true;
                }
                continue;
            };
            self.missing.remove(&m.id);
            if m.uid.is_none() { self.store.set_position(m.id, folder, Some(uid))?; }
            // It was in the bin and is somewhere else now, so another app has rescued it. At once, because after a lost connection only the new place would be known.
            let bin = |id: i64| folders.iter().any(|f| f.id == id && bins::is_bin(f.role));
            if m.role == Role::Gone && !bin(folder) && m.folder_id.is_some_and(bin) { self.store.put_back(m.id, m.version)?; self.changed = true; continue; }
            // Labels that were given or taken, or the folder it goes to.
            let filed: Vec<(i64, i64)> = if m.role == Role::Folder { m.filed.iter().take(1).map(|f| (f.0, 0)).collect() } else { m.filed.iter().filter(|f| f.1 != 0).copied().collect() };
            groups.entry((folder, m.role.as_str(), m.seen, m.flagged, filed)).or_default().push((uid, m));
        }
        for ((folder, _, seen, flagged, filed), all) in groups {
            let role = all[0].1.role;
            let from = folders.iter().find(|f| f.id == folder).or(self.own.get(folder)).cloned();
            let to = if role == Role::Folder { filed.first().and_then(|f| self.own.get(f.0)).cloned() } else { folders.iter().find(|f| f.role == role).cloned() };
            let Some(from) = from else { self.own.look_again(); continue };
            if role == Role::Gone { self.erase(imap, folders, &from, &all).await?; continue; }
            if to.is_none() && role == Role::Spam { self.put_back(if imap.has("X-GM-EXT-1") { ugot_core::lang::tr(bins::HIDDEN_SPAM) } else { t!("it has no junk folder") }, &from, &all)?; continue; }
            let Some(to) = to else { self.put_back(t!("the folder is gone"), &from, &all)?; continue };
            for batch in all.chunks(200) { self.push_batch(imap, &from, &to, (seen, flagged), &filed, batch).await?; }
        }
        self.push_folders(imap, true).await
    }

    async fn push_batch(&mut self, imap: &mut Imap, from: &Folder, to: &Folder, (seen, flagged): (bool, bool), filed: &[(i64, i64)], batch: &[Placed]) -> Result<()> {
        let now = match imap.select(&from.path).await {
            // Renamed or deleted in another app. Its mail is looked for before the next try.
            Err(Error::Server(_)) if from.role == Role::Folder => { self.own.look_again(); self.again = self.may_repeat(); return Ok(()); }
            r => r?,
        };
        if from.uid_validity.is_some_and(|v| v != now.validity) {
            // The folder was renumbered, so these numbers now mean other messages. Reading it again finds the right ones.
            self.again = self.may_repeat();
            return Ok(());
        }
        let mut batch: Vec<&Placed> = batch.iter().collect();
        if from.uid_validity.is_none() {
            // Nothing tells whether numbers in this folder still hold, so check each message.
            let set = uid_set(&batch.iter().map(|(u, _)| *u).collect::<Vec<_>>());
            let there: HashMap<u32, Option<String>> = imap.fetch(&set, "(UID ENVELOPE)").await?.0.iter().map(|i| (i.uid(), envelope_id(i))).collect();
            let (ok, moved): (Vec<_>, Vec<_>) = batch.into_iter().partition(|(u, m)| there.get(u).is_some_and(|id| id.as_ref().map_or(mime::is_made_up(&m.message_id), |id| *id == m.message_id)));
            for (_, m) in moved { self.store.set_position(m.id, from.id, None)?; self.again = self.may_repeat(); }
            batch = ok;
            if batch.is_empty() { return Ok(()); }
        }
        let set = uid_set(&batch.iter().map(|(u, _)| *u).collect::<Vec<_>>());
        for (on, flag) in [(seen, "\\Seen"), (flagged, "\\Flagged")] {
            let r = imap.run(Cmd::new(format!("UID STORE {set} {}FLAGS.SILENT ({flag})", if on { '+' } else { '-' }))).await?;
            if !r.ok { self.refused(&r.text, batch.len()); return Ok(()); }
        }
        if to.role != Role::Folder {
            if let Some(why) = self.store_labels(imap, &set, filed).await? { return self.put_back(&why, from, batch.iter().copied()); }
        }
        if from.id == to.id {
            for (_, m) in batch { self.store.clear_dirty(m.id, m.version)?; }
            return Ok(());
        }

        let Some(r) = move_messages(imap, &set, &to.path).await? else {
            if to.role == Role::Folder { return self.put_back("this server has no safe way to move them", from, batch.iter().copied()); }
            self.refused("this server has no safe way to move them", batch.len());
            return Ok(());
        };
        if !r.ok {
            if to.role == Role::Folder { self.own.look_again(); return self.put_back(&r.text, from, batch.iter().copied()); }
            if r.code("TRYCREATE").is_some() { imap.run(Cmd::new("CREATE ").string(&to.path)).await?; }
            self.refused(&r.text, batch.len());
            return Ok(());
        }
        // With UIDPLUS, silence means that nothing was there to move.
        let map = copied_uids(&r).or_else(|| imap.has("UIDPLUS").then(HashMap::new));
        for (uid, m) in batch {
            match map.as_ref().map(|map| map.get(uid)) {
                Some(Some(new)) => self.store.set_position(m.id, to.id, Some(*new))?,
                // Not moved, so another app was faster: find out where it is now, then try again.
                Some(None) if !mime::is_made_up(&m.message_id) => {
                    self.store.set_position(m.id, from.id, None)?;
                    self.again = self.may_repeat();
                    continue;
                }
                _ => {
                    let new = locate(imap, to, &m.message_id).await?;
                    self.store.set_position(m.id, to.id, new)?;
                }
            }
            self.store.clear_dirty(m.id, m.version)?;
        }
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

    /// Look for a message in every folder where it can be, starting with where it was.
    async fn search_all(&mut self, imap: &mut Imap, folders: &[Folder], m: &DirtyMessage) -> Result<Option<(i64, u32)>> {
        let own = self.own.list.iter().filter(|f| Some(f.id) == m.folder_id || m.role == Role::Folder && m.filed.iter().any(|x| x.0 == f.id));
        let mut order: Vec<Folder> = folders.iter().chain(own).cloned().collect();
        order.sort_by_key(|f| (Some(f.id) != m.folder_id, match f.role { Role::Trash => 0, Role::Inbox => 1, Role::Sent => 2, Role::Archive => 3, Role::Spam => 4, Role::Folder | Role::Gone => 5 }));
        for f in order {
            match locate(imap, &f, &m.message_id).await {
                Err(Error::Server(_)) if f.role == Role::Folder => self.own.look_again(),
                r => if let Some(uid) = r? { return Ok(Some((f.id, uid))); },
            }
        }
        Ok(None)
    }

    // ----------------------------------------------------------------- pull

    async fn pull(&mut self, imap: &mut Imap, folder: &Folder, folders: &[Folder]) -> Result<crate::imap::Selected> {
        let selected = match imap.select(&folder.path).await {
            // Deleted in another app: make it again. Its new UIDVALIDITY starts it afresh.
            Err(Error::Server(_)) if folder.role != Role::Inbox => { imap.run(Cmd::new("CREATE ").string(&folder.path)).await?; imap.select(&folder.path).await? }
            r => r?,
        };
        // A first read that follows a reset, even one that was interrupted, has to clear out what it no longer finds.
        let mut reread = folder.uid_validity.is_some() && folder.last_uid.is_none();
        let mut last = folder.last_uid;
        if folder.uid_validity != Some(selected.validity) {
            reread = folder.uid_validity.is_some();
            self.store.reset_folder(folder.id, selected.validity)?;
            last = None;
        }
        let first = last.is_none();
        let criteria = match last {
            None => {
                let window = now_ms() - i64::from(self.shared.config.sync_days) * 86_400_000;
                // Mail kept from before a change of servers has to find its place again.
                format!("SINCE {}", imap_date(self.store.oldest_unplaced(self.account.id)?.map_or(window, |d| (d - 86_400_000).min(window))))
            }
            // Always asked, never derived from UIDNEXT, which goes stale while a folder stays selected.
            Some(n) => format!("UID {}:*", n.saturating_add(1)),
        };
        let have = self.store.known_uids(folder.id)?;
        let mut uids = imap.search(Cmd::new(criteria)).await?;
        // `n:*` answers with the last message even when that is older than n.
        uids.retain(|u| last.is_none_or(|l| *u > l) && *u != 0);
        let top = if first { selected.next.map_or(0, |n| n.saturating_sub(1)) } else { 0 };
        let newest = uids.last().copied().unwrap_or(0).max(top).max(last.unwrap_or(0));
        uids.retain(|u| !have.contains(u));
        // Newest first, so a first sync is useful within seconds.
        uids.reverse();
        if folder.role == Role::Archive && !uids.is_empty() { uids = self.unknown(imap, &uids).await?; }
        // Before anything is announced, so a promotion never causes a notification.
        let categories = if folder.role == Role::Inbox && !uids.is_empty() { gmail_categories(imap, &uids).await? } else { HashMap::new() };

        if first { self.shared.fetching(self.account.id, 0, uids.len()); }
        for (n, batch) in uids.chunks(BATCH).enumerate() {
            if first && n > 0 { self.shared.fetching(self.account.id, n * BATCH, uids.len()); }
            self.download(imap, folder, batch, &categories, !first).await?;
            self.show();
            if self.wake.local.load(SeqCst) {
                self.push(imap, folders).await?;
                if imap.select(&folder.path).await?.validity != selected.validity { return Err(Error::Server(t!("a folder changed while it was read").into())); }
            }
        }
        if last != Some(newest) { self.store.set_folder_progress(folder.id, newest)?; }
        self.follow(imap, folder, folders, selected.exists).await?;
        if reread { self.store.drop_unplaced(folder.id)?; self.changed = true; }
        Ok(selected)
    }

    /// All Mail repeats what the inbox and Sent already gave; do not download it twice.
    async fn unknown(&mut self, imap: &mut Imap, uids: &[u32]) -> Result<Vec<u32>> {
        let mut keep = vec![];
        for chunk in uids.chunks(500) {
            for i in imap.fetch(&uid_set(chunk), "(UID FLAGS ENVELOPE)").await?.0 {
                if i.flag("\\Draft") { continue; }
                match envelope_id(&i) {
                    Some(id) if self.store.has_message(self.account.id, &id)? => {}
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
        let place = mime::Place { account_id: self.account.id, folder_id: folder.id, role: folder.role };
        for mut item in got {
            if !uids.contains(&item.uid()) { continue; }
            let Some(mut m) = mime::read(&place, &mut item) else { continue };
            m.category = categories.get(&m.uid).copied();
            let new = self.store.ingest(&m)?;
            self.changed = true;
            let Some(id) = new else { continue };
            if let Some(c) = m.category { self.categories.insert(id, c); }
            if announce && folder.role == Role::Inbox { self.store.announce(id)?; }
        }
        Ok(())
    }

    /// Changes made in other mail apps: flags, and messages that left this folder.
    async fn follow(&mut self, imap: &mut Imap, folder: &Folder, folders: &[Folder], exists: u32) -> Result<()> {
        let mine = self.store.placed(folder.id)?;
        let Some(low) = mine.iter().map(|m| m.uid).min() else { return Ok(()) };
        let (items, skipped) = imap.fetch(&format!("{low}:*"), if self.own.labels { "(UID FLAGS X-GM-LABELS)" } else { "(UID FLAGS)" }).await?;
        // An answer with holes must not look like deleted mail.
        if skipped > 0 || items.is_empty() && exists > 0 { return Err(Error::Server(t!("the folder could not be read completely").into())); }
        let flags: HashMap<u32, (bool, bool)> = items.iter().filter(|i| i.get("FLAGS").is_some()).map(|i| (i.uid(), (i.flag("\\Seen"), i.flag("\\Flagged")))).collect();
        let (mut gone, mut here) = (vec![], vec![]);
        for m in mine {
            let Some(&(seen, flagged)) = flags.get(&m.uid) else { gone.push(m); continue };
            if (seen, flagged) != (m.seen, m.flagged) { self.store.set_server_flags(m.id, seen, flagged)?; self.changed = true; }
            here.push(m);
        }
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
                if let Some(uid) = locate(imap, f, &m.message_id).await? { home = Some((f, uid)); break; }
            }
            match home {
                Some((f, uid)) => self.store.moved_elsewhere(m.id, f, uid)?,
                // It may be in a folder of the user, see `hunt`.
                None if !self.own.labels && !self.own.list.is_empty() => self.store.set_adrift(m.id)?,
                None => self.store.removed_elsewhere(m.id)?,
            }
            self.changed = true;
        }
        Ok(())
    }
}

pub fn not_accepted(why: &str, n: usize) -> String { n!(n, "The mail server did not accept a change to {n} message: {why}", "The mail server did not accept a change to {n} messages: {why}") }

/// `None` when the server offers no way that is safe. A plain EXPUNGE is not:
/// it also erases what other apps have only marked as deleted.
async fn move_messages(imap: &mut Imap, set: &str, to: &str) -> Result<Option<Reply>> {
    if imap.has("MOVE") { return Ok(Some(imap.run(Cmd::new(format!("UID MOVE {set} ")).string(to)).await?)); }
    if !imap.has("UIDPLUS") { return Ok(None); }
    let copied = imap.run(Cmd::new(format!("UID COPY {set} ")).string(to)).await?;
    if copied.ok {
        for cmd in [format!("UID STORE {set} +FLAGS.SILENT (\\Deleted)"), format!("UID EXPUNGE {set}")] {
            let r = imap.run(Cmd::new(cmd)).await?;
            if !r.ok { return Ok(Some(r)); }
        }
    }
    Ok(Some(copied))
}

async fn locate(imap: &mut Imap, folder: &Folder, message_id: &str) -> Result<Option<u32>> {
    if mime::is_made_up(message_id) { return Ok(None); }
    imap.enter(&folder.path).await?;
    match imap.search(Cmd::new("HEADER Message-ID ").string(message_id)).await {
        Ok(v) => Ok(v.last().copied()),
        // Not every server can search for an id with odd letters in it.
        Err(Error::Server(_)) if !message_id.is_ascii() => Ok(None),
        Err(e) => Err(e),
    }
}

fn envelope_id(i: &Item) -> Option<String> { mime::message_id(&i.get("ENVELOPE")?.list().get(9)?.text()) }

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

fn find_folder(list: &[ListEntry], role: Role, taken: &[String]) -> Option<String> {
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
fn imap_date(ms: i64) -> String {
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
    let id = shared.store.message(message_id)?.ok_or_else(moving)?.message_id;
    let (path, uid) = shared.store.location(message_id)?.ok_or_else(moving)?;
    let mut imap = shared.imap(account).await?;
    imap.examine(&path).await?;
    let items = imap.fetch(&uid.to_string(), "(UID ENVELOPE)").await?.0;
    items.iter().find(|i| i.uid() == uid && envelope_id(i).map_or(mime::is_made_up(&id), |e| e == id)).ok_or_else(moving)?;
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
    const CHUNK: usize = 1 << 20;
    const MAX: usize = 150 << 20;
    // Sent over POP: the only copy is here.
    let kept = shared.store.source(message_id)?;
    if account.settings.protocol == Protocol::Jmap && kept.is_none() { return jmap_sync::attachments(shared, account, parts).await; }
    if account.settings.protocol == Protocol::Pop || kept.is_some() {
        let raw = match kept { Some(raw) => raw, None => pop_sync::source(shared, account, message_id).await? };
        return parts.iter().map(|p| mime::part_of(&raw, p).ok_or_else(|| Error::Server(t!("This attachment could not be read").into()))).collect();
    }
    let moving = || Error::Server(t!("The message is being moved. Try again in a moment.").into());
    let id = shared.store.message(message_id)?.ok_or_else(moving)?.message_id;
    let (path, uid) = shared.store.location(message_id)?.ok_or_else(moving)?;
    let mut imap = shared.imap(account).await?;
    imap.examine(&path).await?;
    let items = imap.fetch(&uid.to_string(), "(UID ENVELOPE BODYSTRUCTURE)").await?.0;
    let item = items.iter().find(|i| i.uid() == uid && envelope_id(i).map_or(mime::is_made_up(&id), |e| e == id)).ok_or_else(moving)?;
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
