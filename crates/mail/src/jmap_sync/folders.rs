//! The user's own mailboxes on a JMAP server. A message can be in several.

use super::*;
use ugot_core::{folders::{FolderStyle, FoundFolder}, FolderChange};

/// Messages read from the user's mailboxes before the inbox gets its turn again.
const PER_PASS: usize = 300;

impl Worker<'_> {
    pub(super) async fn arrange(&mut self) -> Result<()> {
        self.push_folders(false).await?;
        let v = self.jmap.one("Mailbox/get", json!({ "ids": null, "properties": ["id", "name", "role", "parentId"] })).await?;
        let list = v["list"].as_array().cloned().unwrap_or_default();
        let taken = |m: &Value| self.folders.iter().any(|f| m["id"] == f.path.as_str());
        let mut found = vec![];
        'mailbox: for m in &list {
            if taken(m) || !m["role"].is_null() { continue; }
            let (Some(id), mut name, mut at) = (m["id"].as_str(), String::new(), m) else { continue };
            for _ in 0..20 {
                let own = at["name"].as_str().unwrap_or("?").replace('/', "∕");
                name = if name.is_empty() { own } else { format!("{own}/{name}") };
                let Some(parent) = at["parentId"].as_str() else { break };
                let Some(p) = list.iter().find(|x| x["id"] == parent) else { break };
                // What is inside the bin or the junk is part of it. The inbox is not worth a level.
                if matches!(p["role"].as_str(), Some("trash" | "junk" | "drafts")) || p["id"] == self.folder(Role::Trash).path.as_str() { continue 'mailbox; }
                if p["role"] == "inbox" { break; }
                at = p;
            }
            found.push(FoundFolder { path: id.into(), name });
        }
        self.store.set_folder_style(self.account.id, &FolderStyle::default(), false)?;
        self.store.found_folders(self.account.id, &found)?;
        self.own = self.store.synced_folders(self.account.id)?;
        Ok(())
    }

    /// Make, rename and delete mailboxes as was done here. Deletions wait until the mail has left.
    pub(super) async fn push_folders(&mut self, deletions: bool) -> Result<()> {
        let mut any = false;
        while let Some(f) = self.store.folder_changes(self.account.id)?.into_iter().find(|f| deletions || f.change != Some(FolderChange::Delete)) {
            any = true;
            let what = match f.change { Some(FolderChange::Create) => "create", Some(FolderChange::Rename) => "rename the folder to", _ => "delete" };
            let args = match f.change {
                Some(FolderChange::Create) => {
                    let parent = f.name.rsplit_once('/').and_then(|(p, _)| self.store.user_folders().ok()?.into_iter().find(|x| x.account_id == f.account_id && x.name == p)).map(|p| p.path);
                    json!({ "create": { "m": { "name": f.leaf(), "parentId": parent } } })
                }
                Some(FolderChange::Rename) => json!({ "update": { &f.path: { "name": f.leaf() } } }),
                // Never with mail in it.
                _ => json!({ "destroy": [&f.path], "onDestroyRemoveEmails": false }),
            };
            let v = self.jmap.one("Mailbox/set", args).await?;
            let made = v["created"]["m"]["id"].as_str().map(String::from);
            let gone = v["notDestroyed"][&f.path]["type"] == "notFound";
            let done = match f.change { Some(FolderChange::Create) => made.is_some(), Some(FolderChange::Rename) => v["updated"].as_object().is_some_and(|u| u.contains_key(&f.path)), _ => gone || strings(&v["destroyed"]).contains(&f.path) };
            if done { self.store.folder_done(&f, made.as_deref().unwrap_or(&f.path))?; continue; }
            let why = [&v["notCreated"]["m"], &v["notUpdated"][&f.path], &v["notDestroyed"][&f.path]].into_iter().find(|w| w.is_object()).cloned().unwrap_or_default();
            let why = if why["type"] == "mailboxHasEmail" { "there is mail in it that Ugot does not show" } else { why["description"].as_str().or(why["type"].as_str()).unwrap_or("no reason given") };
            self.store.folder_refused(&f)?;
            self.store.emit(Event::Refused { account_id: self.account.id, text: format!("The mail server did not {what} {}: {}", f.leaf(), crate::one_line(why, 200)) });
        }
        if any { self.own = self.store.synced_folders(self.account.id)?; self.store.emit(Event::Changed); }
        Ok(())
    }

    /// Read mailboxes that were never read, a part at a time. Afterwards `follow` keeps them in step.
    pub(super) async fn fill(&mut self) -> Result<()> {
        let mut budget = PER_PASS;
        for f in self.own.iter().chain(self.spam()).filter(|f| f.last_uid.is_none()).cloned().collect::<Vec<_>>() {
            // Of the junk only what came lately, and not too much of it.
            let spam = f.role == Role::Spam;
            let mut ids = self.query(&f.path, now_ms() - if spam { 30 } else { i64::from(self.days) } * 86_400_000).await?;
            if spam { ids.truncate(200); }
            let known = self.store.remote(self.account.id)?;
            let (here, new): (Vec<String>, Vec<String>) = ids.into_iter().filter(|id| !self.tried.contains(id)).partition(|id| known.get(id).copied().flatten().is_some());
            let part = &new[..new.len().min(budget)];
            self.download(part, |_| false).await?;
            // A draft or a damaged message is not asked for again.
            self.tried.extend(part.iter().cloned());
            budget -= part.len();
            if part.len() < new.len() { self.again = true; return Ok(()); }
            for chunk in here.chunks(self.jmap.max_get) { for s in self.get(chunk).await?.0 { self.apply(&s).await?; } }
            self.store.set_folder_progress(f.id, 1)?;
        }
        self.own = self.store.synced_folders(self.account.id)?;
        self.folders = self.store.folders(self.account.id)?;
        Ok(())
    }

    pub(super) fn put_back(&mut self, why: &str, all: &[&DirtyMessage]) -> Result<()> {
        let mut n = 0;
        for m in all { n += usize::from(self.store.put_back(m.id, m.version)?); }
        if n > 0 { self.changed = true; self.store.emit(Event::Refused { account_id: self.account.id, text: crate::sync::not_accepted(&crate::one_line(why, 200), n) }); }
        Ok(())
    }
}
