//! The user's own folders on an IMAP server, and Gmail's labels.
//!
//! Folders are read after the inbox, a bounded amount per pass, and only when
//! STATUS says that something is new. Labels need no reading of their own:
//! `follow` gets them along with the flags of messages it knows.
//!
//! Proton Mail Bridge has folders and labels. A label looks like a folder with copies in
//! it, but what is done there means something else, see `visit_label` and `tag`.

use super::*;
use crate::imap::Selected;
use ugot_core::{folders::{readable, Adopted, FolderStyle, FoundFolder, Kind}, FolderChange, UserFolder};
use std::collections::{BTreeSet, HashSet, VecDeque};

/// Messages downloaded from folders before the inbox gets its turn again.
const PER_PASS: usize = 300;
const LIST_AGAIN: Duration = Duration::from_secs(60);
/// Shorter than [`POLL`], so that every rest is followed by a look at the folders.
const SWEEP: Duration = Duration::from_secs(100);
/// STATUS does not tell of every changed flag unless the server has CONDSTORE.
const REVISIT: Duration = Duration::from_secs(10 * 60);
/// A folder that the server no longer lists is taken for deleted after this, if the server never clearly says so.
const UNLISTED: i64 = 3_600_000;
/// Setting: the paths of those, and since when.
fn unlisted_key(account: i64) -> String { format!("unlisted:{account}") }

/// Setting: how often folders were refused that a change waits for, and since when.
fn barred_key(account: i64) -> String { format!("barred:{account}") }
/// Setting: the paths of those, how often, and when last.
fn dropped_key(account: i64) -> String { format!("dropped:{account}") }

#[derive(Default)]
pub struct Own {
    pub list: Vec<Folder>,
    pub labels: bool,
    /// Those of the list that are labels, where the others are folders.
    pub tags: BTreeSet<i64>,
    /// What each of these has, by number, and under which UIDVALIDITY.
    tagged: HashMap<i64, (u32, HashMap<u32, String>)>,
    /// Labels that were read before the mail they are on. They are read again soon.
    early: BTreeSet<i64>,
    style: FolderStyle,
    listed: Option<Instant>,
    relist: bool,
    swept: Option<Instant>,
    /// All of these were looked through once.
    whole: bool,
    queue: VecDeque<i64>,
    status: HashMap<i64, (String, Instant)>,
    /// Looked at and left out: drafts, and copies of what is shown elsewhere.
    skip: HashMap<i64, HashSet<u32>>,
    strangers: HashSet<String>,
    /// Labels that could not be deleted yet, because of the mail that is only under them.
    held: HashSet<i64>,
    /// When mail without a place was last looked for in vain, while folders were still being filled.
    hunted: Option<Instant>,
}
impl Own {
    pub fn get(&self, id: i64) -> Option<&Folder> { self.list.iter().find(|f| f.id == id) }
    /// Mail without a place may still turn up in a folder. To be asked for new mail again and again does not change that, or nothing would ever be given up.
    pub fn unsettled(&self) -> bool { !self.labels && (!self.whole || !self.queue.is_empty()) }
    /// Proton Mail Bridge, where some things mean something else.
    pub fn bridge(&self) -> bool { !self.style.labels.is_empty() }
    /// Forgets how those folders were that still miss mail after they were renumbered.
    pub fn doubt(&mut self, store: &Store) -> Result<()> {
        for f in &self.list { if store.lost(f.id, now_ms())? != Lost::None { self.status.remove(&f.id); } }
        Ok(())
    }
    /// A folder is not as we thought.
    pub fn look_again(&mut self) { self.relist = true; }
}

impl Worker<'_> {
    fn reload(&mut self) -> Result<()> { self.own.list = self.store.synced_folders(self.account.id)?; self.own.tags = if self.own.bridge() { self.store.labels(self.account.id)? } else { BTreeSet::new() }; Ok(()) }

    /// Says what the server refused, where the user sees it.
    pub(super) fn took_back(&self, text: String) { self.store.emit(Event::Refused { account_id: self.account.id, text }); }

    /// Learn which folders there are.
    pub(super) async fn arrange(&mut self, imap: &mut Imap, folders: &[Folder]) -> Result<()> {
        if self.wake.asked() {
            (self.own.relist, self.own.swept, self.junked, self.own.hunted) = (true, None, None, None);
            self.next = None;
            // Folders that are left alone are tried again, but not more often than once a minute, or whatever needs a good line for a while never gets done.
            self.wake.anew.fetch_max(now_ms() - self.minute(), SeqCst);
        }
        self.own.style = self.store.folder_style(self.account.id)?;
        self.reload()?;
        self.rest(imap, folders)?;
        // If it cost the line before, this waits until new mail was read, see `push`.
        if self.held == 0 { self.push_folders(imap, false).await?; }
        if self.own.relist || self.own.listed.is_none_or(|t| t.elapsed() > LIST_AGAIN) { self.learn(imap, folders).await?; }
        self.reload()
    }
    /// Asks for them now. Returns all that the server has.
    pub(super) async fn learn(&mut self, imap: &mut Imap, folders: &[Folder]) -> Result<Vec<ListEntry>> {
        // Gmail has all of it in one place, so there no folder is missed.
        let had = if imap.has("X-GM-EXT-1") { vec![] } else { self.store.synced_folders(self.account.id)? };
        let list = imap.list().await?;
        let was: BTreeMap<String, i64> = self.store.setting(&unlisted_key(self.account.id))?.unwrap_or_default();
        let mut now = was.clone();
        for f in had { now.entry(f.path).or_insert_with(now_ms); }
        now.retain(|p, _| !list.iter().any(|l| l.path == *p));
        if now != was { self.store.set_setting(&unlisted_key(self.account.id), &now)?; }
        let taken: Vec<&str> = folders.iter().map(|f| f.path.as_str()).collect();
        let bridge = imap.gluon && (["Folders", "Labels"].iter().all(|n| list.iter().any(|l| l.path == *n)) || !self.store.folder_style(self.account.id)?.labels.is_empty());
        let (style, found) = yours(&list, &taken, self.account.provider == ugot_core::Provider::Microsoft, bridge);
        self.own.labels = imap.has("X-GM-EXT-1");
        self.store.set_folder_style(self.account.id, &style, self.own.labels)?;
        self.own.style = style;
        // New folders are read at once.
        if self.store.found_folders(self.account.id, &found)? { (self.own.swept, self.own.whole) = (None, false); }
        (self.own.relist, self.own.listed) = (false, Some(Instant::now()));
        self.reload()?;
        Ok(list)
    }

    /// Folders that the server has although its list leaves them out, as Bridge does while it is only just filling it. And what kept others from being asked
    /// for. Those that are really gone are forgotten. Only what begins like this is asked for.
    pub(super) async fn unlisted(&mut self, imap: &mut Imap, within: &str) -> Result<(Vec<Folder>, Option<String>)> {
        let was: BTreeMap<String, i64> = self.store.setting(&unlisted_key(self.account.id))?.unwrap_or_default();
        let (mut there, mut now, mut why) = (vec![], was.clone(), imap.unclear.then(|| t!("the folder could not be read completely").to_string()));
        for (path, since) in was.iter().filter(|x| x.0.starts_with(within)) {
            let f = Folder { id: 0, account_id: self.account.id, path: path.clone(), role: Role::Folder, uid_validity: None, last_uid: None };
            let r = match imap.status(path, "UIDVALIDITY").await { Err(Error::Server(e)) if !imap.lost => { why = Some(e); continue; } r => r? };
            if r.ok { there.push(f); } else if r.code("NONEXISTENT").is_some() || now_ms() - since > UNLISTED { now.remove(path); } else { why = Some(self.unread(&f)); }
        }
        if now != was { self.store.set_setting(&unlisted_key(self.account.id), &now)?; }
        Ok((there, why))
    }
    /// The labels of Proton among them.
    pub(super) async fn unlisted_labels(&mut self, imap: &mut Imap) -> Result<(Vec<Folder>, Option<String>)> {
        let within = self.own.style.labels.clone();
        if within.is_empty() { Ok((vec![], None)) } else { self.unlisted(imap, &within).await }
    }
    /// How often in a row the line dropped while a folder was being opened, and when it last did.
    fn drops(&self) -> Result<BTreeMap<String, (u32, i64)>> {
        let all: BTreeMap<String, (u32, i64)> = self.store.setting(&dropped_key(self.account.id))?.unwrap_or_default();
        Ok(all.into_iter().filter(|(_, x)| now_ms() - x.1 < UNLISTED).collect())
    }
    /// Notes on which folder the line dropped, if on any, and whether that was while changes were sent. Only a drop that `counts` is held against them. What was done in a folder once it was open says nothing about it: a long download over a bad line drops often.
    pub(super) fn note(&mut self, imap: &Imap, counts: bool) -> Result<()> {
        if std::mem::take(&mut self.sending) && counts { let key = super::held_key(self.account.id); let n: u32 = self.store.setting(&key)?.unwrap_or(0); self.store.set_setting(&key, &(n + 1))?; }
        let was = self.drops()?;
        let mut all = was.clone();
        all.retain(|p, _| !imap.opened.contains(p));
        if let Some(p) = imap.opening.as_ref().filter(|_| counts) { let x = all.entry(p.clone()).or_default(); *x = (x.0 + 1, now_ms()); }
        if all != was { self.store.set_setting(&dropped_key(self.account.id), &all)?; }
        Ok(())
    }
    fn minute(&self) -> i64 { self.shared.services.pace.grace.as_millis() as i64 * 6 }
    /// A folder that costs the line each time is left alone for a while, first for a minute and then longer, or nothing after it is ever reached. To whoever wants to open
    /// it, it is as if the server had refused that. What is always read is always asked for.
    fn rest(&mut self, imap: &mut Imap, folders: &[Folder]) -> Result<()> {
        imap.shut.clear();
        self.left = None;
        for (path, (n, last)) in self.drops()? {
            if n < super::DROPS || last <= self.wake.anew.load(SeqCst) || now_ms() - last > self.minute() << (n - super::DROPS).min(4) { continue; }
            let known = folders.iter().chain(&self.own.list).find(|f| f.path == path).cloned();
            let f = known.clone().unwrap_or(Folder { id: 0, account_id: self.account.id, path: path.clone(), role: Role::Folder, uid_validity: None, last_uid: None });
            if matches!(f.role, Role::Inbox | Role::Sent | Role::Archive) { continue; }
            if known.is_some() && self.left.is_none() { let name = self.called(&f); self.left = Some(t!("The folder {name} could not be read").into()); }
            let why = self.unread(&f);
            imap.shut.insert(path, why);
        }
        Ok(())
    }
    /// Whether changes to what is in this folder have waited long enough. The limit is that of `look_for`.
    pub(super) fn barred(&self, f: &Folder, shut: bool) -> Result<bool> {
        let key = barred_key(self.account.id);
        let mut all: BTreeMap<String, (u32, i64)> = self.store.setting(&key)?.unwrap_or_default();
        let was = all.remove(&f.path);
        if !shut { if was.is_some() { self.store.set_setting(&key, &all)?; } return Ok(false); }
        let (n, since) = was.map_or((1, now_ms()), |x| (x.0 + 1, x.1));
        let over = n > super::TRIES && now_ms() - since > self.shared.services.pace.grace.as_millis() as i64 * 60;
        if !over { all.insert(f.path.clone(), (n, since)); }
        self.store.set_setting(&key, &all)?;
        Ok(over)
    }
    fn called(&self, f: &Folder) -> String { match f.role.name() { Some(n) => n.into(), None => readable(&f.path, &self.own.style) } }
    /// Why something stays that may be in this folder.
    pub(super) fn unread(&self, f: &Folder) -> String {
        let name = self.called(f);
        t!("the folder “{name}” could not be read").to_string()
    }

    /// Make, rename and delete folders as was done here. Deletions wait until the mail has left.
    pub(super) async fn push_folders(&mut self, imap: &mut Imap, deletions: bool) -> Result<()> {
        let (mut any, mut later) = (false, HashSet::new());
        // Asked anew each time, because a rename changes the paths of what is inside.
        while let Some(f) = self.store.folder_changes(self.account.id)?.into_iter().find(|f| (deletions || f.change != Some(FolderChange::Delete)) && !later.contains(&f.id)) {
            // What is nowhere but under this label leaves first.
            if f.change == Some(FolderChange::Delete) && f.kind == Kind::Label && self.own.bridge() && self.store.leave_label(f.id)? { later.insert(f.id); if deletions && !self.own.held.insert(f.id) { self.notice = Some(super::folder_kept(f.change, f.leaf(), t!("there is mail in it that could not be moved yet"))); } continue; }
            self.own.held.remove(&f.id);
            any = true;
            let refused = match f.change {
                Some(FolderChange::Create) => {
                    let r = imap.run(Cmd::new("CREATE ").string(&f.path)).await?;
                    if r.ok || r.code("ALREADYEXISTS").is_some() { None } else { Some(r.text) }
                }
                Some(FolderChange::Rename) => {
                    // Not every server renames the folder that is open.
                    imap.select("INBOX").await?;
                    let r = imap.run(Cmd::new("RENAME ").string(&f.was).raw(" ").string(&f.path)).await?;
                    if r.ok { None } else { Some(r.text) }
                }
                _ => self.delete(imap, &f).await?,
            };
            match refused {
                None => {
                    if f.change != Some(FolderChange::Delete) { imap.run(Cmd::new("SUBSCRIBE ").string(&f.path)).await?; }
                    self.store.folder_done(&f, &f.path)?;
                }
                Some(why) => {
                    self.store.folder_refused(&f)?;
                    self.took_back(super::folder_kept(f.change, f.leaf(), &why));
                }
            }
        }
        if any { self.own.relist = true; self.reload()?; self.store.emit(Event::Changed); }
        Ok(())
    }
    async fn delete(&mut self, imap: &mut Imap, f: &UserFolder) -> Result<Option<String>> {
        let path = if f.was.is_empty() { &f.path } else { &f.was };
        // It may only look empty.
        if self.store.unsteady(self.account.id)? { return Ok(Some(t!("the mail server is still filling its folders").into())); }
        let refused = imap.delete_folder(path, f.kind == Kind::Label && self.own.bridge()).await?;
        if refused.is_none() { imap.run(Cmd::new("UNSUBSCRIBE ").string(path)).await?; }
        Ok(refused)
    }

    /// Look through the folders, as far as this pass goes.
    pub(super) async fn sweep(&mut self, imap: &mut Imap, folders: &[Folder]) -> Result<()> {
        if self.own.labels { return Ok(()); }
        let adrift = !self.store.adrift(self.account.id)?.is_empty();
        if adrift || self.own.swept.is_none_or(|t| t.elapsed() > SWEEP) {
            for f in &self.own.list { if !self.own.queue.contains(&f.id) { self.own.queue.push_back(f.id); } }
            self.own.swept = Some(Instant::now());
        }
        let mut budget = PER_PASS;
        while let Some(id) = self.own.queue.pop_front() {
            let Some(f) = self.own.get(id).cloned() else { continue };
            let name = readable(&f.path, &self.own.style);
            self.shared.check_at(self.account.id, Role::Folder, &name);
            let missed = t!("The folder {name} could not be read");
            let items = if imap.has("CONDSTORE") { "UIDNEXT UIDVALIDITY MESSAGES UNSEEN HIGHESTMODSEQ" } else { "UIDNEXT UIDVALIDITY MESSAGES UNSEEN" };
            let r = match imap.status(&f.path, items).await { Err(Error::Server(_)) if !imap.lost => { self.missed = Some(missed); continue; } r => r? };
            if !r.ok { (self.own.relist, self.missed) = (true, Some(missed)); continue; }
            let now = format!("{:?}", r.data);
            let known = self.own.status.get(&id).is_some_and(|(was, at)| *was == now && (imap.has("CONDSTORE") || at.elapsed() < REVISIT));
            if known && f.last_uid.is_some() { continue; }
            let r = if self.own.tags.contains(&id) { self.visit_label(imap, &f, folders, &mut budget).await } else { self.visit(imap, &f, folders, &mut budget).await };
            match r {
                Ok(true) => if !self.own.early.remove(&id) { self.own.status.insert(id, (now, Instant::now())); },
                Ok(false) => { self.own.queue.push_front(id); break; }
                // One bad folder must not keep the inbox from working.
                Err(Error::Server(e)) => { log::warn!("account {}: a folder could not be read: {e}", self.account.id); (self.own.relist, self.missed) = (true, Some(missed)); }
                Err(e) => return Err(e),
            }
        }
        self.reload()?;
        self.show();
        // There is more, but the inbox comes first.
        if !self.own.queue.is_empty() { self.again = true; return Ok(()); }
        self.own.whole = true;
        self.hunt(imap, folders).await
    }

    /// Read what is new in a folder, newest first. False when the pass has done enough.
    pub(super) async fn visit(&mut self, imap: &mut Imap, f: &Folder, folders: &[Folder], budget: &mut usize) -> Result<bool> {
        let mut selected = imap.select(&f.path).await?;
        let mut last = f.last_uid;
        if f.uid_validity != Some(selected.validity) {
            self.store.reset_folder(f.id, selected.validity)?;
            self.own.skip.remove(&f.id);
            last = None;
        }
        let spam = f.role == Role::Spam;
        let since = if spam { bins::since() } else { now_ms() - i64::from(self.shared.config.sync_days) * 86_400_000 };
        // What is known already is found again however old it is.
        let lost = if last.is_none() { self.store.oldest_lost(f.id)?.filter(|d| *d < since) } else { None };
        let late: Option<HashSet<u32>> = if lost.is_some() { Some(imap.search(Cmd::new(format!("SINCE {}", imap_date(since)))).await?.into_iter().collect()) } else { None };
        let mut uids = match last { None => imap.search(Cmd::new(format!("SINCE {}", imap_date(lost.map_or(since, |d| d - 86_400_000))))).await?, Some(n) => imap.after(&f.path, &mut selected, n).await? };
        uids.retain(|u| last.is_none_or(|l| *u > l) && *u != 0);
        let top = if last.is_none() { selected.next.map_or(0, |n| n.saturating_sub(1)) } else { 0 };
        let newest = uids.last().copied().unwrap_or(0).max(top).max(last.unwrap_or(0));
        let have = self.store.known_uids(f.id)?;
        let skip = self.own.skip.remove(&f.id).unwrap_or_default();
        uids.retain(|u| !have.contains(u) && !skip.contains(u));
        uids.reverse();
        if spam { uids.truncate(bins::MOST); }
        self.own.skip.insert(f.id, skip);
        for chunk in uids.chunks(200) {
            let mut want: BTreeSet<u32> = chunk.iter().copied().collect();
            for i in imap.fetch(&uid_set(chunk), "(UID FLAGS ENVELOPE)").await?.0 {
                let known = match envelope_id(&i) {
                    _ if i.flag("\\Draft") => Adopted::Elsewhere,
                    // Moved here or in a folder that was renamed: no need to download it again.
                    Some(id) if !self.store.is_shared(self.account.id, &id)? => self.store.adopt(self.account.id, &id, f, i.uid(), i.flag("\\Seen"), i.flag("\\Flagged"))?,
                    // Without an id, or several have it: then what is in it decides.
                    _ => Adopted::Unknown,
                };
                if known != Adopted::Unknown { want.remove(&i.uid()); }
                if known == Adopted::Elsewhere { self.own.skip.entry(f.id).or_default().insert(i.uid()); }
                self.changed |= known == Adopted::Here;
            }
            let want: Vec<u32> = want.into_iter().rev().filter(|u| late.as_ref().is_none_or(|l| l.contains(u))).collect();
            for batch in want.chunks(BATCH) {
                if *budget == 0 { return Ok(false); }
                self.download(imap, f, batch, &HashMap::new(), false).await?;
                *budget = budget.saturating_sub(batch.len());
                // One that cannot be delivered is not asked for again and again.
                self.own.skip.entry(f.id).or_default().extend(batch);
                self.show();
                if self.wake.local.load(SeqCst) && self.held < super::DROPS {
                    self.push(imap, folders).await?;
                    // Renamed or deleted here just now.
                    if !spam && self.own.get(f.id).is_none_or(|n| n.path != f.path) { return Ok(false); }
                    if imap.select(&f.path).await?.validity != selected.validity { return Ok(false); }
                }
            }
        }
        self.store.set_folder_progress(f.id, newest)?;
        self.own.skip.remove(&f.id);
        self.follow(imap, f, folders, selected.exists).await?;
        // Numbered anew, and not found again.
        self.store.looked(f.id, now_ms())?;
        match self.store.lost(f.id, now_ms())? { Lost::Waiting => return Ok(true), Lost::Over => self.store.give_up(f.id)?, Lost::None => {} }
        if spam { self.store.drop_unplaced(f.id)?; } else { self.changed |= self.store.unplace(f.id)?; }
        Ok(true)
    }

    /// All that is under a label, by number. What was known before is not asked for again.
    async fn members(&mut self, imap: &mut Imap, f: &Folder) -> Result<(Selected, HashMap<u32, String>)> {
        let now = imap.select(&f.path).await?;
        let (_, mut known) = self.own.tagged.remove(&f.id).filter(|(v, _)| *v == now.validity).unwrap_or_default();
        let uids: HashSet<u32> = if now.exists == Some(0) { HashSet::new() } else { imap.search(Cmd::new("ALL")).await?.into_iter().collect() };
        known.retain(|u, _| uids.contains(u));
        let new: Vec<u32> = uids.into_iter().filter(|u| !known.contains_key(u)).collect();
        for chunk in new.chunks(500) {
            // Drafts are not shown, and without an id there is nothing to know a message by.
            for i in imap.fetch(&uid_set(chunk), "(UID FLAGS ENVELOPE)").await?.0 { known.insert(i.uid(), envelope_id(&i).filter(|_| !i.flag("\\Draft")).unwrap_or_default()); }
        }
        self.own.tagged.insert(f.id, (now.validity, known.clone()));
        Ok((now, known.into_iter().filter(|(_, id)| !id.is_empty()).collect()))
    }
    /// See which messages have a label. They stay where they are. Only one that is nowhere else is kept under it.
    async fn visit_label(&mut self, imap: &mut Imap, f: &Folder, folders: &[Folder], budget: &mut usize) -> Result<bool> {
        let (now, there) = self.members(imap, f).await?;
        if f.uid_validity != Some(now.validity) { self.store.reset_folder(f.id, now.validity)?; }
        let (changed, unknown) = self.store.labelled(f, &there)?;
        self.changed |= changed;
        let mut skip = self.own.skip.remove(&f.id).unwrap_or_default();
        if unknown.iter().any(|u| !skip.contains(u)) {
            let since = now_ms() - i64::from(self.shared.config.sync_days) * 86_400_000;
            let late: HashSet<u32> = imap.search(Cmd::new(format!("SINCE {}", imap_date(since)))).await?.into_iter().collect();
            let mut want: Vec<u32> = unknown.into_iter().filter(|u| late.contains(u) && !skip.contains(u)).collect();
            want.sort_unstable_by(|a, b| b.cmp(a));
            let more = want.len() > *budget;
            want.truncate(*budget);
            *budget -= want.len();
            // What came to the inbox a moment ago is read there first, so that it is announced. What is in a bin is not wanted.
            let (mut soon, mut binned) = (HashMap::new(), HashMap::new());
            if !want.is_empty() { for x in folders { match x.role { Role::Inbox => self.ids_since(imap, x, since, &mut soon).await?, r if bins::is_bin(r) => self.ids_since(imap, x, since, &mut binned).await?, _ => {} } } }
            let late = want.len();
            want.retain(|u| !soon.contains_key(&there[u]));
            if want.len() < late { self.own.early.insert(f.id); }
            skip.extend(&want);
            let alone: Vec<u32> = want.into_iter().filter(|u| !binned.contains_key(&there[u])).collect();
            if imap.select(&f.path).await?.validity != now.validity { return Ok(false); }
            for batch in alone.chunks(BATCH) { self.download(imap, f, batch, &HashMap::new(), false).await?; }
            self.show();
            if more { self.own.skip.insert(f.id, skip); return Ok(false); }
        }
        self.own.skip.insert(f.id, skip);
        self.store.set_folder_progress(f.id, there.keys().copied().max().unwrap_or(0))?;
        self.follow(imap, f, folders, now.exists).await?;
        self.store.looked(f.id, now_ms())?;
        let lost = self.store.lost(f.id, now_ms())?;
        if lost == Lost::Over { self.store.give_up(f.id)?; }
        if lost != Lost::Waiting { self.changed |= self.store.unplace(f.id)?; }
        Ok(true)
    }
    /// Give labels that look like folders to messages of the open folder: a copy into one does it. Taking them off is for later, see `take_off`.
    /// The answer if the server refuses.
    pub(super) async fn tag(&mut self, imap: &mut Imap, set: &str, changes: &[(i64, i64)]) -> Result<Option<String>> {
        for f in changes.iter().filter(|c| c.1 > 0).filter_map(|c| self.own.get(c.0)) {
            let r = imap.run(Cmd::new(format!("UID COPY {set} ")).string(&f.path)).await?;
            if !r.ok { return Ok(Some(r.text)); }
        }
        Ok(None)
    }
    /// Takes this label off these messages, which were seen somewhere else.
    pub(super) async fn untag(&mut self, imap: &mut Imap, f: &Folder, kept: &Kept) -> Result<Option<String>> {
        // One that the list leaves out has no id here.
        let label = self.own.tags.contains(&f.id) || f.id == 0 && !self.own.style.labels.is_empty() && f.path.starts_with(&self.own.style.labels);
        if !self.own.bridge() || !label { return Ok(Some("this server has no safe way to take a label off".into())); }
        let there = self.members(imap, f).await?.1;
        if f.id == 0 { self.own.tagged.remove(&0); }
        imap.unlabel(self.store, f, &there, kept).await
    }

    /// Mail that left its place and that no folder had as something new. Only when no folder has it at all is it deleted here too.
    async fn hunt(&mut self, imap: &mut Imap, folders: &[Folder]) -> Result<()> {
        let mut left = self.store.adrift(self.account.id)?;
        if left.is_empty() || self.own.hunted.is_some_and(|t| t.elapsed() < REVISIT) && self.store.refilling(self.account.id, now_ms())? { return Ok(()); }
        self.own.hunted = None;
        let everywhere: Vec<Folder> = folders.iter().chain(&self.own.list).cloned().collect();
        for f in &everywhere {
            if left.is_empty() { break; }
            let mut found: HashMap<String, u32> = HashMap::new();
            // Where the id alone does not say which one it is, each has to be looked at.
            let mut single = vec![];
            for m in &left { if left.len() <= 5 || mime::is_made_up(&m.message_id) || self.store.is_shared(self.account.id, &m.message_id)? { single.push(m); } }
            let mut opened = if left.len() <= 5 { Ok(()) } else { self.ids_since(imap, f, left.iter().map(|m| m.date).min().unwrap_or(0), &mut found).await };
            for m in &single { found.remove(&m.message_id); }
            if opened.is_ok() {
                let mut r = Ok(());
                for m in &single { match locate(imap, self.store, f, m.id, &m.message_id).await { Ok(Some(at)) => { found.insert(m.message_id.clone(), at.uid); } Ok(None) => {} Err(e) => { r = Err(e); break; } } }
                opened = r;
            }
            match opened {
                Ok(()) => {}
                // Nothing is given up while a folder cannot be read.
                Err(Error::Server(_)) => { self.own.relist = true; return Ok(()); }
                Err(e) => return Err(e),
            }
            for m in &left { if let Some(uid) = found.get(&m.message_id) { self.store.moved_elsewhere(m.id, &Folder { uid_validity: imap.validity, ..f.clone() }, *uid)?; } }
            left.retain(|m| !found.contains_key(&m.message_id));
        }
        // Its new place may only not be filled yet.
        if !left.is_empty() && self.store.refilling(self.account.id, now_ms())? { self.own.hunted = Some(Instant::now()); return Ok(()); }
        for m in left { self.store.removed_elsewhere(m.id)?; }
        self.changed = true;
        self.show();
        Ok(())
    }
    async fn ids_since(&self, imap: &mut Imap, f: &Folder, date: i64, found: &mut HashMap<String, u32>) -> Result<()> {
        imap.enter(&f.path).await?;
        // The server goes by when it got the message, we by when it says it was sent.
        let uids = imap.search(Cmd::new(format!("SINCE {}", imap_date(date - 7 * 86_400_000)))).await?;
        for chunk in uids.chunks(500) { for i in imap.fetch(&uid_set(chunk), "(UID ENVELOPE)").await?.0 { if let Some(id) = envelope_id(&i) { found.insert(id, i.uid()); } } }
        Ok(())
    }

    /// Gmail's labels of messages in `folder`, as they came along with the flags.
    pub(super) fn follow_labels(&mut self, folder: &Folder, items: &[Item], here: &[ugot_core::actions::PlacedMessage]) -> Result<()> {
        let paths: HashMap<&str, i64> = self.own.list.iter().map(|f| (f.path.as_str(), f.id)).collect();
        let mut now: HashMap<u32, BTreeSet<i64>> = HashMap::new();
        for i in items {
            let Some(labels) = i.get("X-GM-LABELS") else { continue };
            let mut set = BTreeSet::new();
            for l in labels.list() {
                let l = l.text();
                match paths.get(l.as_ref()) {
                    Some(id) => { set.insert(*id); }
                    // Made a moment ago, or hidden from mail apps: worth one look.
                    None if !l.starts_with('\\') => if self.own.strangers.insert(l.into_owned()) { self.own.relist = true; self.again = true; },
                    None => {}
                }
            }
            now.insert(i.uid(), set);
        }
        let had = self.store.labels_of(folder.id)?;
        for m in here {
            let Some(set) = now.get(&m.uid) else { continue };
            if had.get(&m.id).map_or(!set.is_empty(), |h| h != set) { self.store.set_filed(m.id, set)?; self.changed = true; }
        }
        Ok(())
    }

    /// Give and take labels, all of the open folder. The answer if the server refuses.
    pub(super) async fn store_labels(&self, imap: &mut Imap, set: &str, changes: &[(i64, i64)]) -> Result<Option<String>> {
        for sign in [1, -1] {
            let names: Vec<&str> = changes.iter().filter(|c| c.1 == sign).filter_map(|c| self.own.get(c.0)).map(|f| f.path.as_str()).collect();
            if names.is_empty() { continue; }
            let mut cmd = Cmd::new(format!("UID STORE {set} {}X-GM-LABELS.SILENT (", if sign > 0 { '+' } else { '-' }));
            for (i, n) in names.iter().enumerate() { if i > 0 { cmd = cmd.raw(" "); } cmd = cmd.string(n); }
            let r = imap.run(cmd.raw(")")).await?;
            if !r.ok { return Ok(Some(r.text)); }
        }
        Ok(None)
    }
}

/// Folders with a job of their own that are not the user's. Those that the server marks are known by the mark.
const NOT_YOURS: &[&str] = &["drafts", "draft", "borradores", "junk", "junk email", "junk e-mail", "junk mail", "spam", "bulk mail", "correo no deseado", "correo basura", "outbox", "bandeja de salida", "conversation history", "historial de conversaciones", "sync issues", "problemas de sincronización", "templates"];
/// What Outlook keeps in folders besides mail.
const OUTLOOK: &[&str] = &["calendar", "calendario", "contacts", "contactos", "tasks", "tareas", "notes", "notas", "journal", "diario", "rss feeds", "rss subscriptions", "fuentes rss", "suggested contacts", "files", "archivos"];

/// The user's own folders, and how this server writes names.
fn yours(list: &[ListEntry], taken: &[&str], outlook: bool, bridge: bool) -> (FolderStyle, Vec<FoundFolder>) {
    let inbox = |l: &ListEntry| l.path.eq_ignore_ascii_case("INBOX");
    // Servers without levels do not tell a delimiter.
    let delimiter = list.iter().map(|l| l.delimiter.as_str()).find(|d| !d.is_empty()).unwrap_or("/").to_string();
    let start = format!("INBOX{delimiter}");
    let within = |p: &str, parent: &str| p.len() > parent.len() && p.get(..parent.len()).is_some_and(|s| s.eq_ignore_ascii_case(parent)) && p[parent.len()..].starts_with(&delimiter);
    let nested = list.iter().any(|l| within(&l.path, "INBOX")) && list.iter().all(|l| inbox(l) || within(&l.path, "INBOX"));
    // Proton Mail Bridge keeps folders and labels apart, and takes new ones only inside one of the two. On any other server the same names mean nothing.
    let style = FolderStyle { prefix: if nested { start } else if bridge { format!("Folders{delimiter}") } else { String::new() }, labels: if bridge { format!("Labels{delimiter}") } else { String::new() }, delimiter: delimiter.clone() };
    let top = |l: &ListEntry| { let p = if nested { l.path.get(style.prefix.len()..).unwrap_or(&l.path) } else { &l.path }; !p.contains(&style.delimiter) };
    let marked = |l: &ListEntry| ["\\All", "\\Junk", "\\Drafts", "\\Important", "\\Flagged", "\\Trash", "\\Sent", "\\Archive"].iter().any(|f| l.has(f));
    let other = |l: &ListEntry| {
        let name = ugot_core::folders::decode(l.name()).to_lowercase();
        marked(l) || top(l) && (NOT_YOURS.contains(&name.as_str()) || outlook && OUTLOOK.contains(&name.as_str()) || matches!(name.as_str(), "[gmail]" | "[google mail]"))
    };
    // What is inside a bin, a junk folder or [Gmail] belongs to it. Archive and Sent can well have folders of the user inside.
    let closed: Vec<&str> = list.iter().filter(|l| other(l) && !l.has("\\Archive") && !l.has("\\Sent") && !l.has("\\All")).map(|l| l.path.as_str())
        .chain(list.iter().filter(|l| taken.contains(&l.path.as_str()) && ["trash", "deleted items", "deleted messages", "deleted", "bin", "papelera", "elementos eliminados"].contains(&l.name().to_lowercase().as_str())).map(|l| l.path.as_str())).collect();
    let mut found: Vec<FoundFolder> = vec![];
    for l in list {
        if inbox(l) || l.has("\\Noselect") || l.has("\\NonExistent") || taken.contains(&l.path.as_str()) || other(l) || closed.iter().any(|c| within(&l.path, c)) { continue; }
        if let Some(label) = l.path.strip_prefix(style.labels.as_str()).filter(|_| bridge) {
            found.push(FoundFolder { path: l.path.clone(), name: readable(label, &FolderStyle { delimiter: delimiter.clone(), ..Default::default() }), kind: Kind::Label });
            continue;
        }
        // Beside those two are only folders that Bridge fills itself. What is to be sent later can be neither moved nor changed from
        // here, and comes to Sent on its own. What Bridge has recovered is nowhere else, so that is shown.
        if bridge && !within(&l.path, "Folders") {
            if top(l) && l.path == "Recovered Messages" { found.push(FoundFolder { path: l.path.clone(), name: l.path.clone(), kind: Kind::Closed }); }
            continue;
        }
        let mut name = readable(&l.path, &style);
        // Folders inside the inbox are shown beside it.
        if let Some(short) = name.get(..6).filter(|s| s.eq_ignore_ascii_case("INBOX/")).map(|_| name[6..].to_string()) {
            if !short.is_empty() && !list.iter().any(|o| readable(&o.path, &style).eq_ignore_ascii_case(&short)) { name = short; }
        }
        found.push(FoundFolder { path: l.path.clone(), name, kind: Kind::Folder });
    }
    (style, found)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn list(entries: &[(&str, &str)], delimiter: &str) -> Vec<ListEntry> { entries.iter().map(|(p, f)| ListEntry { path: p.to_string(), delimiter: delimiter.into(), flags: f.split_whitespace().map(Into::into).collect() }).collect() }
    fn names(v: Vec<FoundFolder>) -> Vec<String> { v.into_iter().map(|f| f.name).collect() }

    #[test]
    fn finds_what_the_user_made_and_nothing_else() {
        let gmail = list(&[("INBOX", ""), ("Clients", ""), ("Clients/A&APE-o", ""), ("Notes", ""), ("[Gmail]", "\\Noselect"), ("[Gmail]/All Mail", "\\All"), ("[Gmail]/Important", "\\Important"), ("[Gmail]/Odd", ""), ("[Gmail]/Trash", "\\Trash")], "/");
        assert_eq!(names(yours(&gmail, &["[Gmail]/All Mail"], false, false).1), ["Clients", "Clients/Año", "Notes"]);
        let outlook = list(&[("Inbox", ""), ("Inbox/Family", ""), ("Archive", ""), ("Archive/2024", ""), ("Drafts", "\\Drafts"), ("Junk", "\\Junk"), ("Junk/x", ""), ("Deleted", ""), ("Deleted/Old", ""), ("Notes", ""), ("Conversation History", ""), ("Travel", ""), ("Travel/Notes", "")], "/");
        let (style, found) = yours(&outlook, &["Inbox", "Archive", "Deleted"], true, false);
        assert_eq!((style.prefix.as_str(), names(found)), ("", ["Family", "Archive/2024", "Travel", "Travel/Notes"].map(String::from).to_vec()));
        let dots = list(&[("INBOX", ""), ("INBOX.Sent", "\\Sent"), ("INBOX.Work", "\\HasChildren"), ("INBOX.Work.A/B", ""), ("INBOX.Gone", "\\NonExistent"), ("INBOX.spam", "")], ".");
        let (style, found) = yours(&dots, &["INBOX", "INBOX.Sent"], false, false);
        assert_eq!((style, names(found)), (FolderStyle { delimiter: ".".into(), prefix: "INBOX.".into(), labels: "".into() }, vec!["Work".into(), "Work/A∕B".into()]));
        // As Proton Mail Bridge lists them. A new folder has to go into "Folders".
        let bridge = list(&[("INBOX", "\\Noinferiors"), ("Sent", "\\Sent"), ("Archive", "\\Archive"), ("All Mail", "\\All"), ("Starred", "\\Flagged"), ("Folders", "\\Noselect"), ("Folders/Work", ""), ("Folders/Work/A", ""), ("Labels", "\\Noselect"), ("Labels/Blue", ""), ("Scheduled", ""), ("Folders/Scheduled", ""), ("Recovered Messages", "")], "/");
        let (style, found) = yours(&bridge, &["INBOX", "Sent", "Archive"], false, true);
        assert_eq!(found.iter().map(|f| (f.name.as_str(), f.kind)).collect::<Vec<_>>(), [("Work", Kind::Folder), ("Work/A", Kind::Folder), ("Blue", Kind::Label), ("Scheduled", Kind::Folder), ("Recovered Messages", Kind::Closed)]);
        assert_eq!((style.prefix.as_str(), style.labels.as_str()), ("Folders/", "Labels/"));
        // Elsewhere all of them are folders.
        let (style, found) = yours(&bridge, &["INBOX", "Sent", "Archive"], false, false);
        assert!(style.labels.is_empty() && found.iter().all(|f| f.kind == Kind::Folder) && found.iter().any(|f| f.name == "Labels/Blue"));
        // The same name inside and outside the inbox stays apart.
        assert_eq!(names(yours(&list(&[("INBOX", ""), ("INBOX/A", ""), ("A", "")], "/"), &[], false, false).1), ["INBOX/A", "A"]);
    }
}
