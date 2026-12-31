//! The server's junk folder, and deleting for good what is in it or in the bin.

use super::*;

/// Of the junk only what came lately, and not too much of it.
const DAYS: i64 = 30;
pub(super) const MOST: usize = 200;
const EVERY: Duration = Duration::from_secs(100);
/// After so long new mail is read before more is deleted for good.
const TURN: Duration = Duration::from_secs(2);
/// Looking through all folders for what is to be deleted for good may take this long. After that it ends as soon as something else is to be done, and what
/// was not found by then stays, and the person is told.
const LONGEST: Duration = Duration::from_secs(60);
fn unread() -> &'static str { t!("the folder could not be read completely") }
fn vague() -> &'static str { t!("it can no longer be told apart from other mail") }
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
                (None, _) if !refilling => self.nowhere(&m, vague())?,
                // More with its id may still turn up.
                (Some(_), Some(_)) if m.traced && refilling => {}
                (Some(f), Some(uid)) => placed.entry(f).or_default().push((uid, m)),
                _ => lost.push(m),
            }
        }
        // The rest waits until new mail was read, but some of it goes each time.
        let begin = Instant::now();
        for (n, all) in lost.chunks(200).enumerate() {
            if n > 0 && begin.elapsed() > TURN { self.again = true; break; }
            match self.find_again(imap, folders, &bins, all.to_vec(), refilling).await {
                Err(Error::Server(e)) if !imap.lost => for m in all { if let Some(f) = folders.iter().chain(&self.own.list).find(|f| Some(f.id) == m.folder_id).cloned() { self.put_back(&e, &f, [&(0, m.clone())])?; } },
                r => r?,
            }
        }
        // What the server says about one folder must not hold up the others. What was to go from it stays, and the person is told.
        let mut any = false;
        for (id, all) in placed {
            let Some(f) = folders.iter().find(|f| f.id == id).or(self.own.get(id)).cloned() else { self.own.look_again(); continue };
            let binned = is_bin(f.role) && !(f.role == Role::Spam && self.own.bridge());
            for batch in all.chunks(200) {
                if any && begin.elapsed() > TURN { self.again = true; return Ok(()); }
                any = true;
                match if binned { self.erase(imap, folders, &f, &bins, batch).await } else { self.into_bin(imap, &f, &bins, batch).await } {
                    Err(Error::Server(e)) if !imap.lost => { if f.role == Role::Folder { self.own.look_again(); } self.put_back(&e, &f, batch)?; }
                    r => r?,
                }
            }
        }
        Ok(())
    }

    /// Another app moved it, and Ugot has not found it yet. The person is told, unless it was on a server that this account no longer uses.
    fn nowhere(&mut self, m: &DirtyMessage, why: &str) -> Result<()> {
        self.missing.remove(&m.id);
        if self.store.unplaced(m.id)? { self.took_back(not_accepted(why, 1)); }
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
        let at = |m: DirtyMessage| { let x = twins[&m.message_id][0]; DirtyMessage { folder_id: Some(x.0), uid: Some(x.2), ..m } };
        let (one, unread) = self.rescue(imap, folders, one.into_iter().map(at).collect()).await?;
        let mut nowhere = vec![];
        for m in one.into_iter().chain(lost) {
            let from = folders.iter().chain(&self.own.list).find(|f| Some(f.id) == m.folder_id).cloned();
            match twins.get(&m.message_id).map(Vec::as_slice) {
                Some([(f, validity, uid)]) if !m.erasing && unread.is_none() => { self.store.set_found(m.id, *f, *uid, *validity)?; self.again |= self.may_repeat(); }
                Some([(f, ..), ..]) => { let bin = bins.iter().find(|b| b.id == *f).cloned().expect("only bins were asked"); self.unsure(&bin, [&(0, m)])?; }
                _ if mime::is_made_up(&m.message_id) => if let Some(f) = from { self.unsure(&f, [&(0, m)])?; } else { self.nowhere(&m, vague())?; },
                _ => nowhere.push(m),
            }
        }
        let (nowhere, unread) = self.rescue(imap, folders, nowhere).await?;
        for m in nowhere {
            if m.erasing && !refilling { self.vanished(imap, bins, vec![m], unread.as_deref()).await?; } else if refilling { self.missing.remove(&m.id); } else if let Some(why) = &unread { if self.overdue(&m) { self.nowhere(&m, why)?; } } else { self.given_up(&m)?; }
        }
        Ok(())
    }
    /// Not where they were, and in no folder outside the bins. A move of Ugot's own that the server carried out late may have brought one into another bin. Alone
    /// there, and with no erasure ever sent, it is looked at once more and erased only if all of it is the same. After an erasure the chosen one is
    /// probably gone and this another, so it stays, and the person is told.
    /// So it is when a folder could not be asked, because the chosen one may be there.
    async fn vanished(&mut self, imap: &mut Imap, bins: &[Folder], all: Vec<DirtyMessage>, unread: Option<&str>) -> Result<()> {
        let found = imap.everywhere(bins, &all.iter().map(|m| m.message_id.clone()).collect()).await?;
        for m in all {
            match found.get(&m.message_id).map(Vec::as_slice) {
                None | Some([]) => match unread { Some(why) => self.nowhere(&m, why)?, None => { self.store.purged(m.id)?; self.changed = true; } },
                Some([(f, validity, uid)]) if unread.is_none() && !m.erasing && !m.doubtful => { self.store.set_found(m.id, *f, *uid, *validity)?; self.again |= self.may_repeat(); }
                Some([(f, ..), ..]) => { let bin = bins.iter().find(|b| b.id == *f).cloned().expect("only bins were asked"); self.unsure(&bin, [&(0, m)])?; }
            }
        }
        Ok(())
    }
    /// Looks for messages everywhere but in the bins, also in folders that another app has made just now or that Ugot does not show. Those that are found stay, the
    /// others are returned, and what kept a folder from being asked. Those with a number are at that number in a bin.
    async fn rescue(&mut self, imap: &mut Imap, folders: &[Folder], mut all: Vec<DirtyMessage>) -> Result<(Vec<DirtyMessage>, Option<String>)> {
        if all.is_empty() { return Ok((all, None)); }
        let (begin, news, mut why) = (Instant::now(), self.news(imap, folders).await?, None);
        let mut elsewhere: Vec<Folder> = folders.iter().filter(|f| !is_bin(f.role)).cloned().collect();
        // Gmail has all of it in one place, and what else it lists are labels.
        if !self.own.labels {
            let list = self.learn(imap, folders).await?;
            elsewhere.extend(self.own.list.iter().cloned());
            let known = |l: &ListEntry| folders.iter().chain(&elsewhere).any(|f| f.path == l.path) || l.path.eq_ignore_ascii_case("INBOX");
            // One that only shows what is in others would show what is in the bin as well. With Bridge that can be told apart.
            let view = |l: &ListEntry| ["\\All", "\\Flagged", "\\Important"].iter().any(|f| l.has(f)) && !self.own.bridge();
            let strange: Vec<Folder> = list.iter().filter(|l| !l.has("\\Noselect") && !l.has("\\NonExistent") && !known(l) && !view(l)).map(|l| Folder { id: 0, account_id: self.account.id, path: l.path.clone(), role: Role::Folder, uid_validity: None, last_uid: None }).collect();
            elsewhere.extend(strange);
            let (more, unasked) = self.unlisted(imap, "").await?;
            elsewhere.extend(more);
            why = unasked;
        }
        let names = if self.own.bridge() { self.named(imap, folders, &all).await? } else { HashMap::new() };
        for f in elsewhere {
            if all.is_empty() { break; }
            if begin.elapsed() > LONGEST && (self.wake.local.load(SeqCst) || self.news(imap, folders).await? != news) { why = Some(unread().into()); break; }
            if self.deadly(&f)? { why = Some(self.unread(&f)); continue; }
            // Under a label of Proton is what is in the bin as well.
            let label = self.own.bridge() && (f.id == 0 || self.own.tags.contains(&f.id));
            let found = async {
                let mut found = imap.everywhere(std::slice::from_ref(&f), &all.iter().map(|m| m.message_id.clone()).collect()).await?;
                // One whose own id was taken is known by what is in it.
                for m in all.iter().filter(|m| mime::is_made_up(&m.message_id)) {
                    if let Some(at) = locate(imap, self.store, &f, m.id, &m.message_id).await? { found.insert(m.message_id.clone(), vec![(f.id, at.validity, at.uid)]); }
                }
                let uids: Vec<u32> = if label { found.values().flatten().map(|x| x.2).collect() } else { vec![] };
                if !uids.is_empty() { imap.enter(&f.path).await?; }
                Ok((found, imap.own_names(&uids).await?))
            }.await;
            self.opened(imap, &f, found.as_ref().err())?;
            let (found, theirs) = match found {
                Err(Error::Server(_)) if f.role == Role::Folder && !imap.lost => { self.own.look_again(); why = Some(self.unread(&f)); continue; }
                r => r?,
            };
            let mut doubt = vec![];
            for m in std::mem::take(&mut all) {
                let (mut at, mut vague) = (found.get(&m.message_id).cloned().unwrap_or_default(), false);
                if let Some(own) = names.get(&m.id).filter(|_| label) {
                    at.retain(|x| match theirs.get(&x.2) { Some(n) if !n.is_empty() && !own.is_empty() => n != own, _ => { vague |= f.id != 0; false } });
                }
                match at.last() {
                    Some((_, validity, uid)) if f.id != 0 => { self.store.rescued(m.id, &Folder { uid_validity: *validity, ..f.clone() }, *uid)?; self.changed = true; }
                    None if !vague => all.push(m),
                    _ => doubt.push(m),
                }
            }
            for m in doubt { match folders.iter().chain(&self.own.list).find(|f| Some(f.id) == m.folder_id).cloned() { Some(f) => self.unsure(&f, [&(0, m)])?, None => self.nowhere(&m, vague())? } }
        }
        Ok((all, why))
    }
    /// Differs when something has come into the inbox since.
    async fn news(&mut self, imap: &mut Imap, folders: &[Folder]) -> Result<String> {
        let Some(f) = folders.iter().find(|f| f.role == Role::Inbox) else { return Ok(String::new()) };
        Ok(format!("{:?}", imap.run(Cmd::new("STATUS ").string(&f.path).raw(" (UIDNEXT MESSAGES)")).await?.data))
    }
    /// What Bridge itself calls those that are at their number in a bin.
    async fn named(&mut self, imap: &mut Imap, folders: &[Folder], all: &[DirtyMessage]) -> Result<HashMap<i64, String>> {
        let mut names = HashMap::new();
        for f in folders.iter().filter(|f| is_bin(f.role)) {
            let here: Vec<(u32, i64)> = all.iter().filter(|m| m.folder_id == Some(f.id)).filter_map(|m| Some((m.uid?, m.id))).collect();
            if here.is_empty() { continue; }
            imap.enter(&f.path).await?;
            let own = imap.own_names(&here.iter().map(|x| x.0).collect::<Vec<_>>()).await?;
            for (uid, id) in here { if let Some(n) = own.get(&uid) { names.insert(id, n.clone()); } }
        }
        Ok(names)
    }

    /// Thrown away here, but the server has not heard of it. Proton also keeps what is erased from Spam. Through the bin, because
    /// erasing from the inbox only archives in Gmail. The next pass erases them there.
    async fn into_bin(&mut self, imap: &mut Imap, from: &Folder, bins: &[Folder], all: &[Placed]) -> Result<()> {
        let Some(bin) = bins.iter().find(|f| f.role == Role::Trash) else { return Ok(()) };
        let all: Vec<&Placed> = all.iter().collect();
        if from.role == Role::Folder {
            if self.deadly(from)? { return self.put_back(&self.unread(from), from, all); }
            let r = imap.enter(&from.path).await;
            self.opened(imap, from, r.as_ref().err())?;
            r?;
        }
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
        let (mut all, mut held): (Vec<&Placed>, Vec<(&Placed, There)>) = (all.iter().collect(), vec![]);
        let (mut proof, mut there, mut more) = imap.prove(self.store, bin, bins, &all).await?;
        // What was only found by its id may be another one just like it. If one is outside the bins, that may be the chosen one, which somebody has saved, so both
        // stay. The bins were asked before: what left them since is found here.
        let traced: Vec<DirtyMessage> = all.iter().zip(&there).filter(|((_, m), t)| m.traced && **t == There::Same).map(|((_, m), _)| m.clone()).collect();
        if all.iter().any(|(_, m)| m.traced) {
            let (single, unread) = self.rescue(imap, folders, traced.clone()).await?;
            if let Some(why) = &unread { self.put_back(why, bin, all.iter().copied().filter(|(_, m)| single.iter().any(|x| x.id == m.id)))?; }
            // Those that were not certain before were not looked for, so what is found out about them now is not enough. Their first answer holds.
            held = all.iter().copied().zip(there).filter(|((_, m), t)| m.traced && *t != There::Same).collect();
            all.retain(|(_, m)| !m.traced || unread.is_none() && single.iter().any(|x| x.id == m.id));
            (proof, there, more) = imap.prove(self.store, bin, bins, &all).await?;
        }
        if self.own.bridge() {
            let sure: Vec<&Placed> = all.iter().zip(&there).filter(|(_, t)| **t == There::Same).map(|(p, _)| *p).collect();
            if !sure.is_empty() {
                if let Some(why) = self.bare(imap, folders, bin, &sure).await? { return self.put_back(&why, bin, sure); }
                (proof, there, more) = imap.prove(self.store, bin, bins, &all).await?;
            }
        }
        let refused = imap.erase(self.store, proof).await?;
        let (mut unsure, mut kept, mut absent) = (vec![], vec![], vec![]);
        let mut twice = BTreeMap::<i64, (&Folder, usize)>::new();
        for (p, t) in all.into_iter().zip(there).chain(held) {
            match t {
                There::Same if refused.is_some() => kept.push(p),
                // Another one just like it is still in a bin. It is shown there, so that it can be deleted as well.
                There::Same => match more.get(&p.1.id).and_then(|(f, uid)| Some((bins.iter().find(|b| b.id == *f)?, *uid))) {
                    Some((f, uid)) => { self.store.stays(p.1.id, f, uid)?; twice.entry(f.id).or_insert((f, 0)).1 += 1; }
                    None => self.store.purged(p.1.id)?,
                },
                // Erased before the line dropped, or another app was faster. Looked for in a bin, another message with its id could be found.
                There::Nothing => absent.push(p.1.clone()),
                There::Unknown => { self.store.set_position(p.1.id, bin.id, None)?; self.again |= self.may_repeat(); }
                There::Other => unsure.push(p),
            }
        }
        for (f, n) in twice.into_values() {
            let name = self.name(f)?;
            self.took_back(n!(n, "{n} message was there more than once. One copy was deleted, another is still in “{name}”. Delete it there as well", "{n} messages were there more than once. One copy of each was deleted, others are still in “{name}”. Delete them there as well"));
            self.changed = true;
        }
        let (absent, unread) = self.rescue(imap, folders, absent).await?;
        self.vanished(imap, bins, absent, unread.as_deref()).await?;
        self.unsure(bin, unsure)?;
        if let Some(why) = refused { self.put_back(&why, bin, kept)?; }
        Ok(())
    }
    /// Takes star and labels off messages in a bin. The answer if the server refuses, or if a label that its list leaves out just now cannot be asked: the message would
    /// stay under it, and nobody would know.
    async fn bare(&mut self, imap: &mut Imap, folders: &[Folder], bin: &Folder, all: &[&Placed]) -> Result<Option<String>> {
        self.learn(imap, folders).await?;
        let (more, unasked) = self.unlisted_labels(imap).await?;
        if unasked.is_some() { return Ok(unasked); }
        imap.enter(&bin.path).await?;
        let r = imap.run(Cmd::new(format!("UID STORE {} -FLAGS.SILENT (\\Flagged)", uid_set(&all.iter().map(|(u, _)| *u).collect::<Vec<_>>())))).await?;
        if !r.ok { return Ok(Some(r.text)); }
        let kept = imap.kept(self.store, bin, all).await?;
        let labels: Vec<Folder> = self.own.list.iter().filter(|f| self.own.tags.contains(&f.id)).cloned().chain(more).collect();
        for f in labels { if let Some(why) = self.untag(imap, &f, &kept).await? { return Ok(Some(why)); } }
        Ok(None)
    }
}
