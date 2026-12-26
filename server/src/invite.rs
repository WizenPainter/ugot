//! Codes that let a device in: each works once and for a short time. Only their hashes are kept.

use crate::{random_word, say, state::write_private, unix_now, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};
use subtle::ConstantTimeEq;

/// For a code that somebody types on another device.
pub const SHORT: u64 = 10 * 60;
/// For the link that the command `link` prints.
pub const LONG: u64 = 3600;
const MOST: usize = 10;

#[derive(Clone, Serialize, Deserialize)]
pub struct Invite { hash: String, until: u64, pub manages: bool }

pub struct Invites {
    /// Left there by the command `link`, which only this user of the machine can run.
    file: PathBuf,
    open: Mutex<Vec<Invite>>,
    /// Printed in the log while the server belongs to nobody.
    setup: Mutex<Option<String>>,
}

/// Case, spaces and dashes do not matter, as people type it.
fn digest(code: &str) -> String {
    let plain: String = code.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect();
    Sha256::digest(plain).iter().map(|b| format!("{b:02x}")).collect()
}
fn grouped(n: usize) -> String { random_word(n).as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c)).collect::<Vec<_>>().join("-") }

/// What Ugot takes, and what a browser opens. The code is behind "#", which browsers keep to themselves.
pub fn link(page: &str, code: &str) -> String { format!("{page}/#{code}") }

/// Makes a code that a running server with this data folder will take.
pub fn leave(data: &Path) -> Result<String> {
    let code = grouped(20);
    write_private(&data.join("link.json"), &serde_json::to_vec(&Invite { hash: digest(&code), until: unix_now() + LONG, manages: true })?)?;
    Ok(code)
}

impl Invites {
    pub fn new(data: &Path) -> Self { Self { file: data.join("link.json"), open: Mutex::default(), setup: Mutex::default() } }
    fn open(&self) -> MutexGuard<'_, Vec<Invite>> { self.open.lock().unwrap_or_else(|e| e.into_inner()) }
    fn first(&self) -> MutexGuard<'_, Option<String>> { self.setup.lock().unwrap_or_else(|e| e.into_inner()) }

    /// Says in the log how to become the owner.
    pub fn announce(&self, page: &str) {
        let code = grouped(20);
        say!("\n  This server belongs to nobody yet. In Ugot, add an account, choose Proton Mail and \"On a server\", and paste\n  {}\n  Or open {page} and enter this setup code:  {code}\n", link(page, &code));
        *self.first() = Some(code);
    }
    pub fn is_setup(&self, code: &str) -> bool { self.first().as_ref().is_some_and(|c| digest(c).as_bytes().ct_eq(digest(code).as_bytes()).into()) }
    pub fn is_announced(&self) -> bool { self.first().is_some() }
    pub fn setup_done(&self) { *self.first() = None }

    pub fn make(&self, manages: bool) -> String {
        let code = grouped(8);
        let now = unix_now();
        let mut open = self.open();
        open.retain(|i| i.until > now);
        if open.len() >= MOST { open.remove(0); }
        open.push(Invite { hash: digest(&code), until: now + SHORT, manages });
        code
    }

    /// Uses a code up. `manager`: only one that lets its device manage the server will do, and others stay as they are.
    pub fn take(&self, code: &str, manager: bool) -> Option<Invite> {
        let (hash, now) = (digest(code), unix_now());
        let fits = |i: &Invite| bool::from(i.hash.as_bytes().ct_eq(hash.as_bytes())) && i.until > now && (i.manages || !manager);
        let mut open = self.open();
        if let Some(at) = open.iter().position(fits) { return Some(open.remove(at)) }
        // Read under the same lock, so that two at once cannot both have it.
        let left: Invite = serde_json::from_slice(&fs::read(&self.file).ok()?).ok()?;
        (fits(&left) && fs::remove_file(&self.file).is_ok()).then_some(left)
    }
    /// No code that was made so far works any more. What the command left is read only by deleting it, so it is enough to try.
    pub fn clear(&self) { self.open().clear(); let _ = fs::remove_file(&self.file); }
    /// What it was for did not work out, so it may be used again.
    pub fn give_back(&self, i: Invite) { self.open().push(i) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(name: &str) -> (PathBuf, Invites) {
        let dir = std::env::temp_dir().join(format!("ugot-invite-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        (dir.clone(), Invites::new(&dir))
    }

    #[test]
    fn a_code_works_once_and_not_for_long() {
        let (dir, i) = fresh("once");
        let (a, b) = (i.make(false), i.make(true));
        assert_eq!((a.len(), a.as_bytes()[4]), (9, b'-'));
        for bad in ["", "-", "aaaa-aaaa", &a[..8], &format!("{a}a")] { assert!(i.take(bad, false).is_none(), "{bad}") }
        assert!(i.take(&a, true).is_none(), "it may not manage");
        assert!(!i.take(&a.to_uppercase().replace('-', " "), false).unwrap().manages);
        assert!(i.take(&a, false).is_none());
        let kept = i.take(&b, true).unwrap();
        i.give_back(kept);
        assert!(i.take(&b, true).unwrap().manages);
        let late = i.make(true);
        for x in i.open().iter_mut() { x.until = unix_now() }
        assert!(i.take(&late, false).is_none());
        let left = leave(&dir).unwrap();
        let gone = [i.make(true), i.make(false), left];
        i.clear();
        assert!(gone.iter().all(|c| i.take(c, false).is_none()) && !dir.join("link.json").exists());
        let first = i.make(true);
        for _ in 0..MOST { i.make(true); }
        assert!(i.open().len() == MOST && i.take(&first, false).is_none(), "the oldest goes first");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_command_leaves_one_for_the_server() {
        let (dir, i) = fresh("left");
        assert!(i.take("", false).is_none());
        let code = leave(&dir).unwrap();
        assert!(!fs::read_to_string(dir.join("link.json")).unwrap().contains(&code));
        assert!(i.take("aaaa-aaaa-aaaa-aaaa-aaaa", false).is_none());
        assert!(i.take(&code, true).unwrap().manages && i.take(&code, true).is_none());
        for junk in ["", "[]", "{\"hash\":\"\",\"until\":99999999999,\"manages\":true}"] { fs::write(dir.join("link.json"), junk).unwrap(); assert!(i.take("", false).is_none()); }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_setup_code() {
        let (dir, i) = fresh("setup");
        assert!(!i.is_setup(""));
        i.announce("https://localhost");
        let code = i.first().clone().unwrap();
        assert!(i.is_setup(&code) && !i.is_setup("") && i.take(&code, false).is_none());
        i.setup_done();
        assert!(!i.is_setup(&code));
        fs::remove_dir_all(dir).unwrap();
    }
}
