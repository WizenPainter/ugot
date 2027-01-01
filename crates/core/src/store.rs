use crate::{script::apart, *};
use rusqlite::{params, Connection, InterruptHandle, OptionalExtension, Row, TransactionBehavior};
use std::{path::Path, sync::{Arc, Mutex, MutexGuard}, time::Duration};
use tokio::sync::broadcast;

/// Each step brings the database one version further. Never change one that has shipped.
const STEPS: &[&str] = &[include_str!("schema.sql"), include_str!("remote.sql"), include_str!("groups.sql"), include_str!("tabs.sql"), include_str!("nested.sql"), include_str!("folders.sql"), include_str!("people.sql"), include_str!("daily.sql"), include_str!("later.sql"), include_str!("speed.sql"), include_str!("script.sql"), include_str!("kinds.sql"), include_str!("renumbered.sql"), include_str!("calendar.sql"), include_str!("known.sql"), include_str!("flights.sql"), include_str!("binned.sql"), include_str!("unfiled.sql")];

/// For so long at least, and so many looks a minute or more apart that find nothing more, mail that is missing after a folder began anew is
/// waited for. Proton Mail Bridge can take hours to fill its folders.
/// Of a folder, with the present time as ?2. The day is [`WAIT`].
/// Where no session lasts that long, a week and two looks in one of them have to do.
const OVER: &str = "(lost_at <= ?2 - 86400000 AND looks >= 10 OR lost_at <= ?2 - 604800000 AND looks >= 2)";
const WAIT: i64 = 24 * 3_600_000;
/// Clocks differ, and mail that came while the last look was under way may not have been seen.
const LEEWAY: i64 = 5 * 60_000;
/// Mail whose number was lost in [`Store::reset_folder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lost { /// All of it was found again.
    None, /// Some may still turn up.
    Waiting, /// The rest was waited for long enough.
    Over }

/// The local mail database. Cheap to clone; every method is blocking but local
/// (typically well under a millisecond), so call it from wherever is convenient.
#[derive(Clone)]
pub struct Store { inner: Arc<Inner>, lane: Lane }
struct Inner { /// Until when alerts of the calendar were looked for.
    alerts: Mutex<Option<i64>>, /// See `untold`, only what could not be written.
    unwritten: Mutex<Vec<Untold>>, writer: Mutex<Connection>, readers: Vec<Mutex<Connection>>, stop_search: Option<InterruptHandle>, events: broadcast::Sender<Event> }

/// Reading has several connections, so that a long question holds up only its own kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lane { /// Short ones, for which somebody waits.
    #[default] Front, /// Everything again, after something changed.
    Back, /// Can be cut short, see [`Store::stop_search`].
    Search, /// The one that writes, if it is free just now, or else [`Lane::Front`]. What it has read stays valid, while every change makes the others forget.
    Warm }

impl Store {
    pub(crate) fn alerts_seen(&self) -> MutexGuard<'_, Option<i64>> { self.inner.alerts.lock().unwrap_or_else(|e| e.into_inner()) }
    pub fn open(path: &Path, key: &[u8; 32]) -> Result<Self> { Self::open_after(path, key, |_, _| Ok(())) }
    /// The same, but a database from an older Ugot is copied before it changes; see [`copies`]. Without a copy it stays as it is, with [`Error::NoCopy`].
    pub fn open_with_copy(path: &Path, key: &[u8; 32]) -> Result<Self> {
        let room = path.parent().and_then(copies::room);
        let s = Self::open_after(path, key, |c, step| copies::make(c, path, step, now_ms(), room, |p| unlock(p, key)).map(|_| ()))?;
        copies::tidy(path, now_ms());
        Ok(s)
    }
    /// `before` sees a database with mail that is about to be brought up to date, and its version.
    fn open_after(path: &Path, key: &[u8; 32], before: impl FnOnce(&Connection, i64) -> Result<()>) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::Invalid(format!("could not create {}: {e}", dir.display())))?;
            #[cfg(unix)]
            { use std::os::unix::fs::PermissionsExt; let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)); }
        }
        let connect = || -> Result<Connection> {
            let c = unlock(path, key)?;
            c.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON; PRAGMA temp_store = MEMORY; PRAGMA cache_size = -65536;")?;
            c.set_prepared_statement_cache_capacity(64);
            Ok(c)
        };
        let writer = connect()?;
        let step: i64 = writer.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if (1..STEPS.len() as i64).contains(&step) { if let Err(e) = before(&writer, step) {
            // Another Ugot, such as the one for AI apps, may have done all of it meanwhile.
            if writer.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? < STEPS.len() as i64 { return Err(e) }
        } }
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
        Ok(Self { lane: Lane::Front, inner: Arc::new(Inner { alerts: Mutex::default(), unwritten: Mutex::default(), writer: Mutex::new(writer), readers: readers.into_iter().map(Mutex::new).collect(), stop_search, events: broadcast::channel(1024).0 }) })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> { self.inner.events.subscribe() }
    /// What was refused is also kept until it was shown, see [`Store::hold_untold`].
    pub fn emit(&self, e: Event) {
        if let Event::Refused { text, .. } = &e { self.keep_untold(text) }
        let _ = self.inner.events.send(e);
    }
    pub(crate) fn unwritten(&self) -> MutexGuard<'_, Vec<Untold>> { self.inner.unwritten.lock().unwrap_or_else(|e| e.into_inner()) }

    /// The copies from before an update that lie next to this database, newest first.
    pub fn copies(&self) -> Vec<copies::Kept> {
        let db = self.write().path().filter(|p| !p.is_empty()).map(std::path::PathBuf::from);
        db.map(|p| copies::kept(&p)).unwrap_or_default()
    }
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
                // With POP there is no server to tell. -1: its place was on another server, until it is found on this one.
                c.execute("UPDATE messages SET uid = NULL, traced = -1, dirty = CASE WHEN ? THEN 0 ELSE dirty END WHERE account_id = ?", params![a.settings.protocol == Protocol::Pop, old.id])?;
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
    /// Remembers what an account signed in with, for accounts from before that was kept.
    pub fn set_account_client(&self, id: i64, client: &OAuthClient) -> Result<()> {
        self.transact(|c| {
            let Some(mut a) = c.query_row("SELECT * FROM accounts WHERE id = ?", [id], account_row).optional()?.filter(|a| a.auth == AuthKind::OAuth && a.settings.client.is_none()) else { return Ok(()) };
            a.settings.client = Some(client.clone());
            c.execute("UPDATE accounts SET settings = ? WHERE id = ?", params![serde_json::to_string(&a.settings)?, id])?;
            Ok(())
        })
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
    /// What is on no server and goes with the account, in words. Waiting for its time counts as not sent.
    pub fn lost_with_account(&self, id: i64) -> Result<Option<String>> {
        // A POP server has no place for sent mail. What a user sent to themselves has arrived there as well.
        let (sent, drafts, waiting, copies): (usize, usize, usize, usize) = self.read().query_row("SELECT
            (SELECT COUNT(*) FROM messages m JOIN accounts a ON a.id = m.account_id WHERE a.id = ?1 AND json_extract(a.settings, '$.protocol') = 'pop' AND m.role NOT IN ('trash', 'spam', 'gone')
                AND (m.role = 'sent' OR m.from_email = a.email COLLATE NOCASE) AND NOT EXISTS (SELECT 1 FROM remote r WHERE r.message_id = m.id)),
            (SELECT COUNT(*) FROM drafts WHERE account_id = ?1), (SELECT COUNT(*) FROM outbox WHERE account_id = ?1), (SELECT COUNT(*) FROM unfiled WHERE account_id = ?1)", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        let all = [(sent, n!(sent, "{n} sent message", "{n} sent messages")), (drafts, n!(drafts, "{n} draft", "{n} drafts")), (waiting, n!(waiting, "{n} message waiting to be sent", "{n} messages waiting to be sent")), (copies, n!(copies, "{n} copy of a sent message that is not in Sent yet", "{n} copies of sent messages that are not in Sent yet"))];
        let all: Vec<String> = all.into_iter().filter(|x| x.0 > 0).map(|x| x.1).collect();
        Ok((!all.is_empty()).then(|| t!("Only Ugot has this, so it is lost too: {}.", all.join(", "))))
    }
    /// Removes the account and its local mail. The caller deletes its secret.
    pub fn delete_account(&self, id: i64) -> Result<()> {
        self.write().execute("DELETE FROM accounts WHERE id = ?", [id])?;
        self.write().execute("DELETE FROM settings WHERE key IN (?, ?, ?, ?, ?, ?, ?)", [format!("held:{id}"), format!("health:{id}"), crate::actions::copying_key(id), format!("unlisted:{id}"), format!("looked_for:{id}"), format!("dropped:{id}"), format!("barred:{id}")])?;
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
    /// Messages are matched back up by Message-ID, so that all that is known only here stays with them; see [`Store::lost`] for those that are missing.
    pub fn reset_folder(&self, folder_id: i64, uid_validity: u32) -> Result<()> {
        self.transact(|c| {
            let now = now_ms();
            c.execute("UPDATE messages SET uid = NULL WHERE folder_id = ?", [folder_id])?;
            // Whatever came before the last good look was seen then. Of a folder that is new here, nothing is news.
            c.execute("UPDATE folders SET known_to = MAX(known_to, CASE WHEN uid_validity IS NULL THEN ?3 ELSE COALESCE((SELECT synced_at FROM accounts a WHERE a.id = account_id), ?3) END - ?4),
                lost_at = CASE WHEN uid_validity IS NULL THEN lost_at ELSE ?3 END, looks = 0, looked_at = ?3, missing = -1, uid_validity = ?1, last_uid = NULL WHERE id = ?2", params![uid_validity, folder_id, now, LEEWAY])?;
            Ok(())
        })
    }
    /// Whether mail of a renumbered folder is still missing. Nothing is given up before [`Lost::Over`].
    pub fn lost(&self, folder_id: i64, now: i64) -> Result<Lost> {
        let c = self.write();
        let Some(over) = c.query_row(&format!("SELECT {OVER} FROM folders WHERE id = ?1 AND lost_at IS NOT NULL"), params![folder_id, now], |r| r.get::<_, bool>(0)).optional()? else { return Ok(Lost::None) };
        let some: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM messages WHERE folder_id = ? AND uid IS NULL)", [folder_id], |r| r.get(0))?;
        Ok(if !some { Lost::None } else if over { Lost::Over } else { Lost::Waiting })
    }
    /// The folder was read, all of it. Time alone says nothing, because Ugot may have been closed all day.
    pub fn looked(&self, folder_id: i64, now: i64) -> Result<()> { self.transact(|c| looked(c, folder_id, now).map(|_| ())) }
    /// A new session: looks of an earlier one do not count.
    pub fn look_anew(&self, account_id: i64) -> Result<()> { self.write().execute("UPDATE folders SET looks = 0 WHERE account_id = ? AND looks != 0", [account_id])?; Ok(()) }
    /// What is still missing in this folder is not waited for any longer.
    pub fn give_up(&self, folder_id: i64) -> Result<()> { self.write().execute("UPDATE folders SET lost_at = NULL WHERE id = ?", [folder_id])?; Ok(()) }
    /// The folder began anew a short while ago, so what comes into it may well be old.
    pub fn renumbered(&self, folder_id: i64) -> Result<bool> { Ok(self.write().query_row("SELECT EXISTS (SELECT 1 FROM folders WHERE id = ? AND lost_at IS NOT NULL)", [folder_id], |r| r.get(0))?) }
    /// Some folder of the account began anew and still misses mail, so what is found nowhere may only be late.
    pub fn refilling(&self, account_id: i64, now: i64) -> Result<bool> { refilling(&self.write(), account_id, now) }
    /// Mail that the server got before this is not news.
    pub fn known_to(&self, folder_id: i64) -> Result<i64> { Ok(self.write().query_row("SELECT known_to FROM folders WHERE id = ?", [folder_id], |r| r.get(0)).optional()?.unwrap_or(0)) }
    /// The folder was read here for the first time, or began anew, not long ago.
    pub fn young(&self, folder_id: i64, now: i64) -> Result<bool> { Ok(self.known_to(folder_id)? > now - WAIT) }
    pub fn drop_unplaced(&self, folder_id: i64) -> Result<()> {
        self.write().execute("DELETE FROM messages WHERE folder_id = ? AND uid IS NULL AND dirty = 0", [folder_id])?;
        Ok(())
    }
}

/// Counts a complete look. True once nothing more is to be expected.
pub(crate) fn looked(c: &Connection, folder: i64, now: i64) -> Result<bool> {
    let row = c.query_row(&format!("SELECT missing, looked_at, {OVER} FROM folders WHERE id = ?1 AND lost_at IS NOT NULL"), params![folder, now], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, bool>(2)?))).optional()?;
    let Some((missing, at, over)) = row else { return Ok(false) };
    let n: i64 = c.query_row("SELECT COUNT(*) FROM messages WHERE folder_id = ? AND uid IS NULL", [folder], |r| r.get(0))?;
    if n != missing { c.execute("UPDATE folders SET missing = ?, looks = 0, looked_at = ? WHERE id = ?", params![n, now, folder])?; return Ok(false); }
    if n == 0 && over { c.execute("UPDATE folders SET lost_at = NULL WHERE id = ?", [folder])?; }
    if now - at >= 60_000 { c.execute("UPDATE folders SET looks = looks + 1, looked_at = ? WHERE id = ?", params![now, folder])?; }
    Ok(over)
}
pub(crate) fn refilling(c: &Connection, account: i64, now: i64) -> Result<bool> {
    Ok(c.query_row(&format!("SELECT EXISTS (SELECT 1 FROM folders f WHERE account_id = ?1 AND lost_at IS NOT NULL AND NOT {OVER} AND EXISTS (SELECT 1 FROM messages m WHERE m.folder_id = f.id AND m.uid IS NULL))"), params![account, now], |r| r.get(0))?)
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

fn unlock(path: &Path, key: &[u8; 32]) -> Result<Connection> {
    let c = Connection::open(path)?;
    let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
    c.execute_batch(&format!("PRAGMA key = \"x'{hex}'\";"))?;
    c.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(())).map_err(|_| Error::Invalid(t!("the mail database could not be unlocked with this key").into()))?;
    c.busy_timeout(Duration::from_secs(10))?;
    Ok(c)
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
    // Before that there were no calendars.
    if v == 14 { crate::calendar::known::heal(&tx)? }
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

    /// A database as version 11 kept it, with one message and with something still in its log.
    fn eleven(path: &Path, key: &[u8; 32]) -> Connection {
        let c = unlock(path, key).unwrap();
        c.execute_batch(&format!("PRAGMA journal_mode = WAL; {} PRAGMA user_version = 11;", STEPS[..11].concat())).unwrap();
        c.execute_batch(r#"INSERT INTO accounts (id, email, provider, auth, settings) VALUES (1, 'me@test.dev', 'imap', '"password"', '{"imap":{"host":"localhost","port":1,"security":"tls"},"smtp":{"host":"localhost","port":1,"security":"tls"},"username":"me"}');
            INSERT INTO settings VALUES ('looks', '"mine"'); CREATE TABLE much (x); INSERT INTO much VALUES (randomblob(3000000));"#).unwrap();
        c
    }
    /// The first 14 steps are those of 0.1.6. Everything in its database is there afterwards, to the letter, by way of step 15, by way of 0.1.9 and at once.
    /// What it did not read about events is filled in from what the service had said, but only on the way from 14.
    #[test]
    fn a_calendar_from_0_1_6_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mail.db");
        let real = Connection::open_in_memory().unwrap();
        real.execute_batch(&STEPS[..14].concat()).unwrap();
        // With the columns of that time.
        let all = |c: &Connection, tables: &[String]| -> Vec<String> { tables.iter().map(|t| {
            let columns = real.prepare(&format!("SELECT * FROM \"{t}\"")).unwrap().column_names().join("\", \"");
            let mut s = c.prepare(&format!("SELECT \"{columns}\" FROM \"{t}\"")).unwrap();
            let n = s.column_count();
            let rows: Vec<String> = s.query_map([], |r| Ok((0..n).map(|i| r.get_ref(i).unwrap().as_str().map_or_else(|_| format!("{:?}", r.get_ref(i).unwrap()), str::to_string)).collect::<Vec<_>>().join("|"))).unwrap().map(Result::unwrap).collect();
            format!("{t}: {}", rows.join("\n"))
        }).collect() };
        // Filled by today's code, so that every kind of row is there, and then taken back to what 0.1.6 knew.
        { let s = Store::open(&path, &[7; 32]).unwrap(); s.write().execute_batch(r#"INSERT INTO accounts (email, provider, auth, settings) VALUES ('me@test.dev', 'imap', '"password"', '{"imap":{"host":"h","port":993,"security":"tls"},"smtp":{"host":"h","port":465,"security":"tls"},"username":"me"}');
            INSERT INTO folders (id, account_id, path, role, uid_validity, last_uid, name) VALUES (1, 1, 'INBOX', 'inbox', 9, 9, ''), (2, 1, 'Sent', 'sent', 9, 9, '');
            WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 9) INSERT INTO threads (id, account_id) SELECT i, 1 FROM n;
            INSERT INTO messages (id, account_id, thread_id, folder_id, uid, role, seen, flagged, dirty, message_id, refs, subject, from_name, from_email, reply_to, to_json, cc_json, date, snippet, attachments, category, category_by_server)
                SELECT id, 1, id, 1, id, 'inbox', 1, 0, 0, '<' || id || '@x>', '[]', 'Hello', 'Ana', 'ana@people.dev', '[]', '[]', '[]', 1700000000000 + id, 'Hello', '[]', 'primary', 0 FROM threads;
            INSERT INTO bodies SELECT id, 'x', '' FROM messages;"#).unwrap(); crate::calendar::demo::fill(&s, true).unwrap(); }
        let c = Connection::open(&path).unwrap();
        c.execute_batch(&format!("PRAGMA key = \"x'{}'\"; DROP TABLE unfiled; DROP TRIGGER messages_binned_new; DROP TRIGGER messages_binned_moved; DROP INDEX messages_binned; ALTER TABLE messages DROP COLUMN binned_at; DROP TABLE flight_mails; DROP TABLE trip_events; DROP TABLE trips; ALTER TABLE events DROP COLUMN sent; DELETE FROM settings WHERE key = 'binned_since'; PRAGMA user_version = 14;", "07".repeat(32))).unwrap();
        let shape = |c: &Connection| -> Vec<String> { c.prepare("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY sql").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect() };
        assert_eq!(shape(&c), shape(&real));
        let tables: Vec<String> = c.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite%' AND name NOT LIKE 'fts%' ORDER BY name").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        let before = all(&c, &tables);
        assert!(before.iter().any(|t| t.starts_with("events: ") && t.len() > 1000));
        drop(c);
        let secret = r#"INSERT INTO calendars (id, origin, remote_id, name, color) VALUES (77, 'google', 'r', 'Me', 0);
            INSERT INTO events (id, calendar_id, uid, remote_id, first, last, words, json, raw) SELECT 77, 77, 'secret', 'r', first, last, '', json_remove(json, '$.draft.private'), '{"visibility":"private"}' FROM events WHERE ends IS NULL LIMIT 1;"#;
        let private = |s: &Store| -> Option<bool> { s.write().query_row("SELECT json_extract(json, '$.draft.private') FROM events WHERE id = 77", [], |r| r.get(0)).unwrap() };
        for (from, extra) in [(14, String::new()), (15, STEPS[14].into()), (16, STEPS[14..16].concat())] {
            for more in ["", secret] {
                let old = dir.path().join(format!("{from}-{}.db", more.len()));
                std::fs::copy(&path, &old).unwrap();
                unlock(&old, &[7; 32]).unwrap().execute_batch(&format!("{extra} PRAGMA user_version = {from}; {more}")).unwrap();
                let s = Store::open(&old, &[7; 32]).unwrap();
                assert!(s.trips(0, i64::MAX).unwrap().is_empty());
                assert_eq!(s.write().query_row("PRAGMA user_version", [], |r| r.get::<_, usize>(0)).unwrap(), STEPS.len());
                // New, and of this second.
                s.write().execute_batch("DELETE FROM settings WHERE key = 'binned_since'").unwrap();
                if more.is_empty() { for (a, b) in all(&s.write(), &tables).iter().zip(&before) { for (a, b) in a.lines().zip(b.lines()) { assert_eq!(if from == 14 { a.replace(r#","unknown":["private","color","end_zone"]"#, "") } else { a.into() }, b, "from {from}") } } } else { assert_eq!(private(&s), (from == 14).then_some(true), "from {from}") }
            }
        }
    }
    /// For crates/app/tests/updates.py: `UGOT_OLD_DB=FILE cargo test -p ugot-core --lib an_old_database -- --ignored`.
    #[test]
    #[ignore = "writes a file for the window test"]
    fn an_old_database() { drop(eleven(Path::new(&std::env::var("UGOT_OLD_DB").unwrap()), &[7; 32])) }
    #[test]
    fn a_database_from_before_is_copied_before_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let (path, key) = (dir.path().join("mail.db"), [7; 32]);
        // Another connection has it open, as an AI app may.
        let other = eleven(&path, &key);
        let s = Store::open_with_copy(&path, &key).unwrap();
        assert_eq!(s.accounts().unwrap().len(), 1);
        let kept = copies::kept(&path);
        assert_eq!((kept.len(), kept[0].step, kept[0].bytes > 3_000_000), (1, 11, true));
        // Nothing of it can be read without the key, and with it all is as it was.
        let raw = std::fs::read(&kept[0].path).unwrap();
        assert!(!raw.starts_with(b"SQLite format 3") && !raw.windows(11).any(|w| w == b"me@test.dev"));
        assert!(unlock(&kept[0].path, &[8; 32]).is_err());
        let old = unlock(&kept[0].path, &key).unwrap();
        assert_eq!(old.query_row("SELECT user_version, (SELECT email FROM accounts), (SELECT length(x) FROM much) FROM pragma_user_version", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))).unwrap(), (11, "me@test.dev".into(), 3_000_000));
        #[cfg(unix)]
        { use std::os::unix::fs::PermissionsExt; assert_eq!(std::fs::metadata(&kept[0].path).unwrap().permissions().mode() & 0o777, 0o600); }
        drop((s, other, old));
        // No second one once it is up to date, and none of a new database.
        drop(Store::open_with_copy(&path, &key).unwrap());
        assert_eq!(copies::kept(&path).len(), 1);
        // The copy opens as mail itself.
        let back = dir.path().join("back.db");
        std::fs::copy(&kept[0].path, &back).unwrap();
        assert_eq!(Store::open_with_copy(&back, &key).unwrap().accounts().unwrap()[0].email, "me@test.dev");
        let new = dir.path().join("new.db");
        drop(Store::open_with_copy(&new, &key).unwrap());
        assert!(copies::kept(&new).is_empty());
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n.contains("part")).collect();
        assert!(left.is_empty(), "{left:?}");
    }
    #[test]
    fn without_a_copy_the_database_stays_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let (path, key) = (dir.path().join("mail.db"), [7; 32]);
        let c = eleven(&path, &key);
        // No room for it.
        let full = |c: &Connection, step| copies::make(c, &path, step, 5, Some(1 << 20), |p| unlock(p, &key)).map(|_| ());
        let Err(Error::NoCopy(why)) = Store::open_after(&path, &key, full).map(|_| ()) else { panic!("it was changed") };
        assert!(why.contains(" MB ") && why.contains(" 1 MB"), "{why}");
        // It cannot be read back.
        assert!(matches!(copies::make(&c, &path, 12, 5, None, |p| unlock(p, &key)), Err(Error::NoCopy(_))));
        assert_eq!((c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), copies::kept(&path).len()), (11, 0));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().contains("copy")).count(), 0);
        // Whoever goes on without one gets on.
        assert_eq!(Store::open(&path, &key).unwrap().accounts().unwrap().len(), 1);
    }
    #[test]
    fn two_copies_are_kept_and_none_for_ever() {
        let dir = tempfile::tempdir().unwrap();
        let (path, day) = (dir.path().join("mail.db"), 24 * 3_600_000);
        for (step, at) in [(9, 1), (10, 60), (11, 70), (12, 80)] { std::fs::write(dir.path().join(format!("mail-copy-v{step}-{}.db", at * day)), "x").unwrap() }
        for other in ["mail-copy-mine.db", "mail-copy-v1.db", "post-copy-v1-5.db"] { std::fs::write(dir.path().join(other), "x").unwrap() }
        copies::tidy(&path, 81 * day);
        assert_eq!(copies::kept(&path).iter().map(|k| k.step).collect::<Vec<_>>(), [12, 11]);
        copies::tidy(&path, 113 * day);
        assert_eq!(copies::kept(&path).iter().map(|k| k.step).collect::<Vec<_>>(), [12]);
        copies::tidy(&path, 200 * day);
        assert_eq!((copies::kept(&path).len(), std::fs::read_dir(dir.path()).unwrap().count()), (0, 3), "only its own");
    }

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
    /// Old mail that was in the trash before the update stays for a month from then on. An update that breaks off changes nothing, and is done the next time.
    #[test]
    fn the_trash_of_0_1_9_outlives_the_update() {
        let dir = tempfile::tempdir().unwrap();
        let (path, key) = (dir.path().join("mail.db"), [7; 32]);
        let old = || { let c = Connection::open(&path).unwrap(); c.execute_batch(&format!("PRAGMA key = \"x'{}'\";", "07".repeat(32))).unwrap(); c };
        old().execute_batch(&format!(r#"{} PRAGMA user_version = 16;
            INSERT INTO accounts (email, provider, auth, settings) VALUES ('me@test.dev', 'imap', '"password"', '{{"imap":{{"host":"h","port":993,"security":"tls"}},"smtp":{{"host":"h","port":465,"security":"tls"}},"username":"me"}}');
            INSERT INTO threads (account_id) VALUES (1);
            INSERT INTO messages (account_id, thread_id, role, seen, flagged, message_id, refs, subject, from_name, from_email, reply_to, to_json, cc_json, date, snippet, attachments, category, category_by_server)
                SELECT 1, 1, value, 0, 0, '<' || value || '@x>', '[]', value, '', 'ana@people.dev', '[]', '[]', '[]', 5, '', '[]', 'primary', 0 FROM json_each('["inbox", "trash", "spam"]');
            INSERT INTO bodies SELECT id, 'text', '' FROM messages;
            CREATE INDEX messages_binned ON messages(date);"#, STEPS[..16].concat())).unwrap();
        // This index is in the way of a later part of the step.
        assert!(Store::open(&path, &key).is_err());
        assert_eq!(old().query_row("SELECT user_version, (SELECT COUNT(*) FROM messages), (SELECT COUNT(*) FROM pragma_table_info('messages') WHERE name = 'binned_at') FROM pragma_user_version", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))).unwrap(), (16, 3, 0));
        old().execute_batch("DROP INDEX messages_binned;").unwrap();
        let s = Store::open(&path, &key).unwrap();
        s.prune().unwrap();
        let left = || s.read().query_row("SELECT group_concat(role) FROM messages", [], |r| r.get::<_, String>(0)).unwrap();
        // Days go by.
        let later = |days: i64| s.write().execute_batch(&format!("UPDATE messages SET binned_at = binned_at - {0}; UPDATE settings SET value = value - {0} WHERE key = 'binned_since'", days * 86_400_000)).unwrap();
        assert_eq!(left(), "inbox,trash,spam");
        later(20);
        s.prune().unwrap();
        s.write().execute_batch("UPDATE messages SET role = 'trash' WHERE role = 'inbox'").unwrap();
        s.prune().unwrap();
        assert_eq!(left(), "trash,trash,spam");
        // A month after the update those go, and not what was thrown away since.
        later(11);
        s.prune().unwrap();
        assert_eq!(s.read().query_row("SELECT group_concat(id) FROM messages", [], |r| r.get::<_, String>(0)).unwrap(), "1");
        later(20);
        s.prune().unwrap();
        assert_eq!(s.read().query_row("SELECT COUNT(*) FROM messages", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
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
    /// A mailbox of a real size from the version before: nothing in it changes, and opening it does not take long.
    #[test]
    fn review2_a_large_database_from_version_11() {
        use std::time::Instant;
        let dir = tempfile::tempdir().unwrap();
        let (path, key) = (dir.path().join("mail.db"), [7; 32]);
        let pragma = format!("PRAGMA key = \"x'{}'\"; PRAGMA foreign_keys = ON;", "07".repeat(32));
        const TABLES: [&str; 6] = ["messages", "filed", "bodies", "threads", "folders", "drafts"];
        let old_columns: Vec<String>;
        // What there was, in one number per table. New columns are left out.
        let print = |c: &Connection, columns: &[String]| -> Vec<(i64, i64)> { TABLES.iter().zip(columns).map(|(t, cols)| {
            let mut s = c.prepare(&format!("SELECT {cols} FROM {t} ORDER BY 1, 2")).unwrap();
            let n = s.column_count();
            let (mut rows, mut count, mut hash) = (s.query([]).unwrap(), 0i64, 7i64);
            while let Some(r) = rows.next().unwrap() { count += 1; for i in 0..n { for b in format!("{:?}", r.get_ref(i).unwrap()).bytes() { hash = hash.wrapping_mul(1_099_511_628_211) ^ i64::from(b); } } }
            (count, hash)
        }).collect() };
        let before = {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(&format!("{pragma} {} PRAGMA user_version = 11;", STEPS[..11].concat())).unwrap();
            c.execute_batch(r#"BEGIN;
                INSERT INTO accounts (email, provider, auth, settings) VALUES ('me@test.dev', 'imap', '"password"', '{"imap":{"host":"h","port":993,"security":"tls"},"smtp":{"host":"h","port":465,"security":"tls"},"username":"me"}');
                INSERT INTO folders (id, account_id, path, role, uid_validity, last_uid, name) VALUES (1, 1, 'INBOX', 'inbox', 9, 100000, ''), (2, 1, 'Sent', 'sent', 9, 100000, ''), (3, 1, 'Archive', 'archive', 9, 100000, ''), (4, 1, 'Trash', 'trash', NULL, NULL, ''),
                    (5, 1, 'Folders/Work', 'folder', 9, 100000, 'Folders/Work'), (6, 1, 'Labels/Blue', 'folder', 9, 100000, 'Labels/Blue');
                WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 60000) INSERT INTO threads (id, account_id, snoozed_until, muted) SELECT i, 1, CASE WHEN i % 5000 = 0 THEN 99999999999999 END, i % 7000 = 0 FROM n;
                WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 100000)
                    INSERT INTO messages (id, account_id, thread_id, folder_id, uid, role, seen, flagged, dirty, message_id, refs, subject, from_name, from_email, reply_to, to_json, cc_json, date, snippet, attachments, category, category_by_server)
                    SELECT i, 1, 1 + i % 60000, 1 + i % 6, i, CASE i % 6 WHEN 0 THEN 'inbox' WHEN 1 THEN 'sent' WHEN 2 THEN 'archive' WHEN 3 THEN 'trash' ELSE 'folder' END, i % 3 != 0, i % 50 = 0, i % 9973 = 0,
                        CASE WHEN i % 40 = 0 THEN '<' || i || '@ugot.local>' ELSE '<' || i || '@x>' END, '[]', 'Subject ' || i, 'Ana', 'ana' || (i % 900) || '@people.dev', '[]', '[]', '[]', 1700000000000 + i * 60000, 'Hello', '[]', 'primary', 0 FROM n;
                INSERT INTO bodies SELECT id, printf('%.*c', 1500, 'x') || id, '' FROM messages;
                INSERT INTO fts (rowid, subject, sender, recipients, body) SELECT id, subject, from_email, '', 'hello ' || id FROM messages;
                INSERT INTO filed (folder_id, message_id) SELECT folder_id, id FROM messages WHERE role = 'folder';
                INSERT INTO drafts (account_id, json, author, updated_at) VALUES (1, '{}', 'user', 5);
                COMMIT;"#).unwrap();
            old_columns = TABLES.iter().map(|t| { let mut s = c.prepare(&format!("SELECT name FROM pragma_table_info('{t}')")).unwrap(); let v: Vec<String> = s.query_map([], |r| r.get::<_, String>(0)).unwrap().map(|r| format!("\"{}\"", r.unwrap())).collect(); v.join(", ") }).collect();
            print(&c, &old_columns)
        };
        eprintln!("{} MB", std::fs::metadata(&path).unwrap().len() / 1_000_000);
        let t = Instant::now();
        let s = Store::open(&path, &key).unwrap();
        let took = t.elapsed();
        eprintln!("opened and brought up to date in {took:?}");
        {
            let c = s.write();
            assert_eq!(print(&c, &old_columns), before);
            assert_eq!(c.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
            assert!(!c.prepare("PRAGMA foreign_key_check").unwrap().exists([]).unwrap());
            assert_eq!(c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), STEPS.len() as i64);
            // No position from before proves anything, and no folder is taken for one that began anew.
            assert_eq!(c.query_row("SELECT (SELECT COUNT(*) FROM messages WHERE validity IS NOT NULL) + (SELECT COUNT(*) FROM folders WHERE lost_at IS NOT NULL OR absent OR looks != 0 OR missing != -1)", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        }
        // What the first connection to Bridge does: the label is one from now on. Then all of the inbox is numbered anew.
        use crate::folders::{FolderStyle, FoundFolder, Kind};
        let step = |what: &str, f: &dyn Fn()| { let t = Instant::now(); f(); eprintln!("{what}: {:?}", t.elapsed()); };
        s.set_folder_style(1, &FolderStyle { delimiter: "/".into(), prefix: "Folders/".into(), labels: "Labels/".into() }, false).unwrap();
        step("folders and labels", &|| assert!(s.found_folders(1, &[FoundFolder { path: "Folders/Work".into(), name: "Work".into(), kind: Kind::Folder }, FoundFolder { path: "Labels/Blue".into(), name: "Blue".into(), kind: Kind::Label }]).unwrap()));
        step("adrift", &|| assert_eq!(s.adrift(1).unwrap().len(), 16_666 - s.dirty(1).unwrap().iter().filter(|m| m.role == Role::Folder && m.folder_id.is_none()).count()));
        step("numbered anew", &|| s.reset_folder(1, 10).unwrap());
        step("refilling", &|| assert!(s.refilling(1, now_ms()).unwrap()));
        step("looked", &|| s.looked(1, now_ms()).unwrap());
        step("the list", &|| drop(s.threads(&ThreadQuery::new(View::Inbox)).unwrap()));
        assert_eq!(s.read().query_row("SELECT COUNT(*) FROM messages", [], |r| r.get::<_, i64>(0)).unwrap(), 100_000);
        assert!(took.as_secs() < 5, "{took:?}");
    }
}
