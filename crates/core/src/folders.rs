//! The user's own folders and labels.
//!
//! Like everything else they change here first. Sync reads [`Store::folder_changes`],
//! makes the server match, and confirms with [`Store::folder_done`] or takes
//! the change back with [`Store::folder_refused`].

use crate::{actions::FOUND, *};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::collections::{BTreeSet, HashMap};

/// The most levels and letters a folder made here can have.
const DEPTH: usize = 8;
const LETTERS: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderChange { Create, Rename, Delete }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserFolder {
    pub id: i64,
    pub account_id: i64,
    /// What the server calls it, or will once `change` is done. With JMAP its id.
    pub path: String,
    /// Readable, with every folder it is in: "Clients/Acme".
    pub name: String,
    pub change: Option<FolderChange>,
    /// The server's present path while a rename is pending; with JMAP the present name. Otherwise empty.
    pub was: String,
    pub kind: Kind,
}
/// What it is to have mail in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind { /// Mail is in it and nowhere else.
    #[default] Folder, /// Mail has it, wherever it is, and can have several.
    Label, /// The server's own, into which nothing can be put, such as what Proton Mail Bridge has recovered.
    Closed }
impl Kind {
    fn word(self) -> &'static str { match self { Kind::Folder => "", Kind::Label => "label", Kind::Closed => "closed" } }
}
impl UserFolder {
    /// "Acme" of "Clients/Acme".
    pub fn leaf(&self) -> &str { self.name.rsplit('/').next().unwrap_or(&self.name) }
    pub fn depth(&self) -> usize { self.name.matches('/').count() }
}

/// A folder as the server lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundFolder { pub path: String, pub name: String, pub kind: Kind }

/// What became of a message met in a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adopted { /// Has to be downloaded.
    Unknown, /// Known, and now in this folder.
    Here, /// This is a copy of what is shown in the inbox, Sent or the archive.
    Elsewhere }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adrift { pub id: i64, pub message_id: String, pub date: i64 }

/// How a server writes paths. JMAP has no paths, so there it is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FolderStyle { pub delimiter: String, /// Some servers keep everything inside INBOX.
    pub prefix: String, /// Where labels go on a server that has both. Otherwise empty.
    #[serde(default)] pub labels: String }

const COLUMNS: &str = "id, account_id, path, name, change, was, CASE WHEN kind = '' AND (SELECT labels FROM accounts a WHERE a.id = account_id) THEN 'label' ELSE kind END";
fn row(r: &Row) -> rusqlite::Result<UserFolder> {
    let change: String = r.get(4)?;
    Ok(UserFolder { id: r.get(0)?, account_id: r.get(1)?, path: r.get(2)?, name: r.get(3)?, was: r.get(5)?, kind: match r.get_ref(6)?.as_str()? { "label" => Kind::Label, "closed" => Kind::Closed, _ => Kind::Folder },
        change: match change.as_str() { "create" => Some(FolderChange::Create), "rename" => Some(FolderChange::Rename), "delete" => Some(FolderChange::Delete), _ => None } })
}
fn get(c: &Connection, id: i64) -> Result<Option<UserFolder>> { Ok(c.query_row(&format!("SELECT {COLUMNS} FROM folders WHERE id = ? AND role = 'folder'"), [id], row).optional()?) }
fn needed(c: &Connection, id: i64) -> Result<UserFolder> { get(c, id)?.ok_or_else(|| Error::Invalid(t!("That folder is gone").into())) }

/// Those that Bridge does not list just now.
fn absent(c: &Connection, account: i64) -> Result<BTreeSet<i64>> {
    let mut s = c.prepare_cached("SELECT id FROM folders WHERE account_id = ? AND absent")?;
    let v = s.query_map([account], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(v)
}
/// Whether a folder that looks empty may only not be filled yet. Where folders and labels are apart, as with Bridge, also while no mail is missed that is known here.
fn unsteady(c: &Connection, account: i64) -> Result<bool> {
    if crate::store::refilling(c, account, now_ms())? { return Ok(true); }
    Ok(style(c, account)?.is_some_and(|s| !s.labels.is_empty()) && c.query_row("SELECT EXISTS (SELECT 1 FROM folders WHERE account_id = ? AND lost_at IS NOT NULL)", [account], |r| r.get(0))?)
}

/// The folders inside this one.
fn inside(c: &Connection, f: &UserFolder) -> Result<Vec<UserFolder>> {
    let start = format!("{}/", f.name);
    Ok(all(c, f.account_id)?.into_iter().filter(|x| x.kind == f.kind && x.name.starts_with(&start)).collect())
}
fn all(c: &Connection, account: i64) -> Result<Vec<UserFolder>> {
    let mut s = c.prepare_cached(&format!("SELECT {COLUMNS} FROM folders WHERE account_id = ? AND role = 'folder'"))?;
    let v = s.query_map([account], row)?.collect::<rusqlite::Result<_>>()?;
    Ok(v)
}
fn style(c: &Connection, account: i64) -> Result<Option<FolderStyle>> {
    let s: Option<String> = c.query_row("SELECT value FROM settings WHERE key = ?", [style_key(account)], |r| r.get(0)).optional()?;
    Ok(s.map(|s| serde_json::from_str(&s)).transpose()?)
}
fn style_key(account: i64) -> String { format!("folder_style:{account}") }

/// One level of a name as typed.
fn tidy(s: &str, style: &FolderStyle) -> Result<String> {
    let s: String = s.chars().filter(|c| !c.is_control()).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    let bad = |m: String| Err(Error::Invalid(m));
    if s.is_empty() { return bad(t!("Give the folder a name").into()); }
    if s.chars().count() > LETTERS { return bad(t!("A folder name can have at most {LETTERS} letters")); }
    if !style.delimiter.is_empty() && s.contains(&style.delimiter) { return bad(t!("Folder names on this mail server cannot contain \"{}\"", style.delimiter)); }
    if let Some(c) = s.chars().find(|c| matches!(c, '*' | '%' | '\\' | '"')) { return bad(t!("Folder names cannot contain {c}")); }
    Ok(s)
}

/// Mail in its new place. Without labels a message is in one place only. Those that it has stay on it.
pub(crate) fn refile(c: &Connection, message: i64, role: Role, folder: Option<i64>) -> Result<()> {
    let labels: bool = c.prepare_cached("SELECT a.labels FROM messages m JOIN accounts a ON a.id = m.account_id WHERE m.id = ?")?.query_row([message], |r| r.get(0)).optional()?.unwrap_or(false);
    if !labels { c.prepare_cached(&format!("DELETE FROM filed WHERE message_id = ? AND {PLACE}"))?.execute([message])?; }
    if let (Role::Folder, Some(f)) = (role, folder) { c.prepare_cached("INSERT OR IGNORE INTO filed (folder_id, message_id) VALUES (?, ?)")?.execute([f, message])?; }
    Ok(())
}

/// Of `filed`: where a message is, and not a label that it has.
pub(crate) const PLACE: &str = "folder_id NOT IN (SELECT id FROM folders WHERE kind = 'label')";

impl Store {
    /// Every folder of the user, in all accounts, by name. Not those about to be deleted.
    pub fn user_folders(&self) -> Result<Vec<UserFolder>> {
        let c = self.read();
        let mut s = c.prepare_cached(&format!("SELECT {COLUMNS} FROM folders WHERE role = 'folder' AND change != 'delete' AND NOT absent"))?;
        let mut v: Vec<UserFolder> = s.query_map([], row)?.collect::<rusqlite::Result<_>>()?;
        v.sort_by_cached_key(|f| (f.account_id, f.kind == Kind::Label, f.name.to_lowercase().split('/').map(String::from).collect::<Vec<_>>()));
        Ok(v)
    }
    /// Conversations with something unread, per folder. A folder with none is not in it.
    pub fn folder_unread(&self) -> Result<HashMap<i64, usize>> {
        let c = self.read();
        let mut s = c.prepare_cached("SELECT f.folder_id, COUNT(DISTINCT m.thread_id) FROM filed f JOIN messages m ON m.id = f.message_id WHERE f.change >= 0 AND m.seen = 0 AND m.role NOT IN ('trash', 'spam', 'gone') GROUP BY 1")?;
        let v = s.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize)))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    /// `name` can have several levels, "Clients/Acme"; those that are missing are made too. One that exists is simply returned.
    /// Where all folders are labels, it is a label.
    pub fn create_folder(&self, account: i64, name: &str) -> Result<i64> { self.create(account, name, false) }
    /// The same for a label. Where an account has both kinds, labels have no levels.
    pub fn create_label(&self, account: i64, name: &str) -> Result<i64> { self.create(account, name, true) }
    fn create(&self, account: i64, name: &str, label: bool) -> Result<i64> {
        let (id, made) = self.transact(|c| {
            let style = style(c, account)?.ok_or_else(|| Error::Invalid(t!("This account has no folders, or its folders are not known yet").into()))?;
            let both = !style.labels.is_empty();
            let label = label && both;
            if label && name.contains('/') { return Err(Error::Invalid(t!("A label name cannot contain /").into())); }
            let parts: Vec<String> = name.split('/').map(|p| tidy(p, &style)).collect::<Result<_>>()?;
            if parts.len() > DEPTH { return Err(Error::Invalid(t!("That is too many folders inside each other").into())); }
            let (mut path, mut readable, mut last, mut made) = (String::new(), String::new(), 0, false);
            for part in &parts {
                if !readable.is_empty() { readable.push('/'); }
                readable.push_str(part);
                let known = all(c, account)?.into_iter().find(|f| (!both || f.kind == if label { Kind::Label } else { Kind::Folder }) && f.name.to_lowercase() == readable.to_lowercase());
                path = if path.is_empty() { format!("{}{}", if label { &style.labels } else { &style.prefix }, encode(part)) } else { format!("{path}{}{}", style.delimiter, encode(part)) };
                if let Some(f) = known {
                    if absent(c, account)?.contains(&f.id) { return Err(Error::Invalid(t!("The mail server is still filling its folders. Try again later").into())); }
                    if f.change == Some(FolderChange::Delete) { return Err(Error::Invalid(t!("{} is still being deleted. Try again in a moment", f.name))); }
                    (path, readable, last) = (f.path, f.name, f.id);
                    continue;
                }
                if c.query_row("SELECT EXISTS (SELECT 1 FROM folders WHERE account_id = ? AND path = ? COLLATE NOCASE)", params![account, path], |r| r.get(0))? { return Err(Error::Invalid(t!("{part} is a folder that Ugot shows elsewhere"))); }
                // JMAP gives folders their ids, so until then this one goes by an id of our own.
                let stored = if style.delimiter.is_empty() { format!("new:{readable}") } else { path.clone() };
                c.execute("INSERT INTO folders (account_id, path, role, name, change, kind) VALUES (?, ?, 'folder', ?, 'create', ?)", params![account, stored, readable, if label { "label" } else { "" }])?;
                (last, made) = (c.last_insert_rowid(), true);
            }
            Ok((last, made))
        })?;
        if made { self.folders_changed(account); }
        Ok(id)
    }
    /// Changes the last part of its name.
    pub fn rename_folder(&self, id: i64, name: &str) -> Result<()> {
        let account = self.transact(|c| {
            let f = needed(c, id)?;
            if f.kind == Kind::Closed { return Err(Error::Invalid(t!("{} belongs to the mail server and cannot be changed", f.name))); }
            let style = style(c, f.account_id)?.unwrap_or_default();
            if name.contains('/') { return Err(Error::Invalid(t!("A folder name cannot contain /").into())); }
            let leaf = tidy(name, &style)?;
            let readable = match f.name.rsplit_once('/') { Some((p, _)) => format!("{p}/{leaf}"), None => leaf.clone() };
            if readable == f.name { return Ok(None); }
            if all(c, f.account_id)?.iter().any(|x| x.id != id && x.kind == f.kind && x.name.to_lowercase() == readable.to_lowercase()) { return Err(Error::Invalid(t!("There is a folder called {readable} already"))); }
            let jmap = style.delimiter.is_empty();
            let path = if jmap { f.path.clone() } else { match f.path.rsplit_once(style.delimiter.as_str()) { Some((p, _)) => format!("{p}{}{}", style.delimiter, encode(&leaf)), None => encode(&leaf) } };
            for x in inside(c, &f)? {
                let new = if jmap { x.path.clone() } else { format!("{path}{}", x.path.get(f.path.len()..).unwrap_or_default()) };
                let was = if jmap || !x.was.is_empty() || x.change == Some(FolderChange::Create) { x.was.clone() } else { x.path.clone() };
                c.execute("UPDATE folders SET path = ?, name = ?, was = ? WHERE id = ?", params![new, format!("{readable}{}", &x.name[f.name.len()..]), was, x.id])?;
            }
            let was = if !f.was.is_empty() { f.was.clone() } else if jmap { f.leaf().to_string() } else { f.path.clone() };
            // One the server has never heard of is simply made with the new name.
            if f.change == Some(FolderChange::Create) { c.execute("UPDATE folders SET path = ?, name = ? WHERE id = ?", params![path, readable, id])?; }
            // Back to what it was called: nothing left to do.
            else if was == if jmap { leaf } else { path.clone() } { c.execute("UPDATE folders SET path = ?, name = ?, change = '', was = '' WHERE id = ?", params![path, readable, id])?; }
            else { c.execute("UPDATE folders SET path = ?, name = ?, change = 'rename', was = ? WHERE id = ?", params![path, readable, was, id])?; }
            Ok(Some(f.account_id))
        })?;
        if let Some(a) = account { self.folders_changed(a); }
        Ok(())
    }
    /// Never deletes mail: a folder has to be empty, while a label is only taken off its mail.
    pub fn delete_folder(&self, id: i64) -> Result<()> {
        let account = self.transact(|c| {
            let f = needed(c, id)?;
            if f.kind == Kind::Closed { return Err(Error::Invalid(t!("{} belongs to the mail server and cannot be changed", f.name))); }
            if f.change != Some(FolderChange::Create) && unsteady(c, f.account_id)? { return Err(Error::Invalid(t!("The mail server is still filling its folders. Try again later").into())); }
            // Mail that is nowhere but under this label, as on Proton, goes to the archive, or nobody would find it again.
            if f.kind == Kind::Label { c.execute(&format!("UPDATE messages SET {}, role = 'archive' WHERE folder_id = ? AND role = 'folder'", crate::actions::DIRTY), [id])?; }
            else {
                let used: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM filed WHERE folder_id = ?1) OR EXISTS (SELECT 1 FROM messages WHERE folder_id = ?1 AND dirty = 0)", [id], |r| r.get(0))?;
                if used { return Err(Error::Invalid(t!("{} is not empty. Move its mail somewhere else first", f.leaf()))); }
                if inside(c, &f)?.iter().any(|x| x.change != Some(FolderChange::Delete)) { return Err(Error::Invalid(t!("{} has folders in it. Delete those first", f.leaf()))); }
            }
            if f.change == Some(FolderChange::Create) { c.execute("DELETE FROM folders WHERE id = ?", [id])?; }
            else { c.execute("UPDATE folders SET change = 'delete' WHERE id = ?", [id])?; }
            Ok(f.account_id)
        })?;
        self.folders_changed(account);
        Ok(())
    }
    fn folders_changed(&self, account_id: i64) {
        self.emit(Event::Changed);
        self.emit(Event::LocalChange { account_id });
    }

    // ----------------------------------------------------------------- sync

    pub fn folder_style(&self, account: i64) -> Result<FolderStyle> { Ok(style(&self.write(), account)?.unwrap_or_default()) }
    /// Whether a folder that looks empty may only not be filled yet, so that none can be deleted.
    pub fn unsteady(&self, account: i64) -> Result<bool> { unsteady(&self.write(), account) }
    /// Mail that is nowhere but under this label goes to the archive before the label can go. True while there still is some.
    pub fn leave_label(&self, id: i64) -> Result<bool> {
        self.transact(|c| {
            c.execute(&format!("UPDATE messages SET {}, role = 'archive' WHERE folder_id = ? AND role = 'folder'", crate::actions::DIRTY), [id])?;
            Ok(c.query_row("SELECT EXISTS (SELECT 1 FROM messages WHERE folder_id = ?)", [id], |r| r.get(0))?)
        })
    }
    pub fn set_folder_style(&self, account: i64, style: &FolderStyle, labels: bool) -> Result<()> {
        self.set_setting(&style_key(account), style)?;
        self.write().execute("UPDATE accounts SET labels = ?1 WHERE id = ?2 AND labels != ?1", params![labels, account])?;
        Ok(())
    }
    /// The user's folders as places to sync, under the names the server has for them now. Not those it has never heard of.
    pub fn synced_folders(&self, account: i64) -> Result<Vec<Folder>> {
        let c = self.write();
        let jmap = style(&c, account)?.is_some_and(|s| s.delimiter.is_empty());
        let mut s = c.prepare_cached("SELECT id, account_id, path, role, uid_validity, last_uid, was FROM folders WHERE account_id = ? AND role = 'folder' AND change != 'create' AND NOT absent ORDER BY path")?;
        let v = s.query_map([account], |r| {
            // With JMAP it is only a name, and the path is an id that stays.
            let was: String = if jmap { String::new() } else { r.get(6)? };
            Ok(Folder { id: r.get(0)?, account_id: r.get(1)?, path: r.get(2)?, role: r.get(3)?, uid_validity: r.get(4)?, last_uid: r.get(5)? }).map(|f| if was.is_empty() { f } else { Folder { path: was, ..f } })
        })?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
    /// What the server does not have yet, in the order it has to happen.
    pub fn folder_changes(&self, account: i64) -> Result<Vec<UserFolder>> {
        let c = self.write();
        let away = absent(&c, account)?;
        let mut v: Vec<UserFolder> = all(&c, account)?.into_iter().filter(|f| f.change.is_some() && !away.contains(&f.id)).collect();
        v.sort_by_key(|f| match f.change { Some(FolderChange::Rename) => (0, f.depth() as i32), Some(FolderChange::Create) => (1, f.depth() as i32), _ => (2, -(f.depth() as i32)) });
        Ok(v)
    }
    /// The server did `f.change`. `path` is what it now calls the folder.
    pub fn folder_done(&self, f: &UserFolder, path: &str) -> Result<()> {
        self.transact(|c| {
            let Some(now) = get(c, f.id)? else { return Ok(()) };
            match f.change {
                Some(FolderChange::Delete) => { c.execute("DELETE FROM folders WHERE id = ?", [f.id])?; }
                Some(FolderChange::Create) => {
                    // Renamed again while the server was busy: that is still to do.
                    let (change, was) = if now.change == Some(FolderChange::Delete) { ("delete", "") } else if now.path == f.path && now.name == f.name { ("", "") } else { ("rename", if path == f.path { path } else { f.leaf() }) };
                    let new = if now.path == f.path { path } else { &now.path };
                    c.execute("UPDATE folders SET path = ?, change = ?, was = ? WHERE id = ?", params![new, change, was, f.id])?;
                }
                Some(FolderChange::Rename) => {
                    let jmap = f.path == now.path && f.was != f.path && style(c, f.account_id)?.is_some_and(|s| s.delimiter.is_empty());
                    let same = now.path == f.path && now.name == f.name;
                    if same && now.change == Some(FolderChange::Rename) { c.execute("UPDATE folders SET change = '', was = '' WHERE id = ?", [f.id])?; }
                    else { c.execute("UPDATE folders SET was = ? WHERE id = ?", params![if jmap { f.leaf() } else { &f.path }, f.id])?; }
                    if !jmap {
                        // What is inside moved along with it.
                        for x in all(c, f.account_id)?.into_iter().filter(|x| x.id != f.id && x.was.starts_with(&f.was) && x.was.len() > f.was.len()) {
                            let was = format!("{}{}", f.path, &x.was[f.was.len()..]);
                            c.execute("UPDATE folders SET was = ? WHERE id = ?", params![if was == x.path { "" } else { &was }, x.id])?;
                        }
                    }
                }
                None => {}
            }
            Ok(())
        })
    }
    /// The server would not do `f.change`, so things go back to how they were.
    pub fn folder_refused(&self, f: &UserFolder) -> Result<()> {
        self.transact(|c| {
            match f.change {
                Some(FolderChange::Delete) => { c.execute("UPDATE folders SET change = '' WHERE id = ?", [f.id])?; }
                Some(FolderChange::Create) => {
                    // Nor can there be anything in it then.
                    let new: Vec<i64> = inside(c, f)?.into_iter().filter(|x| x.change == Some(FolderChange::Create)).map(|x| x.id).chain([f.id]).collect();
                    for folder in new {
                        let ids: Vec<i64> = { let mut s = c.prepare_cached("SELECT message_id FROM filed WHERE folder_id = ?")?; let v = s.query_map([folder], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?; v };
                        for id in ids { put_back(c, id)?; }
                        c.execute("DELETE FROM folders WHERE id = ?", [folder])?;
                    }
                }
                Some(FolderChange::Rename) => {
                    let jmap = style(c, f.account_id)?.is_some_and(|s| s.delimiter.is_empty());
                    let Some(now) = get(c, f.id)? else { return Ok(()) };
                    let leaf = if jmap { f.was.clone() } else { decode(f.was.rsplit(style(c, f.account_id)?.unwrap_or_default().delimiter.as_str()).next().unwrap_or(&f.was)) };
                    let name = match now.name.rsplit_once('/') { Some((p, _)) => format!("{p}/{leaf}"), None => leaf };
                    for x in inside(c, &now)? {
                        let path = if jmap { x.path.clone() } else { format!("{}{}", f.was, x.path.get(now.path.len()..).unwrap_or_default()) };
                        let was = if x.was == path { String::new() } else { x.was.clone() };
                        c.execute("UPDATE folders SET path = ?, name = ?, was = ? WHERE id = ?", params![path, format!("{name}{}", &x.name[now.name.len()..]), was, x.id])?;
                    }
                    c.execute("UPDATE folders SET path = ?, name = ?, change = '', was = '' WHERE id = ?", params![if jmap { &now.path } else { &f.was }, name, f.id])?;
                }
                None => {}
            }
            Ok(())
        })?;
        self.emit(Event::Changed);
        Ok(())
    }
    /// The server's folders, all of them. New ones are added, those it no longer has are forgotten. Tells whether anything differs.
    pub fn found_folders(&self, account: i64, found: &[FoundFolder]) -> Result<bool> {
        let differs = self.transact(|c| {
            let (known, mut differs, away) = (all(c, account)?, false, absent(c, account)?);
            let both = style(c, account)?.is_some_and(|s| !s.labels.is_empty());
            for f in &known {
                let there = if f.was.is_empty() || f.path.is_empty() { &f.path } else { &f.was };
                let jmap_rename = f.change == Some(FolderChange::Rename) && found.iter().any(|x| x.path == f.path);
                if f.change == Some(FolderChange::Create) || jmap_rename || found.iter().any(|x| x.path == *there) { continue; }
                // Bridge without its cache lists its folders one by one. What is known only here waits for them.
                if both && f.change != Some(FolderChange::Delete) && c.query_row("SELECT EXISTS (SELECT 1 FROM messages WHERE folder_id = ?1) OR EXISTS (SELECT 1 FROM filed f JOIN messages m ON m.id = f.message_id WHERE f.folder_id = ?1 AND (f.change != 0 OR m.dirty != 0))", [f.id], |r| r.get(0))? {
                    if !away.contains(&f.id) {
                        c.execute("UPDATE messages SET uid = NULL WHERE folder_id = ?", [f.id])?;
                        c.execute("UPDATE folders SET absent = 1, lost_at = ?1, looks = 0, looked_at = ?1, missing = -1, uid_validity = NULL, last_uid = NULL WHERE id = ?2", params![now_ms(), f.id])?;
                        differs = true;
                        continue;
                    }
                    if !crate::store::looked(c, f.id, now_ms())? { continue; }
                }
                // Its messages lose their place. They are looked for in the other folders before they are given up.
                c.execute("UPDATE messages SET uid = NULL WHERE folder_id = ?", [f.id])?;
                c.execute("DELETE FROM folders WHERE id = ?", [f.id])?;
                differs = true;
            }
            for x in found {
                let kind = x.kind.word();
                differs |= c.execute("UPDATE folders SET absent = 0, lost_at = ?1, looks = 0, looked_at = ?1, missing = -1 WHERE account_id = ?2 AND role = 'folder' AND absent AND (path = ?3 OR was = ?3)", params![now_ms(), account, x.path])? > 0;
                // It is no label after all, so mail is in it. What is somewhere else is not in it, and all of it is read once more.
                if x.kind != Kind::Label { if let Some(id) = c.query_row("SELECT id FROM folders WHERE account_id = ?1 AND role = 'folder' AND (path = ?2 OR was = ?2) AND kind = 'label'", params![account, x.path], |r| r.get::<_, i64>(0)).optional()? {
                    c.execute(&format!("DELETE FROM filed WHERE folder_id = ?1 AND NOT EXISTS (SELECT 1 FROM messages m WHERE m.id = filed.message_id AND m.folder_id = ?1 AND m.role = 'folder' AND NOT EXISTS (SELECT 1 FROM filed o WHERE o.message_id = m.id AND o.folder_id != ?1 AND o.{PLACE}))"), [id])?;
                    c.execute("UPDATE filed SET change = 0 WHERE folder_id = ?", [id])?;
                    c.execute("UPDATE folders SET last_uid = NULL WHERE id = ?", [id])?;
                    differs = true;
                } }
                // It is a label, which an older Ugot took for a folder: the mail under it is somewhere else, and that is looked for.
                if c.execute("UPDATE folders SET kind = ?1 WHERE account_id = ?2 AND role = 'folder' AND (path = ?3 OR was = ?3) AND kind != ?1", params![kind, account, x.path])? > 0 && x.kind == Kind::Label {
                    c.execute("UPDATE messages SET folder_id = NULL, uid = NULL WHERE folder_id IN (SELECT id FROM folders WHERE account_id = ? AND path = ?)", params![account, x.path])?;
                    differs = true;
                }
                match known.iter().find(|f| f.path == x.path || f.was == x.path) {
                    Some(f) if f.change.is_none() && f.was.is_empty() && f.name != x.name => { c.execute("UPDATE folders SET name = ? WHERE id = ?", params![x.name, f.id])?; differs = true; }
                    Some(f) if f.change == Some(FolderChange::Create) => { c.execute("UPDATE folders SET change = '' WHERE id = ?", [f.id])?; differs = true; }
                    Some(_) => {}
                    None => differs |= c.execute("INSERT INTO folders (account_id, path, role, name, kind) VALUES (?, ?, 'folder', ?, ?) ON CONFLICT DO NOTHING", params![account, x.path, x.name, kind])? > 0,
                }
            }
            Ok(differs)
        })?;
        if differs { self.emit(Event::Changed); }
        Ok(differs)
    }

    /// Accounts that have folders and labels, each a kind of its own.
    pub fn have_both(&self) -> Result<BTreeSet<i64>> {
        let c = self.read();
        let mut s = c.prepare_cached("SELECT CAST(substr(key, 14) AS INTEGER) FROM settings WHERE key GLOB 'folder_style:*' AND json_extract(value, '$.labels') != ''")?;
        let v = s.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
    /// Which of the account's folders are labels beside its folders.
    pub fn labels(&self, account: i64) -> Result<BTreeSet<i64>> {
        let c = self.write();
        let mut s = c.prepare_cached("SELECT id FROM folders WHERE account_id = ? AND kind = 'label'")?;
        let v = s.query_map([account], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
    /// All that the server has under a label, as numbers there and Message-IDs. Tells whether that changed anything, and which of them are not here at all.
    pub fn labelled(&self, label: &Folder, there: &HashMap<u32, String>) -> Result<(bool, Vec<u32>)> {
        self.transact(|c| {
            let (mut changed, mut unknown, mut has) = (false, vec![], BTreeSet::new());
            let mut find = c.prepare_cached("SELECT id, dirty, folder_id IS ?3 AND uid IS NULL FROM messages WHERE account_id = ?1 AND message_id = ?2")?;
            for (uid, message_id) in there {
                let Some((id, dirty, lost)) = find.query_row(params![label.account_id, message_id, label.id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, bool>(2)?))).optional()? else { unknown.push(*uid); continue };
                has.insert(id);
                if lost { c.execute(&format!("UPDATE messages SET uid = ?, {FOUND} WHERE id = ?"), params![uid, id])?; }
                // What the user has changed and the server not heard yet is left alone.
                if dirty == 0 { changed |= c.prepare_cached("INSERT OR IGNORE INTO filed (folder_id, message_id) VALUES (?, ?)")?.execute([label.id, id])? > 0; }
            }
            let had: Vec<i64> = {
                let mut s = c.prepare_cached("SELECT f.message_id FROM filed f JOIN messages m ON m.id = f.message_id WHERE f.folder_id = ? AND f.change = 0 AND m.dirty = 0 AND m.message_id NOT LIKE '%@ugot.local>'")?;
                let v = s.query_map([label.id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
                v
            };
            for id in had.into_iter().filter(|id| !has.contains(id)) { changed |= c.execute("DELETE FROM filed WHERE folder_id = ? AND message_id = ?", [label.id, id])? > 0; }
            Ok((changed, unknown))
        })
    }

    /// The labels each message in this place has here, leaving out what waits to be sent.
    pub fn labels_of(&self, folder_id: i64) -> Result<HashMap<i64, BTreeSet<i64>>> {
        let c = self.write();
        let mut s = c.prepare_cached("SELECT f.message_id, f.folder_id FROM filed f JOIN messages m ON m.id = f.message_id WHERE m.folder_id = ? AND m.dirty = 0")?;
        let mut out: HashMap<i64, BTreeSet<i64>> = HashMap::new();
        for r in s.query_map([folder_id], |r| Ok((r.get(0)?, r.get(1)?)))? { let (m, f) = r?; out.entry(m).or_default().insert(f); }
        Ok(out)
    }
    /// The folders the server says the message is in.
    pub fn set_filed(&self, message_id: i64, folders: &BTreeSet<i64>) -> Result<()> {
        self.transact(|c| {
            if !c.query_row("SELECT EXISTS (SELECT 1 FROM messages WHERE id = ? AND dirty = 0)", [message_id], |r| r.get(0))? { return Ok(()); }
            c.execute("DELETE FROM filed WHERE message_id = ?", [message_id])?;
            for f in folders { c.execute("INSERT OR IGNORE INTO filed (folder_id, message_id) SELECT id, ? FROM folders WHERE id = ?", [message_id, *f])?; }
            Ok(())
        })
    }
    /// The server refused what was wanted for this message: back to where it really is. False if the user changed it again since.
    pub fn put_back(&self, id: i64, version: i64) -> Result<bool> {
        self.transact(|c| {
            if !c.query_row("SELECT EXISTS (SELECT 1 FROM messages WHERE id = ? AND dirty = ?)", [id, version], |r| r.get(0))? { return Ok(false); }
            put_back(c, id)?;
            c.execute("UPDATE messages SET dirty = 0 WHERE id = ?", [id])?;
            Ok(true)
        })
    }
    /// Mail that was in a folder and is no longer where it was. It is shown in no list, but found by a search.
    pub fn adrift(&self, account: i64) -> Result<Vec<Adrift>> {
        let c = self.write();
        let mut s = c.prepare_cached("SELECT id, message_id, date FROM messages WHERE account_id = ? AND (folder_id IS NULL OR folder_id IN (SELECT id FROM folders WHERE absent)) AND role = 'folder' AND dirty = 0")?;
        let v = s.query_map([account], |r| Ok(Adrift { id: r.get(0)?, message_id: r.get(1)?, date: r.get(2)? }))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
    /// The same for all of a folder that were not found when it was read again. Tells whether there were any.
    pub fn unplace(&self, folder_id: i64) -> Result<bool> {
        self.transact(|c| {
            c.execute(&format!("DELETE FROM filed WHERE message_id IN (SELECT id FROM messages WHERE folder_id = ? AND uid IS NULL AND dirty = 0) AND {PLACE}"), [folder_id])?;
            Ok(c.execute("UPDATE messages SET folder_id = NULL, role = 'folder' WHERE folder_id = ? AND uid IS NULL AND dirty = 0", [folder_id])? > 0)
        })
    }
    /// A message seen in a folder. When it is known and not shown elsewhere, this is now its place.
    pub fn adopt(&self, account: i64, message_id: &str, folder: &Folder, uid: u32, seen: bool, flagged: bool) -> Result<Adopted> {
        let mut odd = false;
        let r = self.transact(|c| {
            let old = c.prepare_cached("SELECT id, role, folder_id, uid IS NOT NULL, dirty FROM messages WHERE account_id = ? AND message_id = ?")?
                .query_row(params![account, message_id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Role>(1)?, r.get::<_, Option<i64>>(2)?, r.get::<_, bool>(3)?, r.get::<_, i64>(4)?))).optional()?;
            let Some((id, role, at, placed, dirty)) = old else { return Ok(Adopted::Unknown) };
            // About to be deleted for good, but another app has taken it out of the bin: it stays, as in `ingest`.
            if role == Role::Gone && !matches!(folder.role, Role::Trash | Role::Spam) {
                rescue(c, id, (folder.id, folder.role), uid, (seen, flagged))?;
                odd = true;
                return Ok(Adopted::Here);
            }
            // In a bin only the one that was chosen may be erased. Which that is needs a look into every folder, see `find_again`.
            if role == Role::Gone { return Ok(Adopted::Elsewhere); }
            // Kept from another server: the names of its attachments have to be read anew.
            if at.is_none() && role != Role::Folder { return Ok(Adopted::Unknown); }
            if placed && (dirty != 0 || matches!(role, Role::Inbox | Role::Sent | Role::Archive)) { return Ok(Adopted::Elsewhere); }
            c.execute(&format!("UPDATE messages SET folder_id = ?, uid = ?, {FOUND} WHERE id = ?"), params![folder.id, uid, id])?;
            if dirty == 0 {
                c.execute("UPDATE messages SET role = ?, seen = ?, flagged = ? WHERE id = ?", params![folder.role, seen, flagged, id])?;
                refile(c, id, folder.role, Some(folder.id))?;
            }
            Ok(Adopted::Here)
        })?;
        if odd { self.told_rescued(account, folder.id)?; }
        Ok(r)
    }
    /// Changed here, but on no server. Mail that is only here must not get lost among folders.
    pub fn settle(&self, id: i64, version: i64) -> Result<()> {
        self.clear_dirty(id, version)?;
        self.transact(|c| {
            if c.execute("UPDATE messages SET role = 'archive' WHERE id = ? AND dirty = 0 AND folder_id IS NULL AND role = 'folder'", [id])? > 0 { c.execute(&format!("DELETE FROM filed WHERE message_id = ? AND {PLACE}"), [id])?; }
            Ok(())
        })
    }
    /// To be deleted for good, but nobody knows where it is. So it stays, is looked for, and shown where it turns up.
    /// With labels nobody looks for it, and it would come back in the archive each time, so there it is forgotten here.
    /// False if its place was on a server that this account no longer uses: then it is gone, and there is nothing to tell.
    pub fn unplaced(&self, id: i64) -> Result<bool> {
        self.transact(|c| {
            if c.execute("DELETE FROM messages WHERE id = ? AND role = 'gone' AND traced < 0", [id])? > 0 { return Ok(false); }
            if c.execute("DELETE FROM messages WHERE id = ? AND role = 'gone' AND (SELECT labels FROM accounts a WHERE a.id = account_id)", [id])? > 0 { return Ok(true); }
            c.execute(&format!("UPDATE messages SET role = 'folder', dirty = 0, {} WHERE id = ? AND role = 'gone'", crate::actions::ANEW), [id])?;
            refile(c, id, Role::Folder, None)?;
            Ok(true)
        })
    }
    pub fn set_adrift(&self, id: i64) -> Result<()> {
        self.transact(|c| {
            if c.execute("UPDATE messages SET folder_id = NULL, uid = NULL, role = 'folder' WHERE id = ? AND dirty = 0", [id])? > 0 { c.execute(&format!("DELETE FROM filed WHERE message_id = ? AND {PLACE}"), [id])?; }
            Ok(())
        })
    }
}

/// A message about to be deleted for good stays, here.
pub(crate) fn rescue(c: &Connection, id: i64, (folder, role): (i64, Role), uid: u32, (seen, flagged): (bool, bool)) -> Result<()> {
    c.execute("UPDATE messages SET folder_id = ?, uid = ?, role = ?, seen = ?, flagged = ?, dirty = 0, erasing = 0, traced = 1 WHERE id = ?", params![folder, uid, role, seen, flagged, id])?;
    refile(c, id, role, Some(folder))
}

fn put_back(c: &Connection, id: i64) -> Result<()> {
    let at: Option<(i64, Role)> = c.query_row("SELECT f.id, f.role FROM messages m JOIN folders f ON f.id = m.folder_id WHERE m.id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    c.execute("DELETE FROM filed WHERE message_id = ? AND change = 1", [id])?;
    c.execute("UPDATE filed SET change = 0 WHERE message_id = ?", [id])?;
    if let Some((folder, role)) = at {
        c.execute("UPDATE messages SET role = ? WHERE id = ?", params![role, id])?;
        refile(c, id, role, Some(folder))?;
    }
    Ok(())
}

// ------------------------------------------------------------------- names

/// Modified UTF-7, how IMAP writes names: "Año & más" is "A&APE-o &- m&AOE-s".
pub fn encode(s: &str) -> String {
    use base64::{prelude::BASE64_STANDARD_NO_PAD, Engine as _};
    let (mut out, mut odd) = (String::new(), Vec::<u8>::new());
    let flush = |odd: &mut Vec<u8>, out: &mut String| if !odd.is_empty() { *out += &format!("&{}-", BASE64_STANDARD_NO_PAD.encode(&*odd).replace('/', ",")); odd.clear(); };
    for c in s.chars() {
        if (' '..='~').contains(&c) { flush(&mut odd, &mut out); if c == '&' { out += "&-" } else { out.push(c) } }
        else { for u in c.encode_utf16(&mut [0; 2]) { odd.extend(u.to_be_bytes()) } }
    }
    flush(&mut odd, &mut out);
    out
}
/// A name that is not proper modified UTF-7 is shown as it is: some servers send UTF-8.
pub fn decode(s: &str) -> String {
    use base64::{alphabet, engine::{general_purpose::{GeneralPurpose, GeneralPurposeConfig}, DecodePaddingMode}, Engine as _};
    // Lenient about bits left over at the end, as other apps write them.
    let engine = GeneralPurpose::new(&alphabet::STANDARD, GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent).with_decode_allow_trailing_bits(true));
    let read = || -> Option<String> {
        let (mut out, mut rest) = (String::new(), s);
        while let Some((plain, after)) = rest.split_once('&') {
            out += plain;
            let (code, next) = after.split_once('-')?;
            if code.is_empty() { out.push('&') } else {
                let b = engine.decode(code.replace(',', "/")).ok()?;
                let units: Vec<u16> = b.chunks_exact(2).map(|p| u16::from_be_bytes([p[0], p[1]])).collect();
                out += &String::from_utf16(&units).ok()?;
            }
            rest = next;
        }
        Some(out + rest)
    };
    let name: String = read().unwrap_or_else(|| s.into()).chars().filter(|c| !c.is_control()).collect();
    if name.trim().is_empty() { "?".into() } else { name }
}
/// "Clients/Acme" from what the server calls it.
pub fn readable(path: &str, style: &FolderStyle) -> String {
    let path = path.strip_prefix(style.prefix.as_str()).unwrap_or(path);
    if style.delimiter.is_empty() { return decode(path); }
    // A slash that does not separate anything must not look as if it did.
    path.split(style.delimiter.as_str()).map(|p| decode(p).replace('/', "∕")).collect::<Vec<_>>().join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_survive_the_way_to_the_server_and_back() {
        for (name, wire) in [("Año & más", "A&APE-o &- m&AOE-s"), ("Входящие", "&BBIERQQ+BDQETwRJBDgENQ-"), ("台北", "&U,BTFw-"), ("🎉", "&2DzfiQ-"), ("Work", "Work")] {
            assert_eq!((encode(name).as_str(), decode(wire).as_str()), (wire, name));
        }
        assert_eq!((decode("a&b"), decode("&@-"), decode("Büro"), decode("&2Dw-")), ("a&b".into(), "&@-".into(), "Büro".into(), "&2Dw-".into()));
        let style = FolderStyle { delimiter: ".".into(), prefix: "INBOX.".into(), ..Default::default() };
        assert_eq!(readable("INBOX.Clients.A&AOE-/B", &style), "Clients/Aá∕B");
    }
}
