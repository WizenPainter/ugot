//! The only way to erase mail for good.
//!
//! [`Imap::run`] refuses every command that erases. What sends them is in this file, and it takes a [`Proof`], which can only be
//! made here: from the folder as it is numbered now, the numbers, and what was just read at each of them. A search is no proof.
//! It can find another message with the same id.

use super::*;
use crate::mime;
use ugot_core::{actions::{Copying, DirtyMessage}, Folder, Role, Store};

/// A changed message and its number on the server.
pub type Placed = (u32, DirtyMessage);

/// What is at the number of a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum There { /// The one that was chosen.
    Same, /// Nothing. The number held, so it was erased or moved.
    Nothing, /// The folder is numbered anew, or nobody knows, so the number says nothing.
    Unknown, /// Another one, or one that cannot be told apart from another.
    Other }

/// These numbers in this folder are the messages that were chosen, and they may go.
pub struct Proof { path: String, validity: u32, uids: Vec<u32>, /// Those that are then nowhere any more.
    rows: Vec<i64> }

/// Where messages were seen that a label is about to be taken off, and what Bridge calls them itself, which is the same everywhere.
pub struct Kept { path: String, all: HashMap<String, (String, DirtyMessage)> }

/// What came of moving messages without MOVE.
pub struct Moved { pub reply: Reply, /// Those that arrived, by their old number, with the new one and its UIDVALIDITY, and whether the server named it or it was found by its id.
    pub there: HashMap<u32, (u32, Option<u32>, bool)>, /// They were copied, but the server will not erase the originals.
    pub stuck: Option<String> }

/// What is known of a move after the line dropped.
pub struct Resumed { /// What is where they were.
    pub there: Vec<There>, /// Those whose copy is certain, by their old number, with the new one. Their originals are gone, unless `stuck`.
    pub done: HashMap<u32, u32>, pub stuck: Option<String> }

/// Whether this erases, or prepares it.
pub(super) fn erases(cmd: &[Vec<u8>]) -> bool {
    let line = String::from_utf8_lossy(&cmd[0]).to_ascii_uppercase();
    let mut words = line.split_ascii_whitespace();
    let verb = match words.next() { Some("UID") => words.next(), w => w };
    match verb { Some("EXPUNGE" | "CLOSE" | "DELETE") => true, Some("STORE") => line.contains("\\DELETED"), _ => false }
}

fn is_bin(f: &Folder) -> bool { matches!(f.role, Role::Trash | Role::Spam) }

impl Imap {
    /// Compares what is at these numbers of a folder with the messages that were chosen. All of a message is read only if it was
    /// found by its id alone, or else the header is enough.
    pub async fn recognise(&mut self, store: &Store, f: &Folder, all: &[&Placed]) -> Result<Vec<There>> {
        self.enter(&f.path).await?;
        // `None`: there is something, but it cannot be read.
        let mut read: HashMap<u32, Option<ugot_core::IncomingMessage>> = HashMap::new();
        for whole in [false, true] {
            let uids: Vec<u32> = all.iter().filter(|(_, m)| m.traced == whole).map(|x| x.0).collect();
            let items = if whole { format!("(UID FLAGS INTERNALDATE BODY.PEEK[]<0.{}>)", crate::sync::MAX_SOURCE) } else { "(UID FLAGS INTERNALDATE BODY.PEEK[HEADER])".into() };
            for chunk in uids.chunks(if whole { 25 } else { 200 }) {
                let (got, skipped) = self.fetch(&uid_set(chunk), &items).await?;
                // An answer with holes must not look like mail that is gone.
                if skipped > 0 { return Err(Error::Server(t!("the folder could not be read completely").into())); }
                let place = mime::Place { account_id: f.account_id, folder_id: f.id, role: f.role };
                for mut i in got { let uid = i.uid(); if chunk.contains(&uid) { let m = mime::read(&place, &mut i); let r = read.entry(uid).or_default(); if m.is_some() { *r = m; } } }
            }
        }
        all.iter().map(|(uid, m)| {
            if m.validity.is_none() || m.validity != self.validity { return Ok(There::Unknown); }
            let Some(r) = read.get(uid) else { return Ok(There::Nothing) };
            let (Some(r), Some(known)) = (r, store.message(m.id)?) else { return Ok(There::Other) };
            Ok(if mime::is_chosen(m, &known, r) { There::Same } else { There::Other })
        }).collect()
    }

    /// All places in these folders that have a message with one of these ids: the folder, its UIDVALIDITY and the number.
    pub async fn everywhere(&mut self, folders: &[Folder], ids: &HashSet<String>) -> Result<HashMap<String, Vec<(i64, Option<u32>, u32)>>> {
        let mut found: HashMap<String, Vec<(i64, Option<u32>, u32)>> = HashMap::new();
        let ids: HashSet<&String> = ids.iter().filter(|id| !mime::is_made_up(id)).collect();
        if ids.is_empty() { return Ok(found); }
        for f in folders {
            let now = self.select(&f.path).await?;
            if now.exists == Some(0) { continue; }
            // Asking for each is quicker than reading all, unless there are many of them.
            if ids.len() <= 5.max(now.exists.unwrap_or(0) as usize / 200) && ids.iter().all(|id| id.is_ascii()) {
                for id in &ids { for uid in self.search(Cmd::new("HEADER Message-ID ").string(id)).await? { found.entry(id.to_string()).or_default().push((f.id, self.validity, uid)); } }
                continue;
            }
            for chunk in self.search(Cmd::new("ALL")).await?.chunks(500) {
                let (got, skipped) = self.fetch(&uid_set(chunk), "(UID ENVELOPE)").await?;
                if skipped > 0 { return Err(Error::Server(t!("the folder could not be read completely").into())); }
                for i in got { if let Some(id) = envelope_id(&i).filter(|id| ids.contains(id)) { found.entry(id).or_default().push((f.id, self.validity, i.uid())); } }
            }
        }
        Ok(found)
    }

    /// Of messages in a bin those that certainly are the chosen ones. What was found by its id has to be the only one with it in all
    /// bins, and not found after an erasure was sent: then the chosen one is probably gone, and this is the other.
    pub async fn prove(&mut self, store: &Store, bin: &Folder, bins: &[Folder], all: &[&Placed]) -> Result<(Proof, Vec<There>)> {
        let ids: HashSet<String> = all.iter().filter(|(_, m)| m.traced).map(|(_, m)| m.message_id.clone()).collect();
        let twins = self.everywhere(bins, &ids).await?;
        let mut there = self.recognise(store, bin, all).await?;
        for ((_, m), t) in all.iter().zip(&mut there) {
            let alone = !m.traced || !m.doubtful && twins.get(&m.message_id).is_some_and(|v| v.len() == 1);
            if *t == There::Same && !(alone && is_bin(bin)) { *t = There::Other; }
        }
        let (uids, rows) = all.iter().zip(&there).filter(|(_, t)| **t == There::Same).map(|((u, m), _)| (*u, m.id)).unzip();
        Ok((Proof { path: bin.path.clone(), validity: self.validity.unwrap_or(0), uids, rows }, there))
    }

    /// Erases for good. The answer if the server refuses, and then all of it is still there.
    pub async fn erase(&mut self, store: &Store, proof: Proof) -> Result<Option<String>> {
        if proof.uids.is_empty() { return Ok(None); }
        // A plain EXPUNGE also erases what other apps have only marked.
        if !self.has("UIDPLUS") { return Ok(Some("this server has no safe way to delete single messages for good".into())); }
        self.enter(&proof.path).await?;
        if self.validity != Some(proof.validity) { return Err(Error::Server(t!("a folder changed while it was read").into())); }
        let set = uid_set(&proof.uids);
        store.erasing(&proof.rows, true)?;
        let mut r = self.send(Cmd::new(format!("UID STORE {set} +FLAGS.SILENT (\\Deleted)"))).await?;
        if r.ok { r = self.send(Cmd::new(format!("UID EXPUNGE {set}"))).await?; }
        if r.ok { return Ok(None); }
        self.send(Cmd::new(format!("UID STORE {set} -FLAGS.SILENT (\\Deleted)"))).await?;
        store.erasing(&proof.rows, false)?;
        Ok(Some(r.text))
    }

    /// Copies messages of the open folder, which were recognised there. With `leave` the originals stay, or else each goes once its
    /// copy is certain: the server named it, or it has the right id and a number that was not given out before.
    pub async fn copy_over(&mut self, store: &Store, from: &Folder, to: &Folder, all: &[&Placed], leave: bool) -> Result<Moved> {
        let asked = self.run(Cmd::new("STATUS ").string(&to.path).raw(" (UIDNEXT UIDVALIDITY)")).await?;
        let value = |name: &str| { let l = asked.data.iter().find(|d| d[0].is("STATUS"))?.get(2)?.list(); l.iter().position(|v| v.is(name)).and_then(|i| l.get(i + 1)?.num()) };
        let before = if asked.ok { value("UIDNEXT").zip(value("UIDVALIDITY")) } else { None };
        self.enter(&from.path).await?;
        let validity = self.validity;
        let set = uid_set(&all.iter().map(|x| x.0).collect::<Vec<_>>());
        let (next, was) = before.unwrap_or((1, 0));
        let mut note = Copying { from: from.id, to: to.id, next: Some(next), validity: was, tries: store.copying(from.account_id).tries, all: all.iter().map(|(u, m)| (m.id, *u, None)).collect() };
        if !leave { store.set_copying(from.account_id, &note)?; }
        let reply = self.run(Cmd::new(format!("UID COPY {set} ")).string(&to.path)).await?;
        let mut there = HashMap::new();
        if !reply.ok { return Ok(Moved { reply, there, stuck: None }); }
        let (map, under) = (copied_uids(&reply).unwrap_or_default(), copied_under(&reply));
        if let Some(under) = under.filter(|_| !leave) {
            note.validity = under;
            for x in &mut note.all { x.2 = map.get(&x.1).map(|n| i64::from(*n)); }
            store.set_copying(from.account_id, &note)?;
        }
        for (uid, m) in all {
            if let Some(new) = map.get(uid) { there.insert(*uid, (*new, under, true)); continue; }
            let Some((next, was)) = before.filter(|_| !mime::is_made_up(&m.message_id) && m.message_id.is_ascii()) else { continue };
            self.enter(&to.path).await?;
            if self.validity != Some(was) { continue; }
            let found = match self.search(Cmd::new("HEADER Message-ID ").string(&m.message_id)).await { Err(Error::Server(_)) if !self.lost => None, r => r?.into_iter().rfind(|u| *u >= next) };
            if let Some(new) = found { there.insert(*uid, (new, self.validity, false)); }
        }
        let mut stuck = None;
        if !leave && !there.is_empty() {
            self.enter(&from.path).await?;
            if self.validity != validity { return Ok(Moved { reply, there, stuck: Some(t!("a folder changed while it was read").into()) }); }
            stuck = self.erase(store, Proof { path: from.path.clone(), validity: validity.unwrap_or(0), uids: there.keys().copied().collect(), rows: vec![] }).await?;
        }
        Ok(Moved { reply, there, stuck })
    }

    /// The line dropped while these were moved. Only a copy that the server named itself is certain, if it is still there: then the original goes.
    /// Any other stays, and is no longer marked as deleted.
    pub async fn resume(&mut self, store: &Store, from: &Folder, to: &Folder, all: &[&Placed], note: &Copying) -> Result<Resumed> {
        let named: Vec<(u32, Placed)> = all.iter().filter_map(|(old, m)| {
            let new = note.all.iter().find(|x| (x.0, x.1) == (m.id, *old))?.2?;
            Some((*old, (new as u32, DirtyMessage { validity: Some(note.validity), traced: false, ..m.clone() })))
        }).collect();
        let copies = if named.is_empty() { vec![] } else { self.recognise(store, to, &named.iter().map(|x| &x.1).collect::<Vec<_>>()).await? };
        let mut done: HashMap<u32, u32> = named.iter().zip(copies).filter(|(_, t)| *t == There::Same).map(|((old, (new, _)), _)| (*old, *new)).collect();
        let there = self.recognise(store, from, all).await?;
        let (sure, stay): (Vec<&Placed>, Vec<&Placed>) = all.iter().zip(&there).filter(|(_, t)| **t == There::Same).map(|(p, _)| *p).partition(|p| done.contains_key(&p.0));
        let sure: Vec<u32> = sure.into_iter().map(|p| p.0).collect();
        done.retain(|u, _| sure.contains(u) || all.iter().zip(&there).any(|((x, _), t)| x == u && *t == There::Nothing));
        if note.next.is_some() { self.unmark(from, &stay).await?; }
        let stuck = self.erase(store, Proof { path: from.path.clone(), validity: self.validity.unwrap_or(0), uids: sure, rows: vec![] }).await?;
        Ok(Resumed { there, done, stuck })
    }
    /// These stay, so no other app may erase them because of a mark that Ugot has left.
    pub async fn unmark(&mut self, f: &Folder, all: &[&Placed]) -> Result<()> {
        if all.is_empty() { return Ok(()); }
        self.enter(&f.path).await?;
        let uids: Vec<u32> = all.iter().filter(|(_, m)| m.validity.is_some() && m.validity == self.validity).map(|x| x.0).collect();
        if !uids.is_empty() { self.send(Cmd::new(format!("UID STORE {} -FLAGS.SILENT (\\Deleted)", uid_set(&uids)))).await?; }
        Ok(())
    }

    /// Looks at messages where they are kept, so that a label can be taken off them. Only those that are there.
    pub async fn kept(&mut self, store: &Store, f: &Folder, all: &[&Placed]) -> Result<Kept> {
        let there = self.recognise(store, f, all).await?;
        let sure: Vec<&&Placed> = all.iter().zip(there).filter(|(_, t)| *t == There::Same).map(|(p, _)| p).collect();
        let names = self.own_names(&sure.iter().map(|x| x.0).collect::<Vec<_>>()).await?;
        Ok(Kept { path: f.path.clone(), all: sure.into_iter().map(|(u, m)| (m.message_id.clone(), (names.get(u).cloned().unwrap_or_default(), m.clone()))).collect() })
    }
    /// The names that Bridge itself gives to messages of the open folder.
    async fn own_names(&mut self, uids: &[u32]) -> Result<HashMap<u32, String>> {
        if uids.is_empty() { return Ok(HashMap::new()); }
        let name = |b: Vec<u8>| String::from_utf8_lossy(&b).split_once(':').map(|(_, v)| v.split_whitespace().collect::<String>()).unwrap_or_default();
        Ok(self.fetch(&uid_set(uids), "(UID BODY.PEEK[HEADER.FIELDS (X-Pm-Internal-Id)])").await?.0.into_iter().map(|mut i| (i.uid(), i.body().map(name).unwrap_or_default())).collect())
    }
    /// Takes a label of Proton Mail Bridge off messages, by erasing them there. `there` is all that is under it, by number and id.
    /// The answer if that is refused, or if they cannot be told apart.
    pub async fn unlabel(&mut self, store: &Store, label: &Folder, there: &HashMap<u32, String>, kept: &Kept) -> Result<Option<String>> {
        // Anywhere else that would erase the message itself.
        if !self.gluon || label.role != Role::Folder || label.path == kept.path || !self.has("UIDPLUS") { return Ok(Some("this server has no safe way to take a label off".into())); }
        self.enter(&label.path).await?;
        let there: Vec<(u32, &String)> = there.iter().filter(|(_, id)| kept.all.contains_key(*id)).map(|(u, id)| (*u, id)).collect();
        let names = self.own_names(&there.iter().map(|x| x.0).collect::<Vec<_>>()).await?;
        let mut uids = vec![];
        for (uid, id) in &there {
            // Gone since it was listed.
            let Some(name) = names.get(uid) else { continue };
            let (want, m) = &kept.all[*id];
            if !want.is_empty() && !name.is_empty() { if want == name { uids.push(*uid); } continue; }
            // Without those names it has to be the only one with its id, and the same from start to end.
            let one = (*uid, DirtyMessage { validity: self.validity, traced: true, ..m.clone() });
            if there.iter().filter(|x| x.1 == *id).count() != 1 || self.recognise(store, label, &[&one]).await? != [There::Same] { return Ok(Some(t!("it can no longer be told apart from other mail").into())); }
            uids.push(*uid);
        }
        self.erase(store, Proof { path: label.path.clone(), validity: self.validity.unwrap_or(0), uids, rows: vec![] }).await
    }

    /// Deletes a folder, and only an empty one. With labels nothing is lost, because the mail under them is somewhere else.
    /// `None` when it is gone, or else why not.
    pub async fn delete_folder(&mut self, path: &str, label: bool) -> Result<Option<String>> {
        if !(self.has("X-GM-EXT-1") || label && self.gluon) {
            // Older mail than Ugot loads, or mail that came a moment ago, must not go with it.
            match self.select(path).await {
                Ok(s) if s.exists != Some(0) => return Ok(Some("there is mail in it that Ugot does not show".into())),
                Ok(_) => {}
                Err(Error::Server(_)) => return Ok(None),
                Err(e) => return Err(e),
            }
        }
        self.select("INBOX").await?;
        // Asked again right before, because something may have come meanwhile.
        if !(self.has("X-GM-EXT-1") || label && self.gluon) {
            let r = self.run(Cmd::new("STATUS ").string(path).raw(" (MESSAGES)")).await?;
            let n = r.data.iter().find(|d| d[0].is("STATUS")).and_then(|d| d.get(2)).and_then(|l| { let l = l.list(); l.iter().position(|v| v.is("MESSAGES")).and_then(|i| l.get(i + 1)?.num()) });
            if r.ok && n != Some(0) { return Ok(Some("there is mail in it that Ugot does not show".into())); }
        }
        let r = self.send(Cmd::new("DELETE ").string(path)).await?;
        Ok(if r.ok || r.code("NONEXISTENT").is_some() { None } else { Some(r.text) })
    }
}

#[test]
fn nothing_else_erases() {
    let cmd = |s: &str| erases(&Cmd::new(s).0);
    for s in ["EXPUNGE", "UID EXPUNGE 1:*", "uid  expunge 7", "CLOSE", "DELETE \"Work\"", "UID STORE 7 +FLAGS.SILENT (\\Deleted)", "STORE 1 FLAGS (\\Seen \\deleted)"] { assert!(cmd(s), "{s}"); }
    for s in ["UID STORE 7 +FLAGS.SILENT (\\Seen)", "UID MOVE 7 \"Expunge\"", "UID SEARCH HEADER Message-ID \"<delete@x>\"", "SELECT \"Close\"", "UNSELECT"] { assert!(!cmd(s), "{s}"); }
    assert!(erases(&Cmd::new("DELETE ").string("Año").0));
}
