use crate::{script::apart, *};
use rusqlite::{params, Connection, InterruptHandle, OptionalExtension, Row, TransactionBehavior};
use std::{path::Path, sync::{Arc, Mutex, MutexGuard}, time::Duration};
use tokio::sync::broadcast;

/// Each step brings the database one version further. Never change one that has shipped.
const STEPS: &[&str] = &[include_str!("schema.sql"), include_str!("remote.sql"), include_str!("groups.sql"), include_str!("tabs.sql"), include_str!("nested.sql"), include_str!("folders.sql"), include_str!("people.sql"), include_str!("daily.sql"), include_str!("later.sql"), include_str!("speed.sql"), include_str!("script.sql")];

/// The local mail database. Cheap to clone; every method is blocking but local
/// (typically well under a millisecond), so call it from wherever is convenient.
#[derive(Clone)]
pub struct Store { inner: Arc<Inner>, lane: Lane }
struct Inner { writer: Mutex<Connection>, readers: Vec<Mutex<Connection>>, stop_search: Option<InterruptHandle>, events: broadcast::Sender<Event> }

/// Reading has several connections, so that a long question holds up only its own kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lane { /// Short ones, for which somebody waits.
    #[default] Front, /// Everything again, after something changed.
    Back, /// Can be cut short, see [`Store::stop_search`].
    Search, /// The one that writes, if it is free just now, or else [`Lane::Front`]. What it has read stays valid, while every change makes the others forget.
    Warm }

impl Store {
    pub fn open(path: &Path, key: &[u8; 32]) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::Invalid(format!("could not create {}: {e}", dir.display())))?;
            #[cfg(unix)]
            { use std::os::unix::fs::PermissionsExt; let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)); }
        }
        let connect = || -> Result<Connection> {
            let c = Connection::open(path)?;
            let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
            c.execute_batch(&format!("PRAGMA key = \"x'{hex}'\";"))?;
            c.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(())).map_err(|_| Error::Invalid(t!("the mail database could not be unlocked with this key").into()))?;
            c.busy_timeout(Duration::from_secs(10))?;
            c.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON; PRAGMA temp_store = MEMORY; PRAGMA cache_size = -65536;")?;
            c.set_prepared_statement_cache_capacity(64);
            Ok(c)
        };
        let writer = connect()?;
        migrate(&writer)?;
        // [`Store::tidy`] comes first where there is somebody to call it.
        writer.execute_batch("PRAGMA wal_autocheckpoint = 8000;")?;
        // Connections of their own, so scrolling never waits for a sync that is writing.
        let readers = [connect()?, connect()?, connect()?];
        for (c, kib) in readers[1..].iter().zip([32768, 16384]) { c.execute_batch(&format!("PRAGMA cache_size = -{kib};"))?; }
        Self::with(writer, readers.into())
    }

    pub fn open_in_memory() -> Result<Self> {
        let c = Connection::open_in_memory()?;
        c.execute_batch("PRAGMA foreign_keys = ON;")?;
        migrate(&c)?;
        Self::with(c, vec![])
    }

    /// The same database, read over another connection.
    pub fn lane(&self, lane: Lane) -> Self { Self { inner: self.inner.clone(), lane } }
    /// Whoever is searching in [`Lane::Search`] gets an error, because nobody waits for the answer any more.
    pub fn stop_search(&self) { if let Some(h) = &self.inner.stop_search { h.interrupt() } }

    fn with(writer: Connection, readers: Vec<Connection>) -> Result<Self> {
        let stop_search = readers.get(Lane::Search as usize).map(|c| c.get_interrupt_handle());
        Ok(Self { lane: Lane::Front, inner: Arc::new(Inner { writer: Mutex::new(writer), readers: readers.into_iter().map(Mutex::new).collect(), stop_search, events: broadcast::channel(1024).0 }) })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> { self.inner.events.subscribe() }
    pub fn emit(&self, e: Event) { let _ = self.inner.events.send(e); }

    pub(crate) fn write(&self) -> MutexGuard<'_, Connection> { self.inner.writer.lock().unwrap_or_else(|e| e.into_inner()) }
    pub(crate) fn read(&self) -> MutexGuard<'_, Connection> {
        if self.lane == Lane::Warm {
            if let Ok(c) = self.inner.writer.try_lock() { return c }
        }
        self.inner.readers.get(if self.lane == Lane::Warm { 0 } else { self.lane as usize }).unwrap_or(&self.inner.writer).lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Brings what was written from the log to its place, which waits for the disk. Holds up nobody, so better here than after some key press.
    pub fn tidy(&self) {
        if self.inner.readers.is_empty() || self.lane == Lane::Front { return }
        // Nothing is lost if it cannot now: the log stays until the next time.
        let _ = self.read().query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()));
    }
    /// Reads once what the lists are made of, a little at a time, so that the first visit to each is as quick as the second.
    pub fn warm_up(&self) {
        if self.inner.readers.is_empty() { return }
        const STEP: i64 = 2000;
        let last: i64 = self.read().query_row("SELECT COALESCE(MAX(id), 0) FROM threads", [], |r| r.get(0)).unwrap_or(0);
        // Newest first: that is where the user begins.
        let mut to = last;
        while to > 0 {
            {
                let c = self.write();
                let part = params![to - STEP, to];
                let _ = c.query_row("SELECT SUM(bumped_at) FROM threads WHERE id > ? AND id <= ?", part, |_| Ok(()));
                let _ = c.query_row("SELECT COUNT(DISTINCT seen) FROM messages INDEXED BY messages_role WHERE role IN ('inbox', 'archive', 'sent') AND thread_id > ? AND thread_id <= ?", part, |_| Ok(()));
            }
            std::thread::sleep(Duration::from_millis(3));
            to -= STEP;
        }
    }
    pub(crate) fn transact<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let mut c = self.write();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    /// Goes up when another process (the MCP server) wrote to the database.
    pub fn data_version(&self) -> Result<i64> { Ok(self.read().query_row("PRAGMA data_version", [], |r| r.get(0))?) }

    // ------------------------------------------------------------- settings

    pub fn setting<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let s: Option<String> = self.read().query_row("SELECT value FROM settings WHERE key = ?", [key], |r| r.get(0)).optional()?;
        Ok(s.map(|s| serde_json::from_str(&s)).transpose()?)
    }
    pub fn set_setting<T: serde::Serialize>(&self, key: &str, value: &T) -> Result<()> {
        self.write().execute("INSERT INTO settings VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, serde_json::to_string(value)?])?;
        Ok(())
    }

    // ------------------------------------------------------------- accounts

    pub fn accounts(&self) -> Result<Vec<Account>> {
        let c = self.read();
        let mut s = c.prepare_cached("SELECT * FROM accounts ORDER BY id")?;
        let mut v: Vec<Account> = s.query_map([], account_row)?.collect::<rusqlite::Result<_>>()?;
        let g = groups::load(&c)?;
        for a in &mut v { a.group = groups::path(&g, a.group_id) }
        Ok(v)
    }
    pub fn account(&self, id: i64) -> Result<Option<Account>> { Ok(self.accounts()?.into_iter().find(|a| a.id == id)) }
    /// Adding an address that is already there signs it in again and keeps its mail.
    /// With another mailbox behind it, where that mail was on the server is forgotten.
    pub fn save_account(&self, a: NewAccount) -> Result<Account> {
        let email = a.email.to_lowercase();
        let id: i64 = self.transact(|c| {
            let old = c.query_row("SELECT * FROM accounts WHERE email = ?", [&email], account_row).optional()?;
            let mailbox = |s: &ServerSettings| (s.protocol, s.incoming.host.to_lowercase(), s.username.clone(), s.jmap_url.clone());
            if let Some(old) = old.filter(|o| mailbox(&o.settings) != mailbox(&a.settings)) {
                // Without its folder it is kept as archived mail.
                c.execute("UPDATE messages SET role = 'archive' WHERE account_id = ? AND role = 'folder'", [old.id])?;
                c.execute("DELETE FROM folders WHERE account_id = ?", [old.id])?;
                c.execute("DELETE FROM remote WHERE account_id = ?", [old.id])?;
                // With POP there is no server to tell.
                c.execute("UPDATE messages SET uid = NULL, dirty = CASE WHEN ? THEN 0 ELSE dirty END WHERE account_id = ?", params![a.settings.protocol == Protocol::Pop, old.id])?;
            }
            Ok(c.query_row(
            "INSERT INTO accounts (email, name, provider, auth, settings, labels) VALUES (?1, ?2, ?3, ?4, ?5, ?3 = 'google')
             ON CONFLICT(email) DO UPDATE SET provider = excluded.provider, auth = excluded.auth, settings = excluded.settings, status = 'connecting', error = NULL
             RETURNING id",
            params![email, a.name, a.provider, serde_json::to_string(&a.auth)?, serde_json::to_string(&a.settings)?], |r| r.get(0))?)
        })?;
        self.emit(Event::Changed);
        self.account(id)?.ok_or_else(|| Error::Invalid("account was not saved".into()))
    }
    pub fn set_account_profile(&self, id: i64, name: &str, signature: &str) -> Result<()> {
        self.write().execute("UPDATE accounts SET name = ?, signature = ? WHERE id = ?", params![name, signature, id])?;
        self.emit(Event::Changed);
        Ok(())
    }
    /// Which inbox tabs the account shows; `None` for the usual ones. Mail without a tab of its own is never hidden, see [`Account::tabs`].
    pub fn set_account_tabs(&self, id: i64, tabs: Option<&[Category]>) -> Result<()> {
        let stored = tabs.map(|t| Category::ALL.iter().filter(|c| **c == Category::Primary || t.contains(c)).map(|c| c.as_str()).collect::<Vec<_>>().join(",")).unwrap_or_default();
        self.write().execute("UPDATE accounts SET tabs = ? WHERE id = ?", params![stored, id])?;
        self.emit(Event::Changed);
        Ok(())
    }
    /// Emits `Changed` only when the status or error really differs.
    pub fn set_account_status(&self, id: i64, status: AccountStatus, error: Option<&str>) -> Result<()> {
        let c = self.write();
        if status == AccountStatus::Ok { c.execute("UPDATE accounts SET synced_at = ? WHERE id = ?", params![now_ms(), id])?; }
        let n = c.execute("UPDATE accounts SET status = ?1, error = ?2 WHERE id = ?3 AND (status != ?1 OR error IS NOT ?2)", params![status, error, id])?;
        drop(c);
        if n > 0 { self.emit(Event::Changed); }
        Ok(())
    }
    /// Removes the account and its local mail. The caller deletes its secret.
    pub fn delete_account(&self, id: i64) -> Result<()> {
        self.write().execute("DELETE FROM accounts WHERE id = ?", [id])?;
        self.write().execute("DELETE FROM settings WHERE key = ?", [format!("health:{id}")])?;
        self.emit(Event::Changed);
        Ok(())
    }

    // -------------------------------------------------------------- folders

    /// The four that Ugot needs. See also [`Store::synced_folders`].
    pub fn folders(&self, account_id: i64) -> Result<Vec<Folder>> {
        let c = self.read();
        let mut s = c.prepare_cached("SELECT id, account_id, path, role, uid_validity, last_uid FROM folders WHERE account_id = ? AND role != 'folder'")?;
        let v = s.query_map([account_id], |r| Ok(Folder { id: r.get(0)?, account_id: r.get(1)?, path: r.get(2)?, role: r.get(3)?, uid_validity: r.get(4)?, last_uid: r.get(5)? }))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
    pub fn add_folder(&self, account_id: i64, path: &str, role: Role) -> Result<()> {
        self.write().execute("INSERT INTO folders (account_id, path, role) VALUES (?, ?, ?) ON CONFLICT DO NOTHING", params![account_id, path, role])?;
        Ok(())
    }
    pub fn set_folder_progress(&self, folder_id: i64, last_uid: u32) -> Result<()> {
        self.write().execute("UPDATE folders SET last_uid = ? WHERE id = ?", params![last_uid, folder_id])?;
        Ok(())
    }
    /// The server renumbered this folder: forget positions and read it again.
    /// Messages are matched back up by Message-ID; call [`Store::drop_unplaced`] after the full read.
    pub fn reset_folder(&self, folder_id: i64, uid_validity: u32) -> Result<()> {
        self.transact(|c| {
            c.execute("UPDATE messages SET uid = NULL WHERE folder_id = ?", [folder_id])?;
            c.execute("UPDATE folders SET uid_validity = ?, last_uid = NULL WHERE id = ?", params![uid_validity, folder_id])?;
            Ok(())
        })
    }
    pub fn drop_unplaced(&self, folder_id: i64) -> Result<()> {
        self.write().execute("DELETE FROM messages WHERE folder_id = ? AND uid IS NULL AND dirty = 0", [folder_id])?;
        Ok(())
    }
}

/// Mail from before the index took Chinese, Japanese and Korean apart.
fn reindex(c: &Connection) -> Result<()> {
    let mut all = c.prepare("SELECT rowid, subject, sender, recipients, body FROM fts")?;
    let mut put = c.prepare("UPDATE fts SET subject = ?2, sender = ?3, recipients = ?4, body = ?5 WHERE rowid = ?1")?;
    let mut old: Vec<(i64, [String; 4])> = vec![];
    let mut rows = all.query([])?;
    while let Some(r) = rows.next()? {
        let texts = [r.get::<_, String>(1)?, r.get(2)?, r.get(3)?, r.get(4)?];
        if texts.iter().any(|t| crate::script::needs(t)) { old.push((r.get(0)?, texts)) }
    }
    for (id, [subject, sender, recipients, body]) in &old { put.execute(params![id, apart(subject), apart(sender), apart(recipients), apart(body)])?; }
    Ok(())
}

fn migrate(c: &Connection) -> Result<()> {
    let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if v > STEPS.len() as i64 { return Err(Error::Invalid(t!("this mail database was made by a newer version of Ugot").into())); }
    if v == STEPS.len() as i64 { return Ok(()); }
    // The MCP server may open the database at the same moment, so look again once nobody else can write.
    let tx = rusqlite::Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
    let v: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for step in STEPS.iter().skip(v as usize) { tx.execute_batch(step)?; }
    // A new database has no mail yet.
    if (1..11).contains(&v) { reindex(&tx)? }
    tx.pragma_update(None, "user_version", STEPS.len() as i64)?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn json<T: serde::de::DeserializeOwned>(r: &Row, col: &str) -> rusqlite::Result<T> {
    let s: String = r.get(col)?;
    serde_json::from_str(&s).map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))
}

/// An unknown word is ignored, so a tab that a later version adds does no harm.
pub(crate) fn tabs_of(provider: Provider, stored: &str) -> Vec<Category> {
    if stored.is_empty() { return provider.tabs().to_vec(); }
    let on: Vec<Category> = stored.split(',').filter_map(|s| s.parse().ok()).collect();
    Category::ALL.iter().copied().filter(|c| *c == Category::Primary || on.contains(c)).collect()
}

/// Without the path of its group, which takes the other groups to know.
fn account_row(r: &Row) -> rusqlite::Result<Account> {
    Ok(Account { id: r.get("id")?, email: r.get("email")?, name: r.get("name")?, signature: r.get("signature")?, provider: r.get("provider")?, auth: json(r, "auth")?,
        settings: json(r, "settings")?, status: r.get("status")?, error: r.get("error")?, synced_at: r.get("synced_at")?, label: r.get("label")?, group: String::new(), group_id: r.get("group_id")?, position: r.get("position")?, tabs: tabs_of(r.get("provider")?, &r.get::<_, String>("tabs")?), labels: r.get("labels")? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_groups_become_real_ones() {
        let dir = tempfile::tempdir().unwrap();
        let (path, key) = (dir.path().join("mail.db"), [7; 32]);
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(&format!("PRAGMA key = \"x'{}'\"; PRAGMA foreign_keys = ON; {} PRAGMA user_version = 4;", "07".repeat(32), STEPS[..4].concat())).unwrap();
            for (mail, label, group) in [("a@x.dev", "", ""), ("b@x.dev", "Bakery", "Work"), ("c@x.dev", "", "Home/Garden"), ("d@x.dev", "", "Work")] {
                c.execute(r#"INSERT INTO accounts (email, provider, auth, settings, label, group_name) VALUES (?, 'imap', '"password"', '{"imap":{"host":"h","port":993,"security":"tls"},"smtp":{"host":"h","port":465,"security":"tls"},"username":"me"}', ?, ?)"#, [mail, label, group]).unwrap();
            }
            c.execute_batch("INSERT INTO threads (account_id) VALUES (2);").unwrap();
        }
        let s = Store::open(&path, &key).unwrap();
        let a = s.accounts().unwrap();
        assert_eq!(a.iter().map(|a| a.group.as_str()).collect::<Vec<_>>(), ["", "Work", "Home-Garden", "Work"]);
        assert_eq!(a[1].label, "Bakery");
        let name = |i: Item| match i { Item::Group(id) => s.groups().unwrap().into_iter().find(|g| g.id == id).unwrap().name, Item::Account(id) => a.iter().find(|a| a.id == id).unwrap().email.clone() };
        // The order they had: groups by their first account, then the rest.
        assert_eq!(groups::tree(&s.groups().unwrap(), &a).into_iter().map(|l| (l.depth, name(l.item))).collect::<Vec<_>>(),
            [(0, "Work"), (1, "b@x.dev"), (1, "d@x.dev"), (0, "Home-Garden"), (1, "c@x.dev"), (0, "a@x.dev")].map(|(d, n)| (d, n.to_string())));
        assert_eq!(s.read().query_row("SELECT count(*) FROM threads", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    }
    #[test]
    fn mail_in_chinese_is_found_after_an_update() {
        let dir = tempfile::tempdir().unwrap();
        let (path, key) = (dir.path().join("mail.db"), [7; 32]);
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(&format!("PRAGMA key = \"x'{}'\"; {} PRAGMA user_version = 10;", "07".repeat(32), STEPS[..10].concat())).unwrap();
            c.execute("INSERT INTO fts (rowid, subject, sender, recipients, body) VALUES (1, '明天的会议安排', 'ana@people.dev', '', '请查收'), (2, 'Lunch', 'bo@people.dev', '', 'See you')", []).unwrap();
        }
        let s = Store::open(&path, &key).unwrap();
        let found = |q: &str| s.read().query_row("SELECT count(*) FROM fts WHERE fts MATCH ?1", [q], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!((found("\"会 议\""), found("\"议 会\""), found("lunch"), found("ana")), (1, 0, 1, 1));
    }
    #[test]
    fn a_database_from_version_1_keeps_its_mail() {
        let dir = tempfile::tempdir().unwrap();
        let (path, key) = (dir.path().join("mail.db"), [7; 32]);
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(&format!("PRAGMA key = \"x'{}'\"; {} PRAGMA user_version = 1;", "07".repeat(32), STEPS[0])).unwrap();
            c.execute_batch(r#"INSERT INTO accounts (email, provider, auth, settings) VALUES ('me@test.dev', 'imap', '"password"', '{"imap":{"host":"h","port":993,"security":"tls"},"smtp":{"host":"h","port":465,"security":"tls"},"username":"me"}');
                INSERT INTO threads (account_id) VALUES (1);
                INSERT INTO folders (id, account_id, path, role, uid_validity, last_uid) VALUES (3, 1, 'INBOX', 'inbox', 9, 44);
                INSERT INTO messages (folder_id, uid, account_id, thread_id, role, seen, flagged, message_id, refs, subject, from_name, from_email, reply_to, to_json, cc_json, date, snippet, attachments, category, category_by_server)
                    VALUES (3, 44, 1, 1, 'inbox', 0, 0, '<1@x>', '[]', 'Hello', '', 'ana@people.dev', '[]', '[]', '[]', 5, '', '[]', 'primary', 0);
                INSERT INTO bodies VALUES (1, 'text', '');"#).unwrap();
        }
        for _ in 0..2 {
            let s = Store::open(&path, &key).unwrap();
            assert_eq!(s.message(1).unwrap().unwrap().subject, "Hello");
            assert_eq!(s.accounts().unwrap()[0].settings.protocol, Protocol::Imap);
            // Also where it is on the server, or everything would be downloaded again.
            assert_eq!((s.location(1).unwrap(), s.folders(1).unwrap()[0].last_uid), (Some(("INBOX".into(), 44)), Some(44)));
            s.link_remote(1, "u1", Some(1)).unwrap();
            assert_eq!(s.remote_of(1).unwrap(), ["u1"]);
            assert_eq!(s.accounts().unwrap()[0].title(), "me@test.dev");
            assert_eq!(s.read().query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), STEPS.len() as i64);
        }
        Connection::open(&path).unwrap().execute_batch(&format!("PRAGMA key = \"x'{}'\"; PRAGMA user_version = 99;", "07".repeat(32))).unwrap();
        assert!(Store::open(&path, &key).is_err());
    }
}
