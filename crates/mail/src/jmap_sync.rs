//! Keeping one account in step with a JMAP server, and sending through it.
//!
//! The same message can be on the server more than once, for example sent and
//! received by the same person, but it is one row here. The row's `uid` tells
//! which copy it follows, see [`number`].

use crate::{jmap::{boxes, Answer, Events, Jmap, Scheme}, mime, sync::{Wake, MAX_SOURCE}, Error, Result, Shared};
use base64::{prelude::BASE64_STANDARD, Engine as _};
mod folders;

use ugot_core::{actions::{valid_email, Copying, DirtyMessage}, now_ms, Account, AccountStatus, Attachment, Event, Folder, Role, Store};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{collections::{BTreeSet, HashMap, HashSet}, sync::atomic::Ordering::SeqCst, time::{Duration, Instant}};
use tokio::time::sleep;

const BATCH: usize = 25;
/// With the server telling us about changes, this is only for the case that it forgets to.
const RARELY: Duration = Duration::from_secs(600);

/// A stand-in for the UID that servers without numbers do not give.
pub fn number(remote_id: &str) -> u32 { let h = Sha256::digest(remote_id); u32::from_be_bytes([h[0], h[1], h[2], h[3]]).max(1) }

/// Returns only when the connection is lost.
pub async fn session(shared: &Shared, account: &Account, wake: &Wake, passes: &mut usize) -> Result<std::convert::Infallible> {
    let jmap = shared.jmap(account).await?;
    let mut w = Worker { shared, store: &shared.store, account, days: shared.config.sync_days, wake, jmap: &jmap, folders: vec![], own: vec![], tried: HashSet::new(), again: false, changed: false, notice: None, state_key: format!("jmap_state:{}", account.id), own_key: format!("jmap_own:{}", account.id) };
    w.folders().await?;
    let mut events: Option<Events> = None;
    let mut tried: Option<Instant> = None;
    loop {
        shared.check_begins(account.id);
        if events.is_none() && tried.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) { events = jmap.listen().await; tried = Some(Instant::now()); }
        w.pass().await?;
        *passes += 1;
        wake.served();
        shared.store.prune()?;
        shared.store.set_account_status(account.id, AccountStatus::Ok, w.notice.as_deref())?;
        shared.received(account.id);
        if std::mem::take(&mut w.changed) { shared.store.emit(Event::Changed); }
        // There is more to read in the user's mailboxes.
        if std::mem::take(&mut w.again) { continue; }
        shared.check_done(account.id, w.notice.clone());
        let rest = if events.is_some() { RARELY } else { shared.services.pace.poll };
        let alive = || shared.heard(account.id);
        let heard = async { match &mut events { Some(e) => e.changed(alive).await, None => std::future::pending().await } };
        let alive = tokio::select! { _ = wake.notified() => true, alive = heard => alive, _ = sleep(rest) => true };
        if !alive { events = None; }
    }
}

struct Worker<'a> { shared: &'a Shared, store: &'a Store, account: &'a Account, days: u32, wake: &'a Wake, jmap: &'a Jmap, folders: Vec<Folder>, own: Vec<Folder>, tried: HashSet<String>, again: bool, changed: bool, notice: Option<String>, state_key: String, own_key: String }

/// Where a message is and how it is marked, as the server has it.
struct Seen { id: String, role: Option<Role>, seen: bool, flagged: bool, draft: bool, /// The mailboxes of the user it is in.
    filed: BTreeSet<i64> }

pub fn strings(v: &Value) -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|s| s.as_str().map(Into::into)).collect() }
pub fn text(v: &Value) -> Result<String> { v.as_str().map(Into::into).ok_or_else(|| Error::Server(t!("the server gave an incomplete answer").into())) }
pub fn said(a: Answer) -> Result<Value> { a.map_err(|e| Error::Server(t!("the server could not do this: {e}"))) }
/// What Ugot itself has changed since its last look, or it would take that for the doing of another app.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Since { /// The state of that look. After the next one all of this is over.
    look: String, /// Up to here there was nothing but Ugot's own changes.
    ours: String, /// Messages that Ugot has moved, and the state right after. It was where Ugot put it then, whatever others did to other mail before.
    moved: Vec<(String, String)> }

impl Worker<'_> {
    async fn pass(&mut self) -> Result<()> {
        self.notice = None;
        self.arrange().await?;
        let state: Option<String> = self.store.setting(&self.state_key)?.flatten();
        // Folders are new after a change of servers, and then an old state means nothing.
        let state = state.filter(|_| self.folder(Role::Inbox).last_uid.is_some());
        match state {
            None => { self.store.set_account_status(self.account.id, AccountStatus::Syncing, None)?; self.read_all().await?; self.push().await?; }
            Some(s) => {
                self.push().await?;
                if !self.follow(s).await? { self.read_all().await?; }
            }
        }
        self.fill().await
    }

    fn folder(&self, role: Role) -> &Folder { self.folders.iter().find(|f| f.role == role).expect("all four were found") }

    fn spam(&self) -> Option<&Folder> { self.folders.iter().find(|f| f.role == Role::Spam) }

    /// Where a message with these mailboxes is shown.
    fn place(&self, s: &Seen) -> Option<&Folder> { match s.role? { Role::Folder => { let f = s.filed.first()?; self.own.iter().find(|x| x.id == *f) } r => Some(self.folder(r)) } }

    /// The four mailboxes, found or created, and the junk if there is one.
    async fn folders(&mut self) -> Result<()> {
        let list = self.jmap.one("Mailbox/get", json!({ "ids": null, "properties": ["id", "name", "role", "parentId"] })).await?;
        let list = list["list"].as_array().cloned().unwrap_or_default();
        for f in self.store.folders(self.account.id)? {
            if !list.iter().any(|m| m["id"] == f.path.as_str()) { self.store.forget_folder(f.id)?; }
        }
        for role in [Role::Inbox, Role::Sent, Role::Trash, Role::Archive] {
            let known = self.store.folders(self.account.id)?;
            if known.iter().any(|f| f.role == role) { continue; }
            let free = |m: &&Value| !known.iter().any(|f| m["id"] == f.path.as_str());
            let name = match role { Role::Inbox => "Inbox", Role::Sent => "Sent", Role::Trash => "Trash", _ => "Archive" };
            let found = list.iter().find(|m| m["role"] == role.as_str()).or_else(|| list.iter().filter(free).find(|m| m["role"].is_null() && m["parentId"].is_null() && m["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name))));
            let id = match found {
                Some(m) => text(&m["id"])?,
                None => {
                    // Not every server lets an app give a mailbox its purpose.
                    let make = async |v: Value| Ok::<_, Error>(self.jmap.one("Mailbox/set", json!({ "create": { "m": v } })).await?["created"]["m"]["id"].as_str().map(String::from));
                    let made = match make(json!({ "name": name, "role": role.as_str() })).await? { Some(id) => Some(id), None => make(json!({ "name": name })).await? };
                    made.ok_or_else(|| Error::Server(t!("Could not create the folder {name}")))?
                }
            };
            self.store.add_folder(self.account.id, &id, role)?;
        }
        let known = self.store.folders(self.account.id)?;
        if !known.iter().any(|f| f.role == Role::Spam) {
            let named = |m: &&Value| m["role"].is_null() && m["parentId"].is_null() && m["name"].as_str().is_some_and(|n| ["junk", "spam", "junk mail"].iter().any(|x| n.eq_ignore_ascii_case(x)));
            if let Some(m) = list.iter().find(|m| m["role"] == "junk").or_else(|| list.iter().find(named)) { self.store.add_folder(self.account.id, &text(&m["id"])?, Role::Spam)?; }
        }
        self.folders = self.store.folders(self.account.id)?;
        if Role::NEEDED.iter().all(|r| self.folders.iter().any(|f| f.role == *r)) { Ok(()) } else { Err(Error::Server(t!("a mail folder is missing").into())) }
    }

    fn look(&self, v: &Value) -> Option<Seen> {
        let within = |r: Role| self.folders.iter().any(|f| f.role == r && v["mailboxIds"][f.path.as_str()] == true);
        let key = |k: &str| v["keywords"][k] == true;
        // In the inbox and elsewhere means that it still wants attention.
        let role = [Role::Inbox, Role::Trash, Role::Spam, Role::Sent, Role::Archive].into_iter().find(|r| within(*r));
        let filed: BTreeSet<i64> = self.own.iter().filter(|f| v["mailboxIds"][f.path.as_str()] == true).map(|f| f.id).collect();
        let role = role.or((!filed.is_empty()).then_some(Role::Folder));
        Some(Seen { id: v["id"].as_str()?.into(), role, seen: key("$seen"), flagged: key("$flagged"), draft: key("$draft"), filed })
    }

    // ----------------------------------------------------------------- pull

    /// Everything there is, for the first time or when the server cannot say what changed.
    async fn read_all(&mut self) -> Result<()> {
        // Taken first, so whatever changes meanwhile is seen again afterwards.
        let state = text(&self.jmap.one("Email/get", json!({ "ids": [], "properties": ["id"] })).await?["state"])?;
        let window = now_ms() - i64::from(self.days) * 86_400_000;
        // Mail kept from before a change of servers has to find its place again.
        let since = self.store.oldest_unplaced(self.account.id)?.map_or(window, |d| (d - 86_400_000).min(window));
        let mut ids = vec![];
        for role in [Role::Inbox, Role::Sent, Role::Archive] { for id in self.query(&self.folder(role).path, since).await? { if !ids.contains(&id) { ids.push(id); } } }

        // What is known already may have been changed, moved or deleted.
        let known = self.store.remote(self.account.id)?;
        let binned: Vec<String> = self.query(&self.folder(Role::Trash).path, since).await?.into_iter().filter(|id| !known.contains_key(id)).collect();
        self.also(&binned).await?;
        let here: Vec<String> = known.iter().filter(|(_, m)| m.is_some()).map(|(id, _)| id.clone()).collect();
        for chunk in here.chunks(self.jmap.max_get) {
            let (list, gone) = self.get(chunk).await?;
            for s in list { self.apply(&s).await?; }
            for id in gone { self.lost(&id).await?; }
        }
        ids.retain(|id| known.get(id).is_none_or(Option::is_none));
        self.shared.fetching(self.account.id, 0, ids.len());
        for (n, some) in ids.chunks(BATCH).enumerate() { self.download(some, |_| false).await?; self.shared.fetching(self.account.id, (n * BATCH + some.len()).min(ids.len()), ids.len()); }
        // Of what is new here one may be in the bin as well.
        if !ids.is_empty() { self.also(&binned).await?; }
        self.store.set_setting(&self.state_key, &Some(state))?;
        let inbox = self.folder(Role::Inbox).id;
        self.store.set_folder_progress(inbox, 1)?;
        self.folders = self.store.folders(self.account.id)?;
        self.changed = true;
        Ok(())
    }

    /// Newest first.
    async fn query(&self, mailbox: &str, since: i64) -> Result<Vec<String>> {
        let after = mail_parser::DateTime::from_timestamp(since.max(0) / 1000).to_rfc3339();
        let after = after.replace("+00:00", "Z");
        'again: for _ in 0..5 {
            let (mut ids, mut state) = (Vec::<String>::new(), None);
            loop {
                let v = self.jmap.one("Email/query", json!({ "filter": { "inMailbox": mailbox, "after": after }, "sort": [{ "property": "receivedAt", "isAscending": false }], "position": ids.len(), "limit": 500 })).await?;
                // Something came or went between two pages, so the positions have shifted.
                if state.get_or_insert_with(|| v["queryState"].clone()) != &v["queryState"] { continue 'again; }
                let page = strings(&v["ids"]);
                if page.is_empty() { return Ok(ids); }
                ids.extend(page);
                if ids.len() > 1_000_000 { return Err(Error::Server(t!("the server sent more than Ugot accepts").into())); }
            }
        }
        Err(Error::Server(t!("the mailbox is changing too fast to read").into()))
    }

    /// What changed since `state`. False when the server cannot say.
    async fn follow(&mut self, mut state: String) -> Result<bool> {
        for _ in 0..1000 {
            let [v] = self.jmap.call([("Email/changes", json!({ "sinceState": state, "maxChanges": self.jmap.max_get }))]).await?;
            let v = match v { Err(e) if e == "cannotCalculateChanges" => return Ok(false), v => said(v)? };
            let (created, updated, destroyed) = (strings(&v["created"]), strings(&v["updated"]), strings(&v["destroyed"]));
            let known = self.store.remote(self.account.id)?;
            let mut new = vec![];
            for chunk in [created.clone(), updated].concat().chunks(self.jmap.max_get) {
                let (list, gone) = self.get(chunk).await?;
                self.also(&list.iter().filter(|s| s.role == Some(Role::Trash) && !known.contains_key(&s.id)).map(|s| s.id.clone()).collect::<Vec<_>>()).await?;
                for s in list {
                    if known.get(&s.id).copied().flatten().is_some() { self.apply(&s).await?; }
                    else if !s.draft && matches!(s.role, Some(Role::Inbox | Role::Sent | Role::Archive | Role::Folder | Role::Spam)) { new.push(s.id); }
                }
                for id in gone { self.lost(&id).await?; }
            }
            for id in destroyed { self.lost(&id).await?; }
            let created: HashSet<String> = created.into_iter().collect();
            self.download(&new, |id| created.contains(id)).await?;
            let next = text(&v["newState"])?;
            let more = v["hasMoreChanges"] == true && next != state;
            if next != state { self.store.set_setting(&self.state_key, &Some(&next))?; }
            state = next;
            if !more { break; }
        }
        Ok(true)
    }

    /// Mail that another app put into the bin is not shown. But if it is another copy of a letter that Ugot has, that has to be known when the first one is gone.
    async fn also(&self, ids: &[String]) -> Result<()> {
        for some in ids.chunks(self.jmap.max_get) {
            let v = self.jmap.one("Email/get", json!({ "ids": some, "properties": ["id", "messageId"] })).await?;
            for e in v["list"].as_array().into_iter().flatten() {
                let (Some(id), Some(name)) = (e["id"].as_str(), strings(&e["messageId"]).first().and_then(|m| mime::message_id(m))) else { continue };
                // One with a row of its own keeps it. Without a name on the server that row could not be deleted there, and nobody would be told (seed 55472).
                if self.store.remote_message(self.account.id, id)?.is_some() { continue; }
                if let Some((row, _)) = self.store.find_message(self.account.id, &name)? { self.store.link_remote(self.account.id, id, Some(row))?; }
            }
        }
        Ok(())
    }

    async fn get(&self, ids: &[String]) -> Result<(Vec<Seen>, Vec<String>)> {
        let v = self.jmap.one("Email/get", json!({ "ids": ids, "properties": ["id", "mailboxIds", "keywords"] })).await?;
        Ok((v["list"].as_array().into_iter().flatten().filter_map(|e| self.look(e)).collect(), strings(&v["notFound"])))
    }

    /// The row a server's name stands for, if that is the copy the row follows.
    fn followed(&self, remote_id: &str) -> Result<Option<i64>> {
        let Some(id) = self.store.remote_message(self.account.id, remote_id)? else { return Ok(None) };
        Ok(self.store.location(id)?.is_none_or(|(_, uid)| uid == number(remote_id)).then_some(id))
    }

    /// Changes made elsewhere. The store leaves alone what has a change of its own waiting.
    async fn apply(&mut self, s: &Seen) -> Result<()> {
        let Some(id) = self.followed(&s.id)? else {
            // The other copy, such as the one in Sent. Only when it turns up in the inbox does it matter.
            if s.role == Some(Role::Inbox) { self.download(std::slice::from_ref(&s.id), |_| false).await?; }
            return Ok(());
        };
        match self.place(s) {
            Some(f) => { self.store.moved_elsewhere(id, f, number(&s.id))?; self.store.set_server_flags(id, s.seen, s.flagged)?; self.store.set_filed(id, &s.filed)?; }
            None => self.store.removed_elsewhere(id)?,
        }
        self.changed = true;
        Ok(())
    }

    /// Deleted on the server.
    async fn lost(&mut self, remote_id: &str) -> Result<()> {
        let row = self.followed(remote_id)?;
        self.store.unlink_remote(self.account.id, remote_id)?;
        let Some(id) = row else { return Ok(()) };
        self.changed = true;
        // It was about to be deleted for good, and is. If Ugot did that itself, there is nothing to tell.
        let gone = |w: &Self| Ok::<_, Error>(w.store.dirty(w.account.id)?.into_iter().find(|d| d.id == id && d.role == Role::Gone).map(|d| d.erasing));
        if gone(self)? == Some(true) { return Ok(self.store.purged(id)?); }
        let others = self.store.remote_of(id)?;
        let left: Vec<Seen> = if others.is_empty() { vec![] } else { self.get(&others).await?.0.into_iter().filter(|s| s.role.is_some()).collect() };
        // Another app did it. Another copy is not next, and the person is told where that is.
        if gone(self)?.is_some() { return Ok(match left.first() { Some(s) => self.store.rescued(id, self.place(s).unwrap_or(self.folder(Role::Archive)), number(&s.id))?, None => self.store.purged(id)? }); }
        match left.first() {
            // Another copy is still there, so follow that one from now on.
            Some(s) => { let f = self.place(s).unwrap_or(self.folder(Role::Archive)); if !self.store.found_shown(id, f.id, number(&s.id), None)? { return Ok(self.store.purged(id)?); } self.store.moved_elsewhere(id, f, number(&s.id))?; self.store.set_filed(id, &s.filed)?; }
            None => {
                if let Some(d) = self.store.dirty(self.account.id)?.into_iter().find(|d| d.id == id) { self.store.clear_dirty(id, d.version)?; }
                self.store.removed_elsewhere(id)?;
            }
        }
        Ok(())
    }

    async fn download(&mut self, ids: &[String], announce: impl Fn(&str) -> bool) -> Result<()> {
        for chunk in ids.chunks(BATCH.min(self.jmap.max_get)) {
            let v = self.jmap.one("Email/get", json!({ "ids": chunk, "properties": ["id", "blobId", "mailboxIds", "keywords", "receivedAt", "size", "attachments"], "bodyProperties": ["blobId", "name", "type", "size", "cid", "disposition"] })).await?;
            for e in v["list"].as_array().into_iter().flatten() {
                let Some(s) = self.look(e) else { continue };
                let Some(role) = s.role.filter(|r| *r != Role::Trash && !s.draft) else { continue };
                let Some(folder_id) = self.place(&s).map(|f| f.id) else { continue };
                let source = match built(self.jmap, e).await {
                    Ok(s) => s,
                    // One damaged message must not hold up the others.
                    Err(Error::Server(_)) => { log::warn!("account {}: the server cannot deliver a message", self.account.id); continue }
                    Err(e) => return Err(e),
                };
                let received = e["receivedAt"].as_str().and_then(mail_parser::DateTime::parse_rfc3339).map(|d| d.to_timestamp() * 1000);
                let place = mime::Place { account_id: self.account.id, folder_id, role };
                let (files, inline) = files(&e["attachments"]);
                let mut m = mime::read_described(&place, &source, received, files, inline);
                (m.uid, m.seen, m.flagged) = (number(&s.id), s.seen, s.flagged);
                // Another mail with an id that is known here is shown as well. Without a name on the server, that one may be this, sent from here.
                if let Some((id, _)) = self.store.find_message(self.account.id, &m.message_id)? {
                    if (!self.store.remote_of(id)?.is_empty() || self.store.is_shared(self.account.id, &m.message_id)?) && mime::is_taken(self.store, &m)? { mime::rename(&mut m, mime::made_up(&source)); }
                }
                let new = self.store.ingest(&m)?;
                let row = new.or(self.store.find_message(self.account.id, &m.message_id)?.map(|(id, _)| id));
                self.store.link_remote(self.account.id, &s.id, row)?;
                if let Some(id) = row.filter(|_| !s.filed.is_empty()) { if self.followed(&s.id)?.is_some() { self.store.set_filed(id, &s.filed)?; } }
                self.changed = true;
                // Mail that an import brings in now but that came long ago is not news.
                let fresh = received.is_none_or(|r| r > now_ms() - 86_400_000);
                if let Some(id) = new.filter(|_| role == Role::Inbox && announce(&s.id)) { if fresh { self.store.announce(id)?; self.shared.check_brings(self.account.id); } else { self.store.sort_in(id)?; } }
            }
            self.store.emit(Event::Changed);
            self.shared.check_moves(self.account.id);
            if self.wake.local_changes() { self.push().await?; }
        }
        Ok(())
    }

    // ----------------------------------------------------------------- push

    /// Make the server match every message changed here.
    async fn push(&mut self) -> Result<()> {
        self.wake.local_changes();
        self.push_folders(false).await?;
        let dirty = self.store.dirty(self.account.id)?;
        if dirty.iter().any(|m| m.role == Role::Spam) && self.spam().is_none() {
            let v = self.jmap.one("Mailbox/set", json!({ "create": { "m": { "name": "Junk", "role": "junk" } } })).await?;
            if let Some(id) = v["created"]["m"]["id"].as_str() { self.store.add_folder(self.account.id, id, Role::Spam)?; self.folders = self.store.folders(self.account.id)?; }
        }
        let doubt = self.doubt(&dirty).await?;
        let mut patches: Vec<(String, Value, DirtyMessage, i64, bool)> = vec![];
        for m in dirty {
            let copies = self.store.remote_of(m.id)?;
            let Some(copy) = copies.iter().find(|c| m.uid == Some(number(c))).or(copies.first()) else {
                // Not on this server, so there is nothing to change. While the first sync runs, it may still turn up.
                if self.folder(Role::Inbox).last_uid.is_some() { self.store.clear_dirty(m.id, m.version)?; self.store.purged(m.id)?; }
                continue;
            };
            if m.role == Role::Gone {
                if m.uid != Some(number(copy)) { self.put_back(t!("it can no longer be told apart from other mail"), &[&m])?; continue; }
                let copy = copy.clone();
                self.erase(&copy, &m, doubt.contains_key(&m.id)).await?;
                continue;
            }
            let mut patch = Map::new();
            let to = match m.role { Role::Folder => m.filed.iter().find_map(|f| self.own.iter().find(|o| o.id == f.0)), Role::Spam => self.spam(), r => Some(self.folder(r)) };
            let Some(to) = to.cloned() else { self.put_back(if m.role == Role::Spam { t!("it has no junk folder") } else { t!("the folder is gone") }, &[&m])?; continue };
            // `null` takes a keyword away.
            for (on, k) in [(m.seen, "$seen"), (m.flagged, "$flagged")] { patch.insert(format!("keywords/{k}"), if on { json!(true) } else { Value::Null }); }
            // Where it really is counts. What another app did with it since stays, unless the person has chosen a place after that move.
            let moves = match doubt.get(&m.id) {
                None => m.folder_id != Some(to.id),
                Some((sent, now)) if !sent.contains(&to.path) => !now.contains(&to.path) || m.folder_id != Some(to.id) && now.len() > 1,
                Some((sent, now)) => !now.contains(&to.path) && (matches!(&now[..], [one] if sent.contains(one)) || self.folders.iter().chain(&self.own).any(|f| Some(f.id) == m.folder_id && now.contains(&f.path))),
            };
            if moves {
                if matches!(m.role, Role::Trash | Role::Spam) { patch.insert("mailboxIds".into(), json!({ &to.path: true })); }
                else { for f in &self.folders { patch.insert(format!("mailboxIds/{}", f.path.replace('~', "~0").replace('/', "~1")), if f.role == m.role { json!(true) } else { Value::Null }); } }
                // It may have been in several mailboxes, and now it is where the user put it.
                if !matches!(m.role, Role::Trash | Role::Spam) { for f in &self.own { patch.insert(format!("mailboxIds/{}", f.path.replace('~', "~0").replace('/', "~1")), if m.filed.iter().any(|x| x.0 == f.id) { json!(true) } else { Value::Null }); } }
            }
            patches.push((copy.clone(), patch.into(), m, to.id, moves));
        }
        // Where one is whose move was never answered counts as settled after this, so that has to be certain too.
        let (moves, flags): (Vec<_>, Vec<_>) = patches.into_iter().partition(|x| x.4 || doubt.contains_key(&x.2.id));
        for (chunk, guard) in moves.chunks(self.jmap.max_set).map(|c| (c, true)).chain(flags.chunks(self.jmap.max_set).map(|c| (c, false))) {
            let update: Map<String, Value> = chunk.iter().map(|(id, p, ..)| (id.clone(), p.clone())).collect();
            let v = if guard {
                // Begun again before anything new is read, or `doubt` would not see what has changed since the answer got lost.
                let Some(v) = self.shift(update, chunk.iter().map(|(id, _, m, to, moves)| (m, number(id), moves.then_some(*to)))).await? else { return Box::pin(self.push()).await };
                v
            } else { self.jmap.one("Email/set", json!({ "update": update })).await? };
            let mut refused: HashMap<String, usize> = HashMap::new();
            let mut back: HashMap<String, Vec<&DirtyMessage>> = HashMap::new();
            for (id, _, m, to, _) in chunk {
                if v["updated"].as_object().is_some_and(|u| u.contains_key(id)) {
                    self.store.set_position(m.id, *to, Some(number(id)))?;
                    self.store.clear_dirty(m.id, m.version)?;
                } else if v["notUpdated"][id]["type"] == "notFound" {
                    self.lost(id).await?;
                } else {
                    let why = &v["notUpdated"][id];
                    if m.role == Role::Folder && m.folder_id != Some(*to) { back.entry(why["description"].as_str().or(why["type"].as_str()).unwrap_or(t!("no reason given")).into()).or_default().push(m); continue; }
                    *refused.entry(crate::one_line(why["description"].as_str().or(why["type"].as_str()).unwrap_or(t!("no reason given")), 200)).or_default() += 1;
                }
            }
            self.moved(&chunk.iter().map(|x| x.2.id).collect::<Vec<_>>())?;
            self.answered(&v, chunk.iter().filter(|x| x.4).map(|x| x.0.as_str()))?;
            for (why, all) in back { self.put_back(&why, &all)?; }
            for (why, n) in refused { self.notice = Some(crate::sync::not_accepted(&why, n)); }
        }
        self.store.set_copying(self.account.id, &Copying::default())?;
        self.push_folders(true).await
    }
    /// Moves these, with where to, if nothing has changed on the server since the person was last asked. Such a request can hang for seconds. By then they
    /// may have deleted it for good and another app may have filed it, and this would take it out of there again, or claim that place as
    /// Ugot's own. `None`: the person has chosen something else since.
    async fn shift(&mut self, update: Map<String, Value>, all: impl Iterator<Item = (&DirtyMessage, u32, Option<i64>)> + Clone) -> Result<Option<Value>> {
        let before = self.store.copying(self.account.id);
        for _ in 0..5 {
            let v = self.jmap.one("Email/get", json!({ "ids": [], "properties": ["id"] })).await?;
            let state = v["state"].as_str().ok_or_else(|| Error::Server(t!("the server gave an incomplete answer").into()))?;
            let now = self.store.dirty(self.account.id)?;
            if !all.clone().all(|(m, ..)| now.iter().any(|d| (d.id, d.version) == (m.id, m.version))) { return Ok(None); }
            self.moving(all.clone().filter(|x| x.2.is_some()).map(|(m, uid, to)| (m.id, uid, to)).collect())?;
            let [r] = self.jmap.call([("Email/set", json!({ "ifInState": state, "update": update }))]).await?;
            match r { Err(e) if e == "stateMismatch" => self.store.set_copying(self.account.id, &before)?, r => return said(r).map(Some) }
        }
        Err(Error::Server(t!("the mailbox is changing too fast to read").into()))
    }

    fn since(&self) -> Result<Option<Since>> {
        let look: Option<String> = self.store.setting(&self.state_key)?.flatten();
        let Some(look) = look else { return Ok(None) };
        Ok(Some(self.store.setting::<Since>(&self.own_key)?.filter(|s| s.look == look).unwrap_or_else(|| Since { ours: look.clone(), look, moved: vec![] })))
    }
    /// The answer to a change is known here and all that follows from it: these were moved, if the server says so.
    fn answered<'b>(&self, v: &Value, moves: impl Iterator<Item = &'b str>) -> Result<()> {
        let (Some(mut s), Some(old), Some(new)) = (self.since()?, v["oldState"].as_str(), v["newState"].as_str()) else { return Ok(()) };
        if s.ours == old { s.ours = new.into(); }
        for id in moves { if v["updated"].as_object().is_some_and(|u| u.contains_key(id)) { s.moved.retain(|m| m.0 != id); s.moved.push((id.into(), new.into())); } }
        Ok(self.store.set_setting(&self.own_key, &s)?)
    }
    /// All that was changed after this state. `None` if the server cannot say, and then it may be any.
    async fn touched(&self, since: &str) -> Result<Option<HashSet<String>>> {
        let (mut all, mut state) = (HashSet::new(), since.to_string());
        loop {
            let [v] = self.jmap.call([("Email/changes", json!({ "sinceState": state, "maxChanges": self.jmap.max_get }))]).await?;
            let Ok(v) = v else { return Ok(None) };
            for k in ["created", "updated", "destroyed"] { all.extend(strings(&v[k])); }
            if v["hasMoreChanges"] != true { return Ok(Some(all)); }
            match v["newState"].as_str() { Some(next) if next != state => state = next.into(), _ => return Ok(None) }
        }
    }

    /// Before these are moved, so that this is known if the answer never comes.
    fn moving(&self, all: Vec<(i64, u32, Option<i64>)>) -> Result<()> {
        let mut c = self.store.copying(self.account.id);
        for x in all { if !c.all.contains(&x) { c.all.push(x); } }
        Ok(self.store.set_copying(self.account.id, &c)?)
    }
    /// The server has answered for these.
    fn moved(&self, rows: &[i64]) -> Result<()> {
        let mut c = self.store.copying(self.account.id);
        c.all.retain(|x| !rows.contains(&x.0));
        Ok(self.store.set_copying(self.account.id, &c)?)
    }
    /// Messages whose move was never answered, or that are to be deleted for good but are not in a bin yet, if somebody has changed them since
    /// Ugot last looked, perhaps itself: where they were sent, unless the person has put them somewhere since, and where they are.
    async fn doubt(&self, dirty: &[DirtyMessage]) -> Result<HashMap<i64, (Vec<String>, Vec<String>)>> {
        let mut c = self.store.copying(self.account.id);
        let binned = |m: &DirtyMessage| self.folders.iter().any(|f| Some(f.id) == m.folder_id && matches!(f.role, Role::Trash | Role::Spam));
        c.all.extend(dirty.iter().filter(|m| m.role == Role::Gone && !binned(m)).filter_map(|m| Some((m.id, m.uid?, None))));
        if c.all.is_empty() { return Ok(HashMap::new()); }
        let since = self.since()?;
        let touched = match &since { Some(s) => self.touched(&s.ours).await?, None => None };
        let mut later: HashMap<&str, Option<HashSet<String>>> = HashMap::new();
        let mut rows: HashMap<String, i64> = HashMap::new();
        for (row, n, _) in &c.all {
            let Some(id) = self.store.remote_of(*row)?.into_iter().find(|id| number(id) == *n) else { continue };
            if touched.as_ref().is_some_and(|t| !t.contains(&id)) { continue; }
            // Others have changed something meanwhile, but perhaps not this one since Ugot moved it.
            if let Some((_, state)) = since.iter().flat_map(|s| &s.moved).find(|m| m.0 == id) {
                if !later.contains_key(state.as_str()) { later.insert(state, self.touched(state).await?); }
                if later[state.as_str()].as_ref().is_some_and(|t| !t.contains(&id)) { continue; }
            }
            rows.insert(id, *row);
        }
        let ids: Vec<&String> = rows.keys().collect();
        let mut out = HashMap::new();
        for chunk in ids.chunks(self.jmap.max_get) {
            let v = self.jmap.one("Email/get", json!({ "ids": chunk, "properties": ["id", "mailboxIds"] })).await?;
            for e in v["list"].as_array().into_iter().flatten() {
                let Some(row) = e["id"].as_str().and_then(|id| rows.get(id)) else { continue };
                let sent = c.all.iter().filter(|x| x.0 == *row).filter_map(|x| self.folders.iter().chain(&self.own).find(|f| Some(f.id) == x.2)).map(|f| f.path.clone()).collect();
                out.insert(*row, (sent, boxes(e).into_iter().map(String::from).collect()));
            }
        }
        Ok(out)
    }

    /// Deletes for good what is in a bin and nowhere else. If it is somewhere else as well, it only leaves the bin, and the person is told where it stays.
    async fn erase(&mut self, copy: &str, m: &DirtyMessage, doubt: bool) -> Result<()> {
        let bins: Vec<String> = self.folders.iter().filter(|f| matches!(f.role, Role::Trash | Role::Spam)).map(|f| f.path.clone()).collect();
        let bins: Vec<&str> = bins.iter().map(String::as_str).collect();
        let trash = self.folder(Role::Trash).clone();
        // Where Ugot took it from, if the server has not heard yet that it was thrown away. If it may have, or was seen in a bin when the line dropped, another app has put it back there.
        let mut from = self.folders.iter().chain(&self.own).find(|f| Some(f.id) == m.folder_id).map(|f| f.path.clone()).filter(|p| !doubt && !m.erasing && !bins.contains(&p.as_str()));
        // Anything that changes between a look and what follows from it makes the look worthless.
        let mut last = String::from(t!("the mailbox is changing too fast to read"));
        for _ in 0..5 {
            let e = match self.jmap.binned(copy, &bins).await? {
                Ok(binned) => {
                    if m.traced && !self.is_chosen(copy, m).await? { return self.put_back(t!("it can no longer be told apart from other mail"), &[m]); }
                    self.store.erasing(&[m.id], true)?;
                    let v = self.jmap.erase(binned).await?;
                    let why = v.as_ref().map(|v| v["notDestroyed"][copy].clone()).unwrap_or_default();
                    if v.as_ref().is_some_and(|v| strings(&v["destroyed"]).iter().any(|d| d == copy)) || why["type"] == "notFound" { self.store.unlink_remote(self.account.id, copy)?; self.store.purged(m.id)?; return v.map_or(Ok(()), |v| self.answered(&v, [].into_iter())); }
                    self.store.erasing(&[m.id], false)?;
                    if why.is_null() { continue; }
                    return self.put_back(why["description"].as_str().or(why["type"].as_str()).unwrap_or(t!("no reason given")), &[m]);
                }
                Err(e) if e.is_null() => return self.lost(copy).await,
                Err(e) => e,
            };
            let there = boxes(&e);
            // Into the bin first, but only out of the one place where it was thrown away. The state is the one of this look, or what came after it would be overwritten.
            if from.as_deref().is_some_and(|f| there == [f]) {
                self.moving(vec![(m.id, number(copy), Some(trash.id))])?;
                let [r] = self.jmap.call([("Email/set", json!({ "ifInState": e["state"], "update": { copy: { "mailboxIds": { &trash.path: true } } } }))]).await?;
                self.moved(&[m.id])?;
                match r {
                    Err(e) if e == "stateMismatch" => continue,
                    r => {
                        let v = said(r)?;
                        if !v["updated"].as_object().is_some_and(|u| u.contains_key(copy)) { let why = &v["notUpdated"][copy]; return self.put_back(why["description"].as_str().or(why["type"].as_str()).unwrap_or(t!("no reason given")), &[m]); }
                        self.store.set_position(m.id, trash.id, Some(number(copy)))?;
                        self.answered(&v, [copy].into_iter())?;
                    }
                }
                // Found there again, another app has put it back.
                from = None;
                continue;
            }
            // A server never leaves a message without a mailbox. And only as it was when Ugot looked, or it would be somewhere else than the person is told.
            let leaves: Map<String, Value> = there.iter().filter(|b| bins.contains(b) || from.as_deref() == Some(**b)).map(|b| (format!("mailboxIds/{}", b.replace('~', "~0").replace('/', "~1")), Value::Null)).collect();
            let stays: Vec<&str> = there.iter().copied().filter(|b| !bins.contains(b) && from.as_deref() != Some(*b)).collect();
            if !leaves.is_empty() {
                let [r] = self.jmap.call([("Email/set", json!({ "ifInState": e["state"], "update": { copy: leaves } }))]).await?;
                let v = match r { Err(e) if e == "stateMismatch" => { last = t!("the mailbox is changing too fast to read").into(); continue } r => said(r)? };
                if !v["updated"].as_object().is_some_and(|u| u.contains_key(copy)) {
                    if let Some(why) = v["notUpdated"][copy]["description"].as_str() { last = why.into(); }
                    continue;
                }
            }
            let why = { let name = self.names(&stays).await?; t!("it is in “{name}” and stays there") };
            self.put_back(&why, &[m])?;
            if let Some(now) = self.get(&[copy.to_string()]).await?.0.first() { Box::pin(self.apply(now)).await?; }
            return Ok(());
        }
        self.put_back(&last, &[m])
    }
    /// What the person calls these mailboxes. Some are not shown in Ugot, such as the drafts.
    async fn names(&self, boxes: &[&str]) -> Result<String> {
        let list = self.jmap.one("Mailbox/get", json!({ "ids": null, "properties": ["id", "name"] })).await?;
        let name = |b: &&str| self.folders.iter().find(|f| f.path == **b).and_then(|f| f.role.name().map(String::from)).or_else(|| list["list"].as_array()?.iter().find(|m| m["id"] == **b)?["name"].as_str().map(|n| crate::one_line(n, 60))).unwrap_or_default();
        Ok(boxes.iter().map(name).collect::<Vec<_>>().join(", "))
    }
    /// Two can have one Message-ID, and here they are one row. Whether this copy is the one that was shown.
    async fn is_chosen(&self, copy: &str, m: &DirtyMessage) -> Result<bool> {
        let v = self.jmap.one("Email/get", json!({ "ids": [copy], "properties": ["id", "blobId", "mailboxIds", "keywords", "receivedAt", "size", "attachments"], "bodyProperties": ["blobId", "name", "type", "size", "cid", "disposition"] })).await?;
        let (e, Some(known)) = (&v["list"][0], self.store.message(m.id)?) else { return Ok(false) };
        if e["id"] != copy { return Ok(false); }
        let source = built(self.jmap, e).await?;
        let received = e["receivedAt"].as_str().and_then(mail_parser::DateTime::parse_rfc3339).map(|d| d.to_timestamp() * 1000);
        let (files, inline) = files(&e["attachments"]);
        let r = mime::read_described(&mime::Place { account_id: self.account.id, folder_id: 0, role: Role::Trash }, &source, received, files, inline);
        // Without a Message-ID it has one made of all that is in it. The same one means that not a byte is different.
        Ok(mime::is_chosen(m, &known, &r) || mime::is_made_up(&m.message_id) && r.message_id == m.message_id)
    }
}

/// The message itself, or without its attachments when it is large.
pub async fn built(jmap: &Jmap, e: &Value) -> Result<Vec<u8>> {
    if e["size"].as_u64().unwrap_or(0) <= MAX_SOURCE as u64 { return jmap.download(&text(&e["blobId"])?, MAX_SOURCE * 2).await; }
    let v = jmap.one("Email/get", json!({ "ids": [e["id"]], "properties": ["headers", "textBody", "htmlBody", "bodyValues"], "bodyProperties": ["partId", "type"], "fetchTextBodyValues": true, "fetchHTMLBodyValues": true, "maxBodyValueBytes": MAX_SOURCE })).await?;
    let v = &v["list"][0];
    let mut out = String::new();
    for h in v["headers"].as_array().into_iter().flatten() {
        let (name, value) = (h["name"].as_str().unwrap_or_default(), h["value"].as_str().unwrap_or_default());
        if name.get(..8).is_some_and(|n| n.eq_ignore_ascii_case("content-")) || name.eq_ignore_ascii_case("mime-version") { continue; }
        out += &format!("{name}:{}\r\n", value.trim_end());
    }
    out += "Content-Type: multipart/alternative; boundary=ugot\r\n";
    for (list, kind) in [("textBody", "text/plain"), ("htmlBody", "text/html")] {
        let body: Vec<&str> = v[list].as_array().into_iter().flatten().filter(|p| p["type"] == kind).filter_map(|p| v["bodyValues"][p["partId"].as_str()?]["value"].as_str()).filter(|t| !t.trim().is_empty()).collect();
        if !body.is_empty() { out += &format!("\r\n--ugot\r\nContent-Type: {kind}; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n", BASE64_STANDARD.encode(body.join("\n"))); }
    }
    Ok((out + "\r\n--ugot--\r\n").into_bytes())
}

/// The whole message.
pub async fn source(shared: &Shared, account: &Account, message_id: i64) -> Result<Vec<u8>> {
    let gone = || Error::Server(t!("The mail server no longer has this message").into());
    let names = shared.store.remote_of(message_id)?;
    let at = shared.store.location(message_id)?.map(|l| l.1);
    let id = names.iter().find(|n| at == Some(number(n))).or(names.first()).ok_or_else(gone)?;
    let jmap = shared.jmap(account).await?;
    let v = jmap.one("Email/get", json!({ "ids": [id], "properties": ["blobId"] })).await?;
    jmap.download(v["list"][0]["blobId"].as_str().ok_or_else(gone)?, 150 << 20).await
}

pub fn files(v: &Value) -> (Vec<Attachment>, Vec<(String, Attachment)>) {
    let (mut out, mut inline) = (vec![], vec![]);
    for a in v.as_array().into_iter().flatten().take(200) {
        let Some(blob) = a["blobId"].as_str() else { continue };
        let mime = a["type"].as_str().unwrap_or("application/octet-stream").to_ascii_lowercase();
        let name = a["name"].as_str().map(mime::safe_name).filter(|n| !n.is_empty()).unwrap_or_else(|| if mime == "message/rfc822" { "message.eml".into() } else { "attachment".into() });
        let file = Attachment { part: blob.into(), filename: name, size: a["size"].as_u64().unwrap_or(0), mime };
        match a["cid"].as_str() { Some(cid) if a["disposition"] != "attachment" && file.mime.starts_with("image/") => inline.push((cid.trim_matches(['<', '>', ' ']).into(), file)), _ => out.push(file) }
    }
    (out, inline)
}

pub async fn attachments(shared: &Shared, account: &Account, blobs: &[String]) -> Result<Vec<Vec<u8>>> {
    let jmap = shared.jmap(account).await?;
    let mut out = vec![];
    for b in blobs { out.push(jmap.download(b, 150 << 20).await?); }
    Ok(out)
}

/// Who the server lets this account send as.
pub async fn identity(jmap: &Jmap, email: &str) -> Result<String> {
    if !jmap.can_send() { return Err(Error::SignIn(t!("This sign-in may read mail but not send it. An API token also needs the permission to send").into())); }
    let v = jmap.one("Identity/get", json!({ "ids": null })).await?;
    let list = v["list"].as_array().cloned().unwrap_or_default();
    let domain = format!("*@{}", email.rsplit('@').next().unwrap_or_default());
    let by = |want: &str| list.iter().find(|i| i["email"].as_str().is_some_and(|e| e.eq_ignore_ascii_case(want))).and_then(|i| i["id"].as_str());
    by(email).or_else(|| by(&domain)).map(Into::into).ok_or_else(|| Error::Server(t!("The mail server does not let this account send as {email}")))
}

/// Stores the message as a draft, sends it, and lets the server move it to Sent in the same step.
pub async fn send(shared: &Shared, account: &Account, to: &[String], raw: &[u8]) -> Result<()> {
    if let Some(bad) = to.iter().chain([&account.email]).find(|a| !valid_email(a)) { return Err(Error::Server(t!("\"{}\" is not an email address", crate::one_line(bad, 200)))); }
    let jmap = shared.jmap(account).await?;
    let identity = identity(&jmap, &account.email).await?;
    let boxes = jmap.one("Mailbox/get", json!({ "ids": null, "properties": ["id", "role"] })).await?;
    let find = |role: &str| boxes["list"].as_array().into_iter().flatten().find(|m| m["role"] == role).and_then(|m| m["id"].as_str()).map(String::from);
    let sent = shared.store.folders(account.id)?.into_iter().find(|f| f.role == Role::Sent).map(|f| f.path).or_else(|| find("sent")).ok_or_else(|| Error::Server(t!("no Sent folder yet. Try again in a moment").into()))?;
    let start = find("drafts").unwrap_or_else(|| sent.clone());
    let blob = jmap.upload(raw).await?;
    let v = jmap.one("Email/import", json!({ "emails": { "m": { "blobId": blob, "mailboxIds": { &start: true }, "keywords": { "$draft": true, "$seen": true } } } })).await?;
    let email = v["created"]["m"]["id"].as_str().or(v["notCreated"]["m"]["existingId"].as_str()).ok_or_else(|| Error::Server(t!("The server refused the message").into()))?.to_string();

    let mut filed = Map::from_iter([("keywords/$draft".to_string(), Value::Null), (format!("mailboxIds/{}", sent.replace('~', "~0").replace('/', "~1")), json!(true))]);
    if start != sent { filed.insert(format!("mailboxIds/{}", start.replace('~', "~0").replace('/', "~1")), Value::Null); }
    let rcpt: Vec<Value> = to.iter().map(|a| json!({ "email": a })).collect();
    let submit = json!({ "create": { "s": { "identityId": identity, "emailId": email, "envelope": { "mailFrom": { "email": account.email }, "rcptTo": rcpt } } }, "onSuccessUpdateEmail": { "#s": filed } });
    let refused = match jmap.call([("EmailSubmission/set", submit)]).await {
        Ok([Ok(v)]) if v["created"]["s"].is_object() => return Ok(()),
        Ok([Ok(v)]) if v["notCreated"]["s"].is_object() => {
            let why = &v["notCreated"]["s"];
            let bad = strings(&why["invalidRecipients"]).join(", ");
            Error::Server(crate::one_line(&t!("Nothing was sent, because the server refused {}: {}", if bad.is_empty() { t!("the message") } else { &bad }, why["description"].as_str().or(why["type"].as_str()).unwrap_or(t!("no reason given"))), 400))
        }
        // A method error other than these three means that the method did nothing.
        Ok([Err(e)]) if !["noAnswer", "serverPartialFail", "serverFail"].contains(&e.as_str()) => Error::Server(t!("Nothing was sent: {e}")),
        Err(e @ Error::SignIn(_)) => e,
        // From here on nobody can tell whether it went out.
        _ => return Err(Error::Unsure(t!("The connection broke while sending. The message may have been sent, so check Sent before trying again.").into())),
    };
    // One that was there before is not ours to delete, nor one that somebody has touched since. If other mail comes in between, once more.
    if let Some(id) = v["created"]["m"]["id"].as_str() { for _ in 0..3 { match jmap.own_draft(id, &start).await { Ok(Some(draft)) => if !matches!(jmap.erase(draft).await, Ok(None)) { break }, _ => break } } }
    Err(refused)
}

/// Puts a copy of sent mail in Sent. A server that has it already says so.
pub async fn file_sent(shared: &Shared, account: &Account, raw: &[u8]) -> Result<()> {
    let sent = shared.store.folders(account.id)?.into_iter().find(|f| f.role == Role::Sent).ok_or_else(|| Error::Server(t!("no Sent folder yet").into()))?.path;
    let jmap = shared.jmap(account).await?;
    let blob = jmap.upload(raw).await?;
    let v = jmap.one("Email/import", json!({ "emails": { "m": { "blobId": blob, "mailboxIds": { sent: true }, "keywords": { "$seen": true } } } })).await?;
    let done = v["created"]["m"]["id"].is_string() || v["notCreated"]["m"]["existingId"].is_string();
    done.then_some(()).ok_or_else(|| Error::Server(t!("The server refused the message").into()))
}

/// Signs in and looks whether this address may send.
pub async fn may_send(shared: &Shared, account: &Account) -> Result<()> { let jmap = shared.jmap(account).await?; identity(&jmap, &account.email).await.map(drop) }

impl Shared {
    pub async fn jmap(&self, a: &Account) -> Result<Jmap> {
        let auth = self.auth(a, false).await?.0;
        self.jmap_with(&a.settings, &auth, true).await
    }
    pub async fn jmap_with(&self, s: &ugot_core::ServerSettings, auth: &crate::imap::Auth, remember: bool) -> Result<Jmap> {
        let key = crate::pop_sync::mailbox(s);
        let known: Option<Scheme> = if remember { crate::lock(&self.schemes).get(&key).copied() } else { None };
        let jmap = Jmap::connect(s, auth, known).await?;
        crate::lock(&self.schemes).insert(key, jmap.scheme);
        Ok(jmap)
    }
}

impl Wake {
    /// Whether something was changed here since the last time.
    fn local_changes(&self) -> bool { self.local.swap(false, SeqCst) }
}
