//! What the server remembers: the admin password and the device passwords, both only as argon2 hashes, and of the keys to
//! manage it their SHA-256, which is enough for 256 random bits.

use crate::{random_word, unix_now, Result};
use argon2::{
    password_hash::{phc::PasswordHash, PasswordHasher, PasswordVerifier},
    Argon2,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};
use subtle::ConstantTimeEq;
use tokio::sync::{watch, Semaphore};

pub const MOST_DEVICES: usize = 50;
const ID: usize = 4;
const SECRET: usize = 20;
/// Five bits each.
const KEY: usize = 52;
/// A password that another device asked for, or a key, is given up if nobody has used it by then: it may never have arrived.
const UNUSED: u64 = 24 * 3600;

#[derive(Clone, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    hash: String,
    pub created: u64,
    pub used: Option<u64>,
    /// The hash of its key, if it may manage this server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    /// Forgotten at this time unless somebody signs in with it before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    until: Option<u64>,
    /// The same for its key alone. Until the key is used once, the server does not belong to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_until: Option<u64>,
    /// Removed, but the disk still says otherwise. It gets nothing any more, and every save tries to forget it again.
    #[serde(skip)]
    pub gone: bool,
}
impl Device {
    fn is_over(&self, now: u64) -> bool { self.gone || self.until.is_some_and(|u| u < now) }
    pub fn manages(&self) -> bool { let now = unix_now(); self.key.is_some() && !self.is_over(now) && self.key_until.is_none_or(|u| u >= now) }
    /// It has shown that its key arrived.
    pub fn surely_manages(&self) -> bool { self.manages() && self.key_until.is_none() }
}

/// What lets somebody change something here. It is looked at again in the moment of the change, because a slow request, or a
/// password that takes a while to hash, may have begun before it was taken away.
pub enum Right {
    /// A code, the admin password or a session of the page, seen at this [`State::era`].
    Since(u64),
    /// The device with this id manages the server.
    Of(String),
}

/// Who a new device is for.
#[derive(Clone, Copy, PartialEq)]
pub enum For {
    /// Whoever set the server up. Only while it belongs to nobody.
    First,
    /// Somebody with a code or at the setup page. True if it may manage the server.
    Guest(bool),
    /// Asked for by a device that manages the server, to be passed on.
    Another,
}
/// The only time the two can be seen.
pub struct New { pub id: String, pub password: String, pub key: Option<String> }

#[derive(Clone, Default, Serialize, Deserialize)]
struct Saved {
    admin: Option<String>,
    #[serde(default)]
    devices: Vec<Device>,
    /// Goes up whenever somebody who managed the server no longer may. Whatever they could have opened before ends with that.
    #[serde(skip)]
    era: u64,
}

pub struct State {
    file: PathBuf,
    saved: Mutex<Saved>,
    /// Changes when a device is removed, so that its open connections end.
    removed: watch::Sender<u64>,
    /// Hashing takes 19 MB each, so not many at once.
    hashing: Semaphore,
    /// Compared when there is no such device, so that both take equally long.
    nobody: String,
}

impl State {
    pub fn load(file: &Path) -> Result<Self> {
        let saved = match fs::read(file) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{} cannot be read: {e}", file.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Saved::default(),
            Err(e) => return Err(format!("{}: {e}", file.display()).into()),
        };
        Ok(Self { file: file.into(), saved: Mutex::new(saved), removed: watch::channel(0).0, hashing: Semaphore::new(2), nobody: hash("nobody")? })
    }

    fn lock(&self) -> MutexGuard<'_, Saved> { self.saved.lock().unwrap_or_else(|e| e.into_inner()) }

    /// Written beside the old file first, so that a crash leaves one of the two. What is here changes only once that has worked,
    /// so that nobody gets a password or a key that a restart forgets.
    fn save(&self, s: &mut Saved, mut new: Saved) -> Result<()> {
        new.devices.retain(|d| !d.gone);
        write_private(&self.file, &serde_json::to_vec_pretty(&new)?)?;
        *s = new;
        Ok(())
    }

    /// Whether somebody can manage it: with the admin password, or from a device.
    pub fn owned(&self) -> bool { self.lock().owned() }
    pub fn has_admin(&self) -> bool { self.lock().admin.is_some() }
    pub fn era(&self) -> u64 { self.lock().era }

    /// Does this only if they still may, and nobody can take that away meanwhile.
    pub fn allowed<T>(&self, by: &Right, f: impl FnOnce() -> T) -> Result<T> {
        let s = self.lock();
        if s.allows(by) { Ok(f()) } else { Err(NOT_ANY_MORE.into()) }
    }

    /// The first owner's choice.
    pub async fn set_admin(&self, password: String) -> Result<()> {
        let h = self.hash(password).await?;
        let mut s = self.lock();
        if s.owned() { return Err(TAKEN.into()) }
        let mut new = s.clone();
        new.admin = Some(h);
        new.has_owner("");
        self.save(&mut s, new)
    }

    /// Nobody manages it any more, whether or not that could be saved. All devices keep their mail. `also` is done in the same moment.
    pub fn forget_owner(&self, also: impl FnOnce()) -> Result<()> {
        let mut s = self.lock();
        s.admin = None;
        for d in &mut s.devices { (d.key, d.key_until) = (None, None) }
        s.era += 1;
        also();
        let new = s.clone();
        self.save(&mut s, new)
    }

    pub async fn is_admin(&self, password: String) -> bool {
        let h = self.lock().admin.clone();
        let known = h.is_some();
        self.verify(password, h.unwrap_or_else(|| self.nobody.clone())).await && known
    }

    pub fn devices(&self) -> Vec<Device> {
        let now = unix_now();
        self.lock().devices.iter().filter(|d| d.gone || !d.is_over(now)).cloned().collect()
    }

    /// Makes a password for a new device, and a key if it may manage this server.
    pub async fn add_device(&self, name: &str, who: For, by: &Right) -> Result<New> {
        let id = loop {
            let id = random_word(ID);
            if !self.lock().devices.iter().any(|d| d.id == id) { break id }
        };
        let secret = random_word(SECRET);
        let hash = self.hash(secret.clone()).await?;
        let key = matches!(who, For::First | For::Guest(true)).then(|| id.clone() + &random_word(KEY));
        let now = unix_now();
        let mut s = self.lock();
        if !s.allows(by) { return Err(NOT_ANY_MORE.into()) }
        if who == For::First && s.owned() { return Err(TAKEN.into()) }
        let mut new = s.clone();
        new.devices.retain(|d| d.gone || !d.is_over(now));
        if new.devices.len() >= MOST_DEVICES { return Err(FULL.into()) }
        let unused = Some(now + UNUSED);
        new.devices.push(Device { id: id.clone(), name: name.into(), hash, created: now, used: None, key: key.as_deref().map(digest), until: unused.filter(|_| key.is_some() || who == For::Another), key_until: unused.filter(|_| key.is_some()), gone: false });
        self.save(&mut s, new)?;
        let all = id.clone() + &secret;
        Ok(New { id, password: all.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c)).collect::<Vec<_>>().join("-"), key })
    }

    /// Lets a device that is here already manage the server. An older key of its own stops working.
    /// `first`: only while the server belongs to nobody.
    pub fn give_key(&self, id: &str, first: bool, by: &Right) -> Result<String> {
        let key = id.to_owned() + &random_word(KEY);
        let mut s = self.lock();
        if !s.allows(by) { return Err(NOT_ANY_MORE.into()) }
        if first && s.owned() { return Err(TAKEN.into()) }
        let mut new = s.clone();
        let d = new.devices.iter_mut().find(|d| d.id == id && !d.gone).ok_or("That device was removed.")?;
        if !d.surely_manages() { d.key_until = Some(unix_now() + UNUSED) }
        d.key = Some(digest(&key));
        self.save(&mut s, new)?;
        Ok(key)
    }

    /// The id of the device that manages the server with this key.
    pub fn check_key(&self, key: &str) -> Option<String> {
        // Hashed in any case, so that it takes equally long.
        let hash = digest(key);
        let id = key.get(..ID)?.to_owned();
        let known = self.lock().devices.iter().find(|d| d.id == id && d.manages()).and_then(|d| d.key.clone())?;
        if !bool::from(known.as_bytes().ct_eq(hash.as_bytes())) { return None }
        self.used(&id, true);
        Some(id)
    }

    /// Its access ends now, also if that cannot be saved. Then it stays in the list, and this says so. If it managed the server,
    /// `also` is done in the same moment. True if it did.
    pub fn remove_device(&self, id: &str, by: &Right, also: impl FnOnce()) -> Result<bool> {
        let mut s = self.lock();
        if !s.allows(by) { return Err(NOT_ANY_MORE.into()) }
        let Some(d) = s.devices.iter_mut().find(|d| d.id == id) else { return Ok(false) };
        let managed = d.manages();
        d.gone = true;
        if managed { s.era += 1; also() }
        self.removed.send_modify(|n| *n += 1);
        let new = s.clone();
        self.save(&mut s, new).map_err(|e| { crate::say!("The state could not be saved: {e}"); NOT_SAVED })?;
        Ok(managed)
    }
    /// Tries again to write down what was removed.
    pub fn finish_removals(&self) {
        let mut s = self.lock();
        if s.devices.iter().any(|d| d.gone) { let new = s.clone(); if self.save(&mut s, new).is_ok() { crate::say!("What was removed is written down now.") } }
    }

    pub fn knows(&self, id: &str) -> bool { let now = unix_now(); self.lock().devices.iter().any(|d| d.id == id && !d.is_over(now)) }
    pub fn removals(&self) -> watch::Receiver<u64> { self.removed.subscribe() }

    /// The id of the device this password belongs to.
    pub async fn check_device(&self, password: &str) -> Option<String> {
        let plain = plain(password);
        let (id, secret) = if plain.is_ascii() && plain.len() == ID + SECRET { plain.split_at(ID) } else { ("", "") };
        let found = self.lock().devices.iter().find(|d| d.id == id).map(|d| d.hash.clone());
        let known = found.is_some();
        let right = self.verify(secret.into(), found.unwrap_or_else(|| self.nobody.clone())).await;
        // It may have been removed while the hash was computed.
        if !(right && known && self.knows(id)) { return None }
        self.used(id, false);
        Some(id.into())
    }
    /// Whether this looks like the password of a device that is here. No proof of anything, but it costs nothing to ask.
    pub fn may_be_device(&self, password: &str) -> bool { let p = plain(password); p.is_ascii() && p.len() == ID + SECRET && self.knows(&p[..ID]) }

    /// Remembers the hour, not every connection. A password or key that is used has arrived, and stays.
    fn used(&self, id: &str, with_key: bool) {
        let now = unix_now();
        let mut s = self.lock();
        let mut new = s.clone();
        let Some(d) = new.devices.iter_mut().find(|d| d.id == id) else { return };
        // The password and the key of a new device came together.
        let key_came = d.key_until.is_some() && (with_key || d.until.is_some());
        if d.until.is_none() && !key_came && d.used.is_some_and(|u| now.saturating_sub(u) < 3600) { return }
        (d.until, d.used) = (None, Some(now));
        if key_came {
            d.key_until = None;
            if !s.owned() { new.has_owner(id) }
        }
        if let Err(e) = self.save(&mut s, new) { crate::say!("The state could not be saved: {e}"); }
    }

    async fn hash(&self, password: String) -> Result<String> {
        let _turn = self.hashing.acquire().await?;
        tokio::task::spawn_blocking(move || hash(&password)).await?
    }

    async fn verify(&self, password: String, hash: String) -> bool {
        let Ok(_turn) = self.hashing.acquire().await else { return false };
        tokio::task::spawn_blocking(move || PasswordHash::new(&hash).is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())).await.unwrap_or(false)
    }
}

pub const NOT_ANY_MORE: &str = "This was taken back in the meantime.";
pub const NOT_SAVED: &str = "The device is cut off now, but the server could not write that down, so it would come back after a restart. Is the server's disk full?";
const TAKEN: &str = "This server has an owner already.";
pub const FULL: &str = "There are 50 devices already. Remove one first.";
impl Saved {
    fn owned(&self) -> bool { self.admin.is_some() || self.devices.iter().any(Device::surely_manages) }
    fn allows(&self, by: &Right) -> bool { match by { Right::Since(era) => *era == self.era, Right::Of(id) => self.devices.iter().any(|d| d.id == *id && d.manages()) } }
    /// It belongs to somebody now. Whoever else got a key with the setup code, and has not used it, does not.
    fn has_owner(&mut self, id: &str) {
        self.devices.retain(|d| d.id == id || d.until.is_none() || d.key_until.is_none());
        for d in self.devices.iter_mut().filter(|d| d.id != id && d.key_until.is_some()) { (d.key, d.key_until) = (None, None) }
    }
}
/// Case, spaces and dashes do not matter, as people type it on phones.
fn plain(password: &str) -> String { password.chars().filter(|c| !matches!(c, '-' | ' ')).map(|c| c.to_ascii_lowercase()).collect() }

/// Held by the server that uses this folder, until it ends. None while another one has it.
pub fn alone(data: &Path) -> Result<Option<fs::File>> {
    let f = fs::OpenOptions::new().create(true).append(true).open(data.join("lock"))?;
    match f.try_lock() { Ok(()) => Ok(Some(f)), Err(fs::TryLockError::WouldBlock) => Ok(None), Err(fs::TryLockError::Error(e)) => Err(e.into()) }
}

fn digest(key: &str) -> String { Sha256::digest(key).iter().map(|b| format!("{b:02x}")).collect() }
fn hash(password: &str) -> Result<String> { Ok(Argon2::default().hash_password(password.as_bytes()).map_err(|e| e.to_string())?.to_string()) }

/// Writes a file only this user can read, all of it or nothing.
pub fn write_private(file: &Path, data: &[u8]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let new = file.with_extension("new");
    let _ = fs::remove_file(&new);
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new)?;
    f.write_all(data)?;
    f.sync_all()?;
    fs::rename(&new, file)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const NOW: Right = Right::Since(0);

    fn fresh(name: &str) -> (PathBuf, State) {
        let dir = std::env::temp_dir().join(format!("ugot-server-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let s = State::load(&dir.join("state.json")).unwrap();
        (dir, s)
    }

    #[tokio::test]
    async fn device_passwords_work_until_removed_and_are_kept_as_hashes() {
        let (dir, s) = fresh("devices");
        let phone = s.add_device("Phone", For::Guest(false), &NOW).await.unwrap().password;
        let laptop = s.add_device("Laptop", For::Guest(false), &NOW).await.unwrap().password;
        assert_ne!(phone, laptop);
        let id = s.check_device(&phone).await.unwrap();
        assert_eq!(s.check_device(&phone.to_uppercase().replace('-', " ")).await.as_deref(), Some(id.as_str()));

        let text = fs::read_to_string(dir.join("state.json")).unwrap();
        assert!(text.contains("$argon2id$"));
        let bare = phone.replace('-', "");
        assert!(!text.contains(&phone) && !text.contains(&bare) && !text.contains(&bare[ID..]));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(dir.join("state.json")).unwrap().permissions().mode() & 0o777, 0o600);

        let again = State::load(&dir.join("state.json")).unwrap();
        assert!(again.check_device(&phone).await.is_some(), "after a restart");
        let removals = s.removals();
        s.remove_device(&id, &NOW, || panic!("it managed nothing")).unwrap();
        assert!(removals.has_changed().unwrap());
        assert!(s.check_device(&phone).await.is_none());
        assert!(s.check_device(&laptop).await.is_some());
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn wrong_device_passwords() {
        let (dir, s) = fresh("wrong");
        let right = s.add_device("Phone", For::Guest(false), &NOW).await.unwrap().password;
        let other_secret = format!("{}-aaaa-aaaa-aaaa-aaaa-aaaa", &right[..4]);
        for p in ["", "-", "nobody", "aaaa", &right[..right.len() - 1], &format!("{right}a"), &other_secret, "ééééééééééééé", "\0", &"x".repeat(100_000)] {
            assert!(s.check_device(p).await.is_none(), "{p:.40}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn admin() {
        let (dir, s) = fresh("admin");
        assert!(!s.is_admin("nobody".into()).await, "the stand-in hash lets nobody in");
        s.set_admin("a long password".into()).await.unwrap();
        assert!(s.is_admin("a long password".into()).await);
        assert!(!s.is_admin("a long passwors".into()).await);
        assert!(!s.is_admin("nobody".into()).await);
        fs::remove_dir_all(dir).unwrap();
    }
    #[tokio::test]
    async fn keys_to_manage_it() {
        let (dir, s) = fresh("keys");
        assert!(!s.owned());
        let first = s.add_device("Mac", For::First, &NOW).await.unwrap();
        let key = first.key.unwrap();
        assert!(!s.owned(), "its key may not have arrived");
        assert_eq!(s.check_key(&key).as_deref(), Some(first.id.as_str()));
        assert!(s.owned() && s.add_device("Other", For::First, &NOW).await.is_err() && s.set_admin("a long password".into()).await.is_err(), "only one is first");
        let guest = s.add_device("Phone", For::Guest(false), &NOW).await.unwrap();
        assert!(guest.key.is_none());
        let swapped = guest.id.clone() + &key[ID..];
        for bad in ["", "a", "é", &key[..key.len() - 1], &(key.clone() + "a"), &key.to_uppercase(), &swapped, &first.password, &"x".repeat(9000)] { assert!(s.check_key(bad).is_none(), "{bad:.40}") }
        // The one is not good for the other.
        assert!(s.check_device(&key).await.is_none() && s.check_device(&first.password).await.is_some());
        assert!(!fs::read_to_string(dir.join("state.json")).unwrap().contains(&key[ID..]));

        let later = s.give_key(&guest.id, false, &NOW).unwrap();
        assert!(s.check_key(&later).is_some() && s.check_key(&s.give_key(&guest.id, false, &NOW).unwrap()).is_some() && s.check_key(&later).is_none());
        let mut told = false;
        assert!(s.remove_device(&first.id, &NOW, || told = true).unwrap() && told);
        assert!(s.check_key(&key).is_none() && s.owned());
        s.forget_owner(|| ()).unwrap();
        assert!(!s.owned() && s.check_device(&guest.password).await.is_some(), "its mail goes on");
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_password_that_never_arrived_is_forgotten() {
        let (dir, s) = fresh("unused");
        let (lost, came) = (s.add_device("Phone", For::Another, &NOW).await.unwrap(), s.add_device("Phone", For::Another, &NOW).await.unwrap());
        assert!(s.check_device(&came.password).await.is_some());
        for d in &mut s.lock().devices { if let Some(u) = &mut d.until { *u = unix_now() - 1 } }
        assert_eq!(s.devices().iter().map(|d| d.id.clone()).collect::<Vec<_>>(), [came.id]);
        assert!(s.check_device(&lost.password).await.is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    /// The file of the version before this one, and this one's read by it: what it does not know it passes over.
    #[tokio::test]
    async fn an_older_file_is_read() {
        let (dir, s) = fresh("older");
        let p = s.add_device("Phone", For::Guest(false), &NOW).await.unwrap().password;
        let text = fs::read_to_string(dir.join("state.json")).unwrap();
        assert!(!text.contains("\"key\"") && !text.contains("\"until\""), "written as before: {text}");
        assert!(State::load(&dir.join("state.json")).unwrap().check_device(&p).await.is_some());
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_key_that_never_arrived_owns_nothing() {
        let (dir, s) = fresh("lost-key");
        let (lost, mine, thief) = (s.add_device("Mac", For::First, &NOW).await.unwrap(), s.add_device("Mac", For::First, &NOW).await.unwrap(), s.add_device("Mac", For::First, &NOW).await.unwrap());
        // Its mail password came with its key, so that counts as well.
        assert!(!s.owned() && s.check_device(&mine.password).await.is_some() && s.owned());
        assert!(s.check_key(&lost.key.unwrap()).is_none() && s.check_key(&thief.key.unwrap()).is_none() && s.check_device(&thief.password).await.is_none(), "only one is first");
        assert!(s.check_key(&mine.key.unwrap()).is_some() && s.devices().len() == 1);
        // A guest that never came is forgotten, and one that gets mail here already stays without its key.
        let (never, phone) = (s.add_device("Laptop", For::Guest(true), &NOW).await.unwrap(), s.add_device("Phone", For::Guest(false), &NOW).await.unwrap());
        let key = s.give_key(&phone.id, false, &NOW).unwrap();
        assert!(s.check_device(&phone.password).await.is_some() && s.devices().iter().filter(|d| d.surely_manages()).count() == 1, "mail says nothing about a later key");
        for d in &mut s.lock().devices { for u in [&mut d.until, &mut d.key_until].into_iter().flatten() { *u = unix_now() - 1 } }
        assert!(s.check_key(&never.key.unwrap()).is_none() && s.check_key(&key).is_none() && s.check_device(&phone.password).await.is_some() && s.devices().len() == 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn an_admin_password_ends_what_the_setup_code_gave_others() {
        let (dir, s) = fresh("admin-first");
        let other = s.add_device("Mac", For::First, &NOW).await.unwrap();
        s.set_admin("a long password".into()).await.unwrap();
        assert!(s.check_key(&other.key.unwrap()).is_none() && s.check_device(&other.password).await.is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    /// Whoever was removed cannot finish what they began before.
    #[tokio::test]
    async fn a_right_that_was_taken_back() {
        let (dir, s) = fresh("rights");
        let me = s.add_device("Mac", For::Guest(true), &NOW).await.unwrap();
        s.check_key(me.key.as_ref().unwrap()).unwrap();
        let thief = s.add_device("Laptop", For::Guest(true), &NOW).await.unwrap();
        s.check_key(thief.key.as_ref().unwrap()).unwrap();
        let (by_me, by_thief) = (Right::Of(me.id.clone()), Right::Of(thief.id.clone()));
        assert!(s.allowed(&by_thief, || ()).is_ok() && s.allowed(&NOW, || ()).is_ok());
        s.remove_device(&thief.id, &by_me, || ()).unwrap();
        for by in [&by_thief, &NOW] {
            assert!(s.allowed(by, || panic!("it may not")).is_err() && s.give_key(&me.id, false, by).is_err() && s.remove_device(&me.id, by, || ()).is_err());
            for who in [For::Another, For::Guest(true), For::Guest(false)] { assert_eq!(s.add_device("Back", who, by).await.err().unwrap().to_string(), NOT_ANY_MORE) }
        }
        assert!(s.allowed(&by_me, || ()).is_ok() && s.allowed(&Right::Since(s.era()), || ()).is_ok());
        s.forget_owner(|| ()).unwrap();
        assert!(s.allowed(&by_me, || ()).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    /// As with a full disk: nothing is given that a restart would forget, and what is taken away is gone at once.
    #[tokio::test]
    async fn when_nothing_can_be_saved() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, s) = fresh("full");
        let locked = |yes: bool| fs::set_permissions(&dir, fs::Permissions::from_mode(if yes { 0o500 } else { 0o700 })).unwrap();
        locked(true);
        assert!(s.set_admin("a long password".into()).await.is_err() && !s.has_admin() && s.add_device("Mac", For::First, &NOW).await.is_err() && s.devices().is_empty());
        locked(false);
        let (mac, phone) = (s.add_device("Mac", For::First, &NOW).await.unwrap(), s.add_device("Phone", For::Guest(false), &NOW).await.unwrap());
        s.check_key(mac.key.as_ref().unwrap()).unwrap();
        locked(true);
        assert!(s.give_key(&phone.id, false, &NOW).is_err() && !s.devices().iter().any(|d| d.id == phone.id && d.manages()));
        let watch = s.removals();
        assert_eq!(s.remove_device(&phone.id, &NOW, || ()).unwrap_err().to_string(), NOT_SAVED);
        assert!(watch.has_changed().unwrap() && !s.knows(&phone.id) && s.check_device(&phone.password).await.is_none());
        assert!(s.devices().iter().any(|d| d.id == phone.id && d.gone), "still in the list");
        s.finish_removals();
        assert_eq!(s.devices().len(), 2);
        locked(false);
        s.finish_removals();
        assert_eq!(s.devices().len(), 1);
        assert!(State::load(&dir.join("state.json")).unwrap().check_device(&phone.password).await.is_none(), "after a restart");
        locked(true);
        assert!(s.forget_owner(|| ()).is_err() && !s.owned() && s.check_key(mac.key.as_ref().unwrap()).is_none());
        locked(false);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_server_for_each_folder() {
        let (dir, _) = fresh("alone");
        let first = alone(&dir).unwrap();
        assert!(first.is_some() && alone(&dir).unwrap().is_none());
        drop(first);
        assert!(alone(&dir).unwrap().is_some());
        fs::remove_dir_all(dir).unwrap();
    }
}
