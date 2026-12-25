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
        match self.visit(imap, f, folders, &mut MOST.clone()).await {
            Ok(true) => {}
            Ok(false) => { self.junked = None; self.again |= self.may_repeat(); }
            // Renamed or deleted in another app. It is looked for again with the next connection.
            Err(Error::Server(e)) => { log::warn!("account {}: the junk folder could not be read: {e}", self.account.id); self.store.forget_folder(f.id)?; }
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

    /// Deletes for good. Nothing is erased whose Message-ID was not checked a moment before.
    pub(super) async fn erase(&mut self, imap: &mut Imap, folders: &[Folder], from: &Folder, all: &[Placed]) -> Result<()> {
        if !is_bin(from.role) {
            // It was in the bin, and another app has taken it out since.
            let (rescued, waiting): (Vec<&Placed>, Vec<&Placed>) = all.iter().partition(|(_, m)| folders.iter().any(|f| Some(f.id) == m.folder_id && is_bin(f.role)));
            for (_, m) in rescued { self.store.put_back(m.id, m.version)?; self.changed = true; }
            // Thrown away here, but the server has not heard of it. Through the bin, because erasing from the inbox only archives in Gmail.
            let waiting: Vec<Placed> = waiting.into_iter().cloned().collect();
            let Some(bin) = folders.iter().find(|f| f.role == Role::Trash) else { return Ok(()) };
            for batch in waiting.chunks(200) { self.push_batch(imap, from, bin, (batch[0].1.seen, batch[0].1.flagged), &[], batch).await?; }
            self.again |= !waiting.is_empty() && self.may_repeat();
            return Ok(());
        }
        if !imap.has("UIDPLUS") { return self.put_back("this server has no safe way to delete single messages for good", from, all); }
        for batch in all.chunks(200) {
            let now = imap.select(&from.path).await?;
            if from.uid_validity.is_some_and(|v| v != now.validity) { for (_, m) in batch { self.store.set_position(m.id, from.id, None)?; } self.again |= self.may_repeat(); continue; }
            let there: HashMap<u32, Option<String>> = imap.fetch(&uid_set(&batch.iter().map(|(u, _)| *u).collect::<Vec<_>>()), "(UID ENVELOPE)").await?.0.iter().map(|i| (i.uid(), envelope_id(i))).collect();
            let (same, other): (Vec<&Placed>, Vec<&Placed>) = batch.iter().partition(|(u, m)| there.get(u).is_some_and(|id| id.as_ref().map_or(mime::is_made_up(&m.message_id), |id| *id == m.message_id)));
            for (_, m) in other { self.store.set_position(m.id, from.id, None)?; self.again |= self.may_repeat(); }
            if same.is_empty() { continue; }
            let set = uid_set(&same.iter().map(|(u, _)| *u).collect::<Vec<_>>());
            let mut r = imap.run(Cmd::new(format!("UID STORE {set} +FLAGS.SILENT (\\Deleted)"))).await?;
            if r.ok { r = imap.run(Cmd::new(format!("UID EXPUNGE {set}"))).await?; }
            if !r.ok {
                imap.run(Cmd::new(format!("UID STORE {set} -FLAGS.SILENT (\\Deleted)"))).await?;
                self.put_back(&r.text, from, same)?;
                continue;
            }
            for (_, m) in same { self.store.purged(m.id)?; }
        }
        Ok(())
    }
}
