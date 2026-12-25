//! What the server remembers: the admin password and the device passwords, both only as argon2 hashes.

use crate::{random_word, unix_now, Result};
use argon2::{
    password_hash::{phc::PasswordHash, PasswordHasher, PasswordVerifier},
    Argon2,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};
use tokio::sync::{watch, Semaphore};

pub const MOST_DEVICES: usize = 50;
const ID: usize = 4;
const SECRET: usize = 20;

#[derive(Clone, Serialize, Deserialize)]
pub struct Device { pub id: String, pub name: String, hash: String, pub created: u64, pub used: Option<u64> }

#[derive(Default, Serialize, Deserialize)]
struct Saved { admin: Option<String>, #[serde(default)] devices: Vec<Device> }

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

    /// Written beside the old file first, so that a crash leaves one of the two.
    fn save(&self, s: &Saved) -> Result<()> { write_private(&self.file, &serde_json::to_vec_pretty(s)?) }

    pub fn has_admin(&self) -> bool { self.lock().admin.is_some() }

    pub async fn set_admin(&self, password: String) -> Result<()> {
        let h = self.hash(password).await?;
        let mut s = self.lock();
        s.admin = Some(h);
        self.save(&s)
    }

    pub fn forget_admin(&self) -> Result<()> {
        let mut s = self.lock();
        s.admin = None;
        self.save(&s)
    }

    pub async fn is_admin(&self, password: String) -> bool {
        let h = self.lock().admin.clone();
        let known = h.is_some();
        self.verify(password, h.unwrap_or_else(|| self.nobody.clone())).await && known
    }

    pub fn devices(&self) -> Vec<Device> { self.lock().devices.clone() }

    /// Makes a password for a new device. This is the only time it can be seen.
    pub async fn add_device(&self, name: &str) -> Result<String> {
        let id = loop {
            let id = random_word(ID);
            if !self.lock().devices.iter().any(|d| d.id == id) { break id }
        };
        let secret = random_word(SECRET);
        let hash = self.hash(secret.clone()).await?;
        let mut s = self.lock();
        if s.devices.len() >= MOST_DEVICES { return Err(format!("There are {MOST_DEVICES} devices already.").into()) }
        s.devices.push(Device { id: id.clone(), name: name.into(), hash, created: unix_now(), used: None });
        self.save(&s)?;
        let all = id + &secret;
        Ok(all.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c)).collect::<Vec<_>>().join("-"))
    }

    pub fn remove_device(&self, id: &str) -> Result<()> {
        let mut s = self.lock();
        s.devices.retain(|d| d.id != id);
        self.save(&s)?;
        drop(s);
        self.removed.send_modify(|n| *n += 1);
        Ok(())
    }

    pub fn knows(&self, id: &str) -> bool { self.lock().devices.iter().any(|d| d.id == id) }
    pub fn removals(&self) -> watch::Receiver<u64> { self.removed.subscribe() }

    /// The id of the device this password belongs to. Case, spaces and dashes do not matter, as people type it on phones.
    pub async fn check_device(&self, password: &str) -> Option<String> {
        let plain: String = password.chars().filter(|c| !matches!(c, '-' | ' ')).map(|c| c.to_ascii_lowercase()).collect();
        let (id, secret) = if plain.is_ascii() && plain.len() == ID + SECRET { plain.split_at(ID) } else { ("", "") };
        let found = self.lock().devices.iter().find(|d| d.id == id).map(|d| d.hash.clone());
        let known = found.is_some();
        let right = self.verify(secret.into(), found.unwrap_or_else(|| self.nobody.clone())).await;
        // It may have been removed while the hash was computed.
        if !(right && known && self.knows(id)) { return None }
        self.used(id);
        Some(id.into())
    }

    /// Remembers the day, not every connection.
    fn used(&self, id: &str) {
        let now = unix_now();
        let mut s = self.lock();
        let Some(d) = s.devices.iter_mut().find(|d| d.id == id) else { return };
        if d.used.is_some_and(|u| now.saturating_sub(u) < 3600) { return }
        d.used = Some(now);
        if let Err(e) = self.save(&s) { crate::say!("The state could not be saved: {e}"); }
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
        let phone = s.add_device("Phone").await.unwrap();
        let laptop = s.add_device("Laptop").await.unwrap();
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
        s.remove_device(&id).unwrap();
        assert!(removals.has_changed().unwrap());
        assert!(s.check_device(&phone).await.is_none());
        assert!(s.check_device(&laptop).await.is_some());
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn wrong_device_passwords() {
        let (dir, s) = fresh("wrong");
        let right = s.add_device("Phone").await.unwrap();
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
}
