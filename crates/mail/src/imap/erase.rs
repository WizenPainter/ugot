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
pub struct Kept { path: String, all: HashMap<String, Vec<(String, DirtyMessage)>> }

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

/// So many ids are asked for in one command.
const AT_ONCE: usize = 25;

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
            // Asking for a few is quicker than reading all, and so is asking for some in a big folder, several at a time. Many are not: for 200 among
            // 30,000 that took five times as long.
            let (ascii, many) = (ids.iter().all(|id| id.is_ascii()), ids.len() > 5);
            if ascii && many && ids.len() <= now.exists.unwrap_or(0) as usize / 200 {
                match self.several(f, &ids).await { Err(Error::Server(_)) if !self.lost => {} r => { for (id, at) in r? { found.entry(id).or_default().extend(at); } continue; } }
            }
            if ascii && !many {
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

    /// The same in one folder, which is open, asked for several ids at once. What the server finds is read, to see which one it is.
    async fn several(&mut self, f: &Folder, ids: &HashSet<&String>) -> Result<HashMap<String, Vec<(i64, Option<u32>, u32)>>> {
        let mut found: HashMap<String, Vec<(i64, Option<u32>, u32)>> = HashMap::new();
        let mut left: Vec<&String> = ids.iter().copied().collect();
        while !left.is_empty() {
            // A line of a command must not be too long for the server.
            let mut long = 0;
            let n = left.iter().take(AT_ONCE).take_while(|id| { long += id.len() + 30; long < 6000 }).count().max(1);
            let part: Vec<&String> = left.drain(..n).collect();
            let mut ask = Cmd::new("");
            for (i, id) in part.iter().enumerate() { ask = ask.raw(if i + 1 < part.len() { "OR HEADER Message-ID " } else { "HEADER Message-ID " }).string(id); if i + 1 < part.len() { ask = ask.raw(" "); } }
            let uids = self.search(ask).await?;
            let mut known = 0;
            for chunk in uids.chunks(500) {
                let (got, skipped) = self.fetch(&uid_set(chunk), "(UID ENVELOPE)").await?;
                if skipped > 0 { return Err(Error::Server(t!("the folder could not be read completely").into())); }
                for i in got { if let Some(id) = envelope_id(&i).filter(|id| part.contains(&id)) { known += 1; found.entry(id).or_default().push((f.id, self.validity, i.uid())); } }
            }
            // The server means one that the envelope does not name.
            if known != uids.len() { for id in part { let at = self.search(Cmd::new("HEADER Message-ID ").string(id)).await?.into_iter().map(|uid| (f.id, self.validity, uid)).collect::<Vec<_>>(); if !at.is_empty() { found.insert(id.clone(), at); } } }
        }
        Ok(found)
    }

    /// Whether all of these are the chosen message, down to the last byte below the header. Then it does not matter which of them goes, as long as one stays.
    async fn alike(&mut self, store: &Store, bins: &[Folder], m: &DirtyMessage, places: &[(i64, Option<u32>, u32)]) -> Result<bool> {
        let mut text: Option<Vec<u8>> = None;
        for (folder, validity, uid) in places {
            let Some(f) = bins.iter().find(|b| b.id == *folder) else { return Ok(false) };
            let one = (*uid, DirtyMessage { validity: *validity, traced: true, ..m.clone() });
            if self.recognise(store, f, &[&one]).await? != [There::Same] { return Ok(false); }
            let (got, skipped) = self.fetch(&uid.to_string(), &format!("(UID BODY.PEEK[TEXT]<0.{}>)", crate::sync::MAX_SOURCE)).await?;
            let Some(b) = got.into_iter().find(|i| i.uid() == *uid).and_then(|mut i| i.body()) else { return Ok(false) };
            if skipped > 0 || b.len() >= crate::sync::MAX_SOURCE || text.as_ref().is_some_and(|t| *t != b) { return Ok(false); }
            text = Some(b);
        }
        Ok(text.is_some())
    }

    /// Of messages in a bin those that certainly are the chosen ones. What was found by its id has to be the only one with it in all
    /// bins, or all of them exactly the same, and not found after an erasure was sent: then the chosen one is probably gone, and this is the other.
    /// Of several that are the same one goes, and where another one is comes with it, by row.
    pub async fn prove(&mut self, store: &Store, bin: &Folder, bins: &[Folder], all: &[&Placed]) -> Result<(Proof, Vec<There>, HashMap<i64, (i64, u32)>)> {
        let ids: HashSet<String> = all.iter().filter(|(_, m)| m.traced).map(|(_, m)| m.message_id.clone()).collect();
        let twins = self.everywhere(bins, &ids).await?;
        let mut there = self.recognise(store, bin, all).await?;
        let (validity, mut stays) = (self.validity.unwrap_or(0), HashMap::new());
        for ((uid, m), t) in all.iter().zip(&mut there).filter(|(_, t)| **t == There::Same) {
            let at = twins.get(&m.message_id).map_or(&[][..], Vec::as_slice);
            let sure = is_bin(bin) && (!m.traced || !m.doubtful && match at {
                [_] => true,
                [_, _, ..] if at.len() <= 5 && at.iter().any(|x| (x.0, x.2) == (bin.id, *uid)) => self.alike(store, bins, m, at).await?,
                _ => false,
            });
            if !sure { *t = There::Other; } else if let Some(x) = at.iter().find(|x| (x.0, x.2) != (bin.id, *uid)).filter(|_| at.len() > 1) { stays.insert(m.id, (x.0, x.2)); }
        }
        let (uids, rows) = all.iter().zip(&there).filter(|(_, t)| **t == There::Same).map(|((u, m), _)| (*u, m.id)).unzip();
        Ok((Proof { path: bin.path.clone(), validity, uids, rows }, there, stays))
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
        // By the id it has on the server. Two different ones may have the same, and then one of them is called something else here.
        let mut all = HashMap::<_, Vec<_>>::new();
        for (u, m) in sure { all.entry(self.named(store, m)?).or_default().push((names.get(u).cloned().unwrap_or_default(), m.clone())); }
        Ok(Kept { path: f.path.clone(), all })
    }
    fn named(&self, store: &Store, m: &DirtyMessage) -> Result<String> { Ok(if mime::is_made_up(&m.message_id) { store.message(m.id)?.and_then(|m| m.references.last().cloned()) } else { None }.unwrap_or(m.message_id.clone())) }
    /// The names that Bridge itself gives to messages of the open folder.
    pub async fn own_names(&mut self, uids: &[u32]) -> Result<HashMap<u32, String>> {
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
            let want = &kept.all[*id];
            if !name.is_empty() && want.iter().all(|w| !w.0.is_empty()) { if want.iter().any(|w| w.0 == *name) { uids.push(*uid); } continue; }
            // Without those names it has to be the only one with its id, and the same from start to end.
            let one = (*uid, DirtyMessage { validity: self.validity, traced: true, ..want[0].1.clone() });
            if want.len() != 1 || there.iter().filter(|x| x.1 == *id).count() != 1 || self.recognise(store, label, &[&one]).await? != [There::Same] { return Ok(Some(t!("it can no longer be told apart from other mail").into())); }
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
