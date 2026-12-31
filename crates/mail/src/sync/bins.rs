//! The server's junk folder, and deleting for good what is in it or in the bin.

use super::*;

/// Of the junk only what came lately, and not too much of it.
const DAYS: i64 = 30;
pub(super) const MOST: usize = 200;
const EVERY: Duration = Duration::from_secs(100);
pub(super) const HIDDEN_SPAM: &str = ugot_core::lang::mark("Gmail hides its Spam folder from mail apps. In Gmail’s settings, under Labels, switch on “Show in IMAP” for Spam");

pub(super) fn since() -> i64 { now_ms() - DAYS * 86_400_000 }
pub(super) fn is_bin(r: Role) -> bool { matches!(r, Role::Trash | Role::Spam) }

impl Worker<'_> {
    /// Look into the junk folder now and then.
    pub(super) async fn junk(&mut self, imap: &mut Imap, folders: &[Folder]) -> Result<()> {
        let Some(f) = folders.iter().find(|f| f.role == Role::Spam) else { return Ok(()) };
        if f.last_uid.is_some() && self.junked.is_some_and(|t| t.elapsed() < EVERY) { return Ok(()); }
        self.junked = Some(Instant::now());
        self.shared.check_at(self.account.id, Role::Spam, "");
        match self.visit(imap, f, folders, &mut MOST.clone()).await {
            Ok(true) => {}
            Ok(false) => { self.junked = None; self.again |= self.may_repeat(); }
            // Renamed or deleted in another app: it is looked for again with the next connection. If it is only refused, what is known of its mail still holds.
            Err(Error::Server(e)) if !imap.lost => { log::warn!("account {}: the junk folder could not be read: {e}", self.account.id); self.missed = Some(t!("The junk folder could not be read").into()); if !imap.list().await?.iter().any(|l| l.path == f.path) { self.store.forget_folder(f.id)?; } }
            Err(e) => return Err(e),
        }
        self.show();
        Ok(())
    }

    /// Where reported mail goes when the server has no junk folder yet. Gmail always has one, but may not show it.
    pub(super) async fn make_junk(&mut self, imap: &mut Imap) -> Result<Option<Folder>> {
        if imap.has("X-GM-EXT-1") { return Ok(None); }
        let path = new_folder_path(&imap.list().await?, Role::Spam);
        let made = imap.run(Cmd::new("CREATE ").string(&path)).await?;
        if !made.ok && made.code("ALREADYEXISTS").is_none() { return Ok(None); }
        imap.run(Cmd::new("SUBSCRIBE ").string(&path)).await?;
        self.store.add_folder(self.account.id, &path, Role::Spam)?;
        Ok(self.store.folders(self.account.id)?.into_iter().find(|f| f.role == Role::Spam))
    }

    /// Deletes for good, in this order: into the bin what is not there yet, find what lost its number, erase. What the proof takes is in `imap::erase`.
    pub(super) async fn erase_all(&mut self, imap: &mut Imap, folders: &[Folder], gone: Vec<DirtyMessage>) -> Result<()> {
        if gone.is_empty() { return Ok(()); }
        let bins: Vec<Folder> = folders.iter().filter(|f| is_bin(f.role)).cloned().collect();
        let refilling = self.store.refilling(self.account.id, now_ms())?;
        let (mut placed, mut lost) = (BTreeMap::<i64, Vec<Placed>>::new(), vec![]);
        for m in gone {
            match (m.folder_id, m.uid) {
                (None, _) if !refilling => self.nowhere(&m)?,
                // More with its id may still turn up.
                (Some(_), Some(_)) if m.traced && refilling => {}
                (Some(f), Some(uid)) => placed.entry(f).or_default().push((uid, m)),
                _ => lost.push(m),
            }
        }
        for all in lost.chunks(200) {
            match self.find_again(imap, folders, &bins, all.to_vec(), refilling).await {
                Err(Error::Server(e)) if !imap.lost => for m in all { if let Some(f) = folders.iter().chain(&self.own.list).find(|f| Some(f.id) == m.folder_id).cloned() { self.put_back(&e, &f, [&(0, m.clone())])?; } },
                r => r?,
            }
        }
        // What the server says about one folder must not hold up the others. What was to go from it stays, and the person is told.
        for (id, all) in placed {
            let Some(f) = folders.iter().find(|f| f.id == id).or(self.own.get(id)).cloned() else { self.own.look_again(); continue };
            let binned = is_bin(f.role) && !(f.role == Role::Spam && self.own.bridge());
            for batch in all.chunks(200) {
                match if binned { self.erase(imap, folders, &f, &bins, batch).await } else { self.into_bin(imap, &f, &bins, batch).await } {
                    Err(Error::Server(e)) if !imap.lost => { if f.role == Role::Folder { self.own.look_again(); } self.put_back(&e, &f, batch)?; }
                    r => r?,
                }
            }
        }
        Ok(())
    }

    /// Another app moved it, and Ugot has not found it yet. The person is told, unless it was on a server that this account no longer uses.
    fn nowhere(&mut self, m: &DirtyMessage) -> Result<()> {
        if self.store.unplaced(m.id)? { self.took_back(not_accepted(t!("it can no longer be told apart from other mail"), 1)); }
        self.changed = true;
        Ok(())
    }
    /// Those without a known number. Only in a bin, and nowhere else, may one be found that is then erased. Anywhere else somebody has rescued it.
    async fn find_again(&mut self, imap: &mut Imap, folders: &[Folder], bins: &[Folder], lost: Vec<DirtyMessage>, refilling: bool) -> Result<()> {
        if lost.is_empty() { return Ok(()); }
        let twins = imap.everywhere(bins, &lost.iter().map(|m| m.message_id.clone()).collect()).await?;
        // Is it somewhere else as well, then another app may have filed the chosen one there, and this is only one like it. So both stay.
        let single = |m: &DirtyMessage| !m.erasing && twins.get(&m.message_id).is_some_and(|v| v.len() == 1);
        let (one, lost): (Vec<_>, Vec<_>) = lost.into_iter().partition(single);
        let (one, all) = self.rescue(imap, folders, one).await?;
        let mut nowhere = vec![];
        for m in one.into_iter().chain(lost) {
            let from = folders.iter().chain(&self.own.list).find(|f| Some(f.id) == m.folder_id).cloned();
            match twins.get(&m.message_id).map(Vec::as_slice) {
                Some([(f, validity, uid)]) if !m.erasing && all => { self.store.set_found(m.id, *f, *uid, *validity)?; self.again |= self.may_repeat(); }
                Some([(f, ..), ..]) => { let bin = bins.iter().find(|b| b.id == *f).cloned().expect("only bins were asked"); self.unsure(&bin, [&(0, m)])?; }
                _ if mime::is_made_up(&m.message_id) => if let Some(f) = from { self.unsure(&f, [&(0, m)])?; } else { self.nowhere(&m)?; },
                _ => nowhere.push(m),
            }
        }
        let (nowhere, all) = self.rescue(imap, folders, nowhere).await?;
        for m in nowhere {
            if m.erasing && !refilling { self.vanished(imap, bins, vec![m], all).await?; } else if refilling { self.missing.remove(&m.id); } else { self.given_up(&m)?; }
        }
        Ok(())
    }
    /// Not where they were, and in no folder outside the bins. A move of Ugot's own that the server carried out late may have brought one into another bin. Alone
    /// there, and with no erasure ever sent, it is looked at once more and erased only if all of it is the same. After an erasure the chosen one is
    /// probably gone and this another, so it stays, and the person is told.
    /// So it is when a folder could not be asked, because the chosen one may be there.
    async fn vanished(&mut self, imap: &mut Imap, bins: &[Folder], all: Vec<DirtyMessage>, asked: bool) -> Result<()> {
        let found = imap.everywhere(bins, &all.iter().map(|m| m.message_id.clone()).collect()).await?;
        for m in all {
            match found.get(&m.message_id).map(Vec::as_slice) {
                None | Some([]) => { self.store.purged(m.id)?; self.changed = true; }
                Some([(f, validity, uid)]) if asked && !m.erasing && !m.doubtful => { self.store.set_found(m.id, *f, *uid, *validity)?; self.again |= self.may_repeat(); }
                Some([(f, ..), ..]) => { let bin = bins.iter().find(|b| b.id == *f).cloned().expect("only bins were asked"); self.unsure(&bin, [&(0, m)])?; }
            }
        }
        Ok(())
    }
    /// Looks for messages everywhere but in the bins. Those that are found stay, the others are returned, and whether every folder could be asked.
    async fn rescue(&mut self, imap: &mut Imap, folders: &[Folder], mut all: Vec<DirtyMessage>) -> Result<(Vec<DirtyMessage>, bool)> {
        let mut asked = true;
        let own = self.own.list.iter().filter(|f| !self.own.labels && !self.own.tags.contains(&f.id));
        let elsewhere: Vec<Folder> = folders.iter().filter(|f| !is_bin(f.role)).chain(own).cloned().collect();
        for f in elsewhere {
            if all.is_empty() { break; }
            let found = async {
                let mut found = imap.everywhere(std::slice::from_ref(&f), &all.iter().map(|m| m.message_id.clone()).collect()).await?;
                // One whose own id was taken is known by what is in it.
                for m in all.iter().filter(|m| mime::is_made_up(&m.message_id)) {
                    if let Some(at) = locate(imap, self.store, &f, m.id, &m.message_id).await? { found.insert(m.message_id.clone(), vec![(f.id, at.validity, at.uid)]); }
                }
                Ok(found)
            }.await;
            let found = match found {
                Err(Error::Server(_)) if f.role == Role::Folder => { self.own.look_again(); asked = false; continue; }
                r => r?,
            };
            for m in &all { if let Some((_, validity, uid)) = found.get(&m.message_id).and_then(|v| v.last()) { self.store.rescued(m.id, &Folder { uid_validity: *validity, ..f.clone() }, *uid)?; self.changed = true; } }
            all.retain(|m| !found.contains_key(&m.message_id));
        }
        Ok((all, asked))
    }

    /// Thrown away here, but the server has not heard of it. Proton also keeps what is erased from Spam. Through the bin, because
    /// erasing from the inbox only archives in Gmail. The next pass erases them there.
    async fn into_bin(&mut self, imap: &mut Imap, from: &Folder, bins: &[Folder], all: &[Placed]) -> Result<()> {
        let Some(bin) = bins.iter().find(|f| f.role == Role::Trash) else { return Ok(()) };
        let all: Vec<&Placed> = all.iter().collect();
        // Found by its id it has to be the only one here as well.
        let near: Vec<Folder> = bins.iter().filter(|b| b.id != from.id).chain([from]).cloned().collect();
        let twins = imap.everywhere(&near, &all.iter().filter(|(_, m)| m.traced).map(|(_, m)| m.message_id.clone()).collect()).await?;
        let there = imap.recognise(self.store, from, &all).await?;
        let (mut sure, mut unsure) = (vec![], vec![]);
        for (p, t) in all.into_iter().zip(there) {
            let alone = !p.1.traced || !p.1.doubtful && twins.get(&p.1.message_id).is_some_and(|v| v.len() == 1);
            match t {
                There::Same if alone => sure.push(p),
                There::Same | There::Other => unsure.push(p),
                There::Nothing | There::Unknown => { self.store.set_position(p.1.id, from.id, None)?; self.again |= self.may_repeat(); }
            }
        }
        self.unsure(from, unsure)?;
        if !sure.is_empty() && !self.carry(imap, from, bin, sure).await?.is_empty() { self.again |= self.may_repeat(); }
        Ok(())
    }

    /// Erases what is in a bin. Proton keeps what has a star or a label, so those come off first.
    async fn erase(&mut self, imap: &mut Imap, folders: &[Folder], bin: &Folder, bins: &[Folder], all: &[Placed]) -> Result<()> {
        let mut all: Vec<&Placed> = all.iter().collect();
        let (mut proof, mut there) = imap.prove(self.store, bin, bins, &all).await?;
        // What was only found by its id may be another one just like it. If one is outside the bins, that may be the chosen one, which somebody has saved, so both
        // stay. The bins were asked before: what left them since is found here.
        let traced: Vec<DirtyMessage> = all.iter().zip(&there).filter(|((_, m), t)| m.traced && **t == There::Same).map(|((_, m), _)| m.clone()).collect();
        if !traced.is_empty() {
            let (single, asked) = self.rescue(imap, folders, traced.clone()).await?;
            let sure = |m: &DirtyMessage| !traced.iter().any(|x| x.id == m.id) || asked && single.iter().any(|x| x.id == m.id);
            if !asked { self.unsure(bin, all.iter().copied().filter(|(_, m)| single.iter().any(|x| x.id == m.id)))?; }
            all.retain(|(_, m)| sure(m));
            (proof, there) = imap.prove(self.store, bin, bins, &all).await?;
        }
        if self.own.bridge() {
            let sure: Vec<&Placed> = all.iter().zip(&there).filter(|(_, t)| **t == There::Same).map(|(p, _)| *p).collect();
            if !sure.is_empty() {
                if let Some(why) = self.bare(imap, bin, &sure).await? { return self.put_back(&why, bin, sure); }
                (proof, there) = imap.prove(self.store, bin, bins, &all).await?;
            }
        }
        let refused = imap.erase(self.store, proof).await?;
        let (mut unsure, mut kept, mut absent) = (vec![], vec![], vec![]);
        for (p, t) in all.into_iter().zip(there) {
            match t {
                There::Same if refused.is_some() => kept.push(p),
                There::Same => self.store.purged(p.1.id)?,
                // Erased before the line dropped, or another app was faster. Looked for in a bin, another message with its id could be found.
                There::Nothing => absent.push(p.1.clone()),
                There::Unknown => { self.store.set_position(p.1.id, bin.id, None)?; self.again |= self.may_repeat(); }
                There::Other => unsure.push(p),
            }
        }
        let (absent, asked) = self.rescue(imap, folders, absent).await?;
        self.vanished(imap, bins, absent, asked).await?;
        self.unsure(bin, unsure)?;
        if let Some(why) = refused { self.put_back(&why, bin, kept)?; }
        Ok(())
    }
    /// Takes star and labels off messages in a bin. The answer if the server refuses.
    async fn bare(&mut self, imap: &mut Imap, bin: &Folder, all: &[&Placed]) -> Result<Option<String>> {
        imap.enter(&bin.path).await?;
        let r = imap.run(Cmd::new(format!("UID STORE {} -FLAGS.SILENT (\\Flagged)", uid_set(&all.iter().map(|(u, _)| *u).collect::<Vec<_>>())))).await?;
        if !r.ok { return Ok(Some(r.text)); }
        let kept = imap.kept(self.store, bin, all).await?;
        let labels: Vec<Folder> = self.own.list.iter().filter(|f| self.own.tags.contains(&f.id)).cloned().collect();
        for f in labels { if let Some(why) = self.untag(imap, &f, &kept).await? { return Ok(Some(why)); } }
        Ok(None)
    }
}
