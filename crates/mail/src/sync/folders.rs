//! The user's own folders on an IMAP server, and Gmail's labels.
//!
//! Folders are read after the inbox, a bounded amount per pass, and only when
//! STATUS says that something is new. Labels need no reading of their own:
//! `follow` gets them along with the flags of messages it knows.

use super::*;
use ugot_core::{folders::{readable, Adopted, FolderStyle, FoundFolder}, FolderChange, UserFolder};
use std::collections::{BTreeSet, HashSet, VecDeque};

/// Messages downloaded from folders before the inbox gets its turn again.
const PER_PASS: usize = 300;
const LIST_AGAIN: Duration = Duration::from_secs(60);
/// Shorter than [`POLL`], so that every rest is followed by a look at the folders.
const SWEEP: Duration = Duration::from_secs(100);
/// STATUS does not tell of every changed flag unless the server has CONDSTORE.
const REVISIT: Duration = Duration::from_secs(10 * 60);

#[derive(Default)]
pub struct Own {
    pub list: Vec<Folder>,
    pub labels: bool,
    listed: Option<Instant>,
    relist: bool,
    swept: Option<Instant>,
    queue: VecDeque<i64>,
    status: HashMap<i64, (String, Instant)>,
    /// Looked at and left out: drafts, and copies of what is shown elsewhere.
    skip: HashMap<i64, HashSet<u32>>,
    strangers: HashSet<String>,
}
impl Own {
    pub fn get(&self, id: i64) -> Option<&Folder> { self.list.iter().find(|f| f.id == id) }
    /// Mail without a place may still turn up in a folder.
    pub fn unsettled(&self) -> bool { !self.labels && (self.swept.is_none() || !self.queue.is_empty()) }
    /// A folder is not as we thought.
    pub fn look_again(&mut self) { self.relist = true; }
}

impl Worker<'_> {
    fn reload(&mut self) -> Result<()> { self.own.list = self.store.synced_folders(self.account.id)?; Ok(()) }

    /// Says what the server refused, where the user sees it.
    pub(super) fn took_back(&self, text: String) { self.store.emit(Event::Refused { account_id: self.account.id, text }); }

    /// Learn which folders there are.
    pub(super) async fn arrange(&mut self, imap: &mut Imap, folders: &[Folder]) -> Result<()> {
        self.push_folders(imap, false).await?;
        if self.wake.asked() { (self.own.relist, self.own.swept, self.junked) = (true, None, None); }
        if self.own.relist || self.own.listed.is_none_or(|t| t.elapsed() > LIST_AGAIN) {
            let list = imap.list().await?;
            let taken: Vec<&str> = folders.iter().map(|f| f.path.as_str()).collect();
            let (style, found) = yours(&list, &taken, self.account.provider == ugot_core::Provider::Microsoft);
            self.own.labels = imap.has("X-GM-EXT-1");
            self.store.set_folder_style(self.account.id, &style, self.own.labels)?;
            // New folders are read at once.
            if self.store.found_folders(self.account.id, &found)? { self.own.swept = None; }
            (self.own.relist, self.own.listed) = (false, Some(Instant::now()));
        }
        self.reload()
    }

    /// Make, rename and delete folders as was done here. Deletions wait until the mail has left.
    pub(super) async fn push_folders(&mut self, imap: &mut Imap, deletions: bool) -> Result<()> {
        let mut any = false;
        // Asked anew each time, because a rename changes the paths of what is inside.
        while let Some(f) = self.store.folder_changes(self.account.id)?.into_iter().find(|f| deletions || f.change != Some(FolderChange::Delete)) {
            any = true;
            let refused = match f.change {
                Some(FolderChange::Create) => {
                    let r = imap.run(Cmd::new("CREATE ").string(&f.path)).await?;
                    if r.ok || r.code("ALREADYEXISTS").is_some() { None } else { Some(("create", r.text)) }
                }
                Some(FolderChange::Rename) => {
                    // Not every server renames the folder that is open.
                    imap.select("INBOX").await?;
                    let r = imap.run(Cmd::new("RENAME ").string(&f.was).raw(" ").string(&f.path)).await?;
                    if r.ok { None } else { Some(("rename the folder to", r.text)) }
                }
                _ => self.delete(imap, &f).await?.map(|why| ("delete", why)),
            };
            match refused {
                None => {
                    if f.change != Some(FolderChange::Delete) { imap.run(Cmd::new("SUBSCRIBE ").string(&f.path)).await?; }
                    self.store.folder_done(&f, &f.path)?;
                }
                Some((what, why)) => {
                    self.store.folder_refused(&f)?;
                    self.took_back(format!("The mail server did not {what} {}: {}", f.leaf(), crate::one_line(&why, 200)));
                }
            }
        }
        if any { self.own.relist = true; self.reload()?; self.store.emit(Event::Changed); }
        Ok(())
    }
    async fn delete(&mut self, imap: &mut Imap, f: &UserFolder) -> Result<Option<String>> {
        let path = if f.was.is_empty() { &f.path } else { &f.was };
        if !self.own.labels && !imap.has("X-GM-EXT-1") {
            // Older mail than Ugot loads, or mail that came a moment ago, must not go with it.
            match imap.select(path).await {
                Ok(s) if s.exists > 0 => return Ok(Some("there is mail in it that Ugot does not show".into())),
                Ok(_) => {}
                Err(Error::Server(_)) => return Ok(None),
                Err(e) => return Err(e),
            }
        }
        imap.select("INBOX").await?;
        let r = imap.run(Cmd::new("DELETE ").string(path)).await?;
        if r.ok || r.code("NONEXISTENT").is_some() { imap.run(Cmd::new("UNSUBSCRIBE ").string(path)).await?; return Ok(None); }
        Ok(Some(r.text))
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
            let items = if imap.has("CONDSTORE") { "UIDNEXT UIDVALIDITY MESSAGES UNSEEN HIGHESTMODSEQ" } else { "UIDNEXT UIDVALIDITY MESSAGES UNSEEN" };
            let r = imap.run(Cmd::new("STATUS ").string(&f.path).raw(&format!(" ({items})"))).await?;
            if !r.ok { self.own.relist = true; continue; }
            let now = format!("{:?}", r.data);
            let known = self.own.status.get(&id).is_some_and(|(was, at)| *was == now && (imap.has("CONDSTORE") || at.elapsed() < REVISIT));
            if known && f.last_uid.is_some() { continue; }
            match self.visit(imap, &f, folders, &mut budget).await {
                Ok(true) => { self.own.status.insert(id, (now, Instant::now())); }
                Ok(false) => { self.own.queue.push_front(id); break; }
                // One bad folder must not keep the inbox from working.
                Err(Error::Server(e)) => { log::warn!("account {}: a folder could not be read: {e}", self.account.id); self.own.relist = true; }
                Err(e) => return Err(e),
            }
        }
        self.reload()?;
        self.show();
        // There is more, but the inbox comes first.
        if !self.own.queue.is_empty() { self.again = true; return Ok(()); }
        self.hunt(imap, folders).await
    }

    /// Read what is new in a folder, newest first. False when the pass has done enough.
    pub(super) async fn visit(&mut self, imap: &mut Imap, f: &Folder, folders: &[Folder], budget: &mut usize) -> Result<bool> {
        let selected = imap.select(&f.path).await?;
        let mut last = f.last_uid;
        if f.uid_validity != Some(selected.validity) {
            self.store.reset_folder(f.id, selected.validity)?;
            self.own.skip.remove(&f.id);
            last = None;
        }
        let spam = f.role == Role::Spam;
        let since = if spam { bins::since() } else { now_ms() - i64::from(self.shared.config.sync_days) * 86_400_000 };
        let mut uids = imap.search(Cmd::new(last.map_or_else(|| format!("SINCE {}", imap_date(since)), |n| format!("UID {}:*", n.saturating_add(1))))).await?;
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
                    Some(id) => self.store.adopt(self.account.id, &id, f, i.uid(), i.flag("\\Seen"), i.flag("\\Flagged"))?,
                    None => Adopted::Unknown,
                };
                if known != Adopted::Unknown { want.remove(&i.uid()); }
                if known == Adopted::Elsewhere { self.own.skip.entry(f.id).or_default().insert(i.uid()); }
                self.changed |= known == Adopted::Here;
            }
            let want: Vec<u32> = want.into_iter().rev().collect();
            for batch in want.chunks(BATCH) {
                if *budget == 0 { return Ok(false); }
                self.download(imap, f, batch, &HashMap::new(), false).await?;
                *budget = budget.saturating_sub(batch.len());
                // One that cannot be delivered is not asked for again and again.
                self.own.skip.entry(f.id).or_default().extend(batch);
                self.show();
                if self.wake.local.load(SeqCst) {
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
        if spam { self.store.drop_unplaced(f.id)?; } else { self.changed |= self.store.unplace(f.id)?; }
        Ok(true)
    }

    /// Mail that left its place and that no folder had as something new. Only when no folder has it at all is it deleted here too.
    async fn hunt(&mut self, imap: &mut Imap, folders: &[Folder]) -> Result<()> {
        let mut left = self.store.adrift(self.account.id)?;
        if left.is_empty() { return Ok(()); }
        let everywhere: Vec<Folder> = folders.iter().chain(&self.own.list).cloned().collect();
        for f in &everywhere {
            if left.is_empty() { break; }
            let mut found: HashMap<String, u32> = HashMap::new();
            let opened = if left.len() <= 5 {
                let mut r = Ok(());
                for m in &left { match locate(imap, f, &m.message_id).await { Ok(Some(uid)) => { found.insert(m.message_id.clone(), uid); } Ok(None) => {} Err(e) => { r = Err(e); break; } } }
                r
            } else { self.ids_since(imap, f, left.iter().map(|m| m.date).min().unwrap_or(0), &mut found).await };
            match opened {
                Ok(()) => {}
                // Nothing is given up while a folder cannot be read.
                Err(Error::Server(_)) => { self.own.relist = true; return Ok(()); }
                Err(e) => return Err(e),
            }
            for m in &left { if let Some(uid) = found.get(&m.message_id) { self.store.moved_elsewhere(m.id, f, *uid)?; } }
            left.retain(|m| !found.contains_key(&m.message_id));
        }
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
fn yours(list: &[ListEntry], taken: &[&str], outlook: bool) -> (FolderStyle, Vec<FoundFolder>) {
    let inbox = |l: &ListEntry| l.path.eq_ignore_ascii_case("INBOX");
    // Servers without levels do not tell a delimiter.
    let delimiter = list.iter().map(|l| l.delimiter.as_str()).find(|d| !d.is_empty()).unwrap_or("/").to_string();
    let start = format!("INBOX{delimiter}");
    let within = |p: &str, parent: &str| p.len() > parent.len() && p.get(..parent.len()).is_some_and(|s| s.eq_ignore_ascii_case(parent)) && p[parent.len()..].starts_with(&delimiter);
    let nested = list.iter().any(|l| within(&l.path, "INBOX")) && list.iter().all(|l| inbox(l) || within(&l.path, "INBOX"));
    let style = FolderStyle { prefix: if nested { start } else { String::new() }, delimiter: delimiter.clone() };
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
        let mut name = readable(&l.path, &style);
        // Folders inside the inbox are shown beside it.
        if let Some(short) = name.get(..6).filter(|s| s.eq_ignore_ascii_case("INBOX/")).map(|_| name[6..].to_string()) {
            if !short.is_empty() && !list.iter().any(|o| readable(&o.path, &style).eq_ignore_ascii_case(&short)) { name = short; }
        }
        found.push(FoundFolder { path: l.path.clone(), name });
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
        assert_eq!(names(yours(&gmail, &["[Gmail]/All Mail"], false).1), ["Clients", "Clients/Año", "Notes"]);
        let outlook = list(&[("Inbox", ""), ("Inbox/Family", ""), ("Archive", ""), ("Archive/2024", ""), ("Drafts", "\\Drafts"), ("Junk", "\\Junk"), ("Junk/x", ""), ("Deleted", ""), ("Deleted/Old", ""), ("Notes", ""), ("Conversation History", ""), ("Travel", ""), ("Travel/Notes", "")], "/");
        let (style, found) = yours(&outlook, &["Inbox", "Archive", "Deleted"], true);
        assert_eq!((style.prefix.as_str(), names(found)), ("", ["Family", "Archive/2024", "Travel", "Travel/Notes"].map(String::from).to_vec()));
        let dots = list(&[("INBOX", ""), ("INBOX.Sent", "\\Sent"), ("INBOX.Work", "\\HasChildren"), ("INBOX.Work.A/B", ""), ("INBOX.Gone", "\\NonExistent"), ("INBOX.spam", "")], ".");
        let (style, found) = yours(&dots, &["INBOX", "INBOX.Sent"], false);
        assert_eq!((style, names(found)), (FolderStyle { delimiter: ".".into(), prefix: "INBOX.".into() }, vec!["Work".into(), "Work/A∕B".into()]));
        // The same name inside and outside the inbox stays apart.
        assert_eq!(names(yours(&list(&[("INBOX", ""), ("INBOX/A", ""), ("A", "")], "/"), &[], false).1), ["INBOX/A", "A"]);
    }
}
