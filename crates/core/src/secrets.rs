use crate::{Error, Result};
use std::{collections::HashMap, sync::Mutex};

/// Passwords, OAuth refresh tokens, AI keys and the database key. Never logged, never in the database.
pub trait SecretStore: Send + Sync + 'static {
    fn get(&self, key: &str) -> Result<Option<String>>;
    fn set(&self, key: &str, value: &str) -> Result<()>;
    fn delete(&self, key: &str) -> Result<()>;
}

#[derive(Default)]
pub struct MemorySecrets(Mutex<HashMap<String, String>>);
impl SecretStore for MemorySecrets {
    fn get(&self, key: &str) -> Result<Option<String>> { Ok(self.0.lock().unwrap().get(key).cloned()) }
    fn set(&self, key: &str, value: &str) -> Result<()> { self.0.lock().unwrap().insert(key.into(), value.into()); Ok(()) }
    fn delete(&self, key: &str) -> Result<()> { self.0.lock().unwrap().remove(key); Ok(()) }
}

/// Where the system keeps secrets: the Keychain, Windows Credential Manager, or the Secret Service on Linux.
/// Where there is none, every call fails and says so. Nothing is ever written anywhere else instead.
pub struct KeychainSecrets { service: String }
impl KeychainSecrets {
    pub fn new(service: impl Into<String>) -> Self { Self { service: service.into() } }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
impl SecretStore for KeychainSecrets {
    fn get(&self, key: &str) -> Result<Option<String>> {
        match security_framework::passwords::get_generic_password(&self.service, key) {
            Ok(b) => String::from_utf8(b).map(Some).map_err(|_| Error::Secret(t!("not text").into())),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(Error::Secret(e.to_string())),
        }
    }
    fn set(&self, key: &str, value: &str) -> Result<()> {
        security_framework::passwords::set_generic_password(&self.service, key, value.as_bytes()).map_err(|e| Error::Secret(e.to_string()))
    }
    fn delete(&self, key: &str) -> Result<()> {
        match security_framework::passwords::delete_generic_password(&self.service, key) {
            Err(e) if e.code() != NOT_FOUND => Err(Error::Secret(e.to_string())),
            _ => Ok(()),
        }
    }
}
#[cfg(any(target_os = "macos", target_os = "ios"))]
const NOT_FOUND: i32 = -25300; // errSecItemNotFound

#[cfg(target_os = "linux")]
impl KeychainSecrets {
    /// Runs on a thread of its own: callers may be inside an async runtime, which must not be blocked on itself.
    fn ask<T: Send>(&self, key: Option<&str>, f: impl AsyncFnOnce(oo7::dbus::Collection, HashMap<&str, &str>) -> std::result::Result<T, oo7::dbus::Error> + Send) -> Result<T> {
        let work = move || futures_lite::future::block_on(async {
            let service = oo7::dbus::Service::new().await?;
            // The one that is unlocked at login. Asks for its password if it is not.
            let c = service.default_collection().await?;
            if c.is_locked().await? { c.unlock(None).await?; }
            let mut about = HashMap::from([("application", self.service.as_str())]);
            if let Some(k) = key { about.insert("key", k); }
            f(c, about).await
        });
        std::thread::scope(|s| s.spawn(work).join()).map_err(|_| Error::Secret(t!("the password store did not answer").into()))?.map_err(|e| {
            use oo7::dbus::{Error as E, ServiceError as S};
            Error::Secret(match e {
                E::Dismissed => t!("the keyring stayed locked. Ugot needs it for its passwords. Unlock it and try again").into(),
                E::Service(S::IsLocked(_)) => t!("the keyring is locked. Unlock it and try again").into(),
                E::ZBus(_) | E::Service(S::ZBus(_)) | E::IO(_) => format!("this system has no place for passwords that Ugot can use. Install and start gnome-keyring (or KWallet or KeePassXC with its Secret Service on), then open Ugot again. Ugot does not keep passwords in a plain file ({e})"),
                e => e.to_string(),
            })
        })
    }
}
#[cfg(target_os = "linux")]
impl SecretStore for KeychainSecrets {
    fn get(&self, key: &str) -> Result<Option<String>> {
        let found = self.ask(Some(key), async |c, about| {
            let Some(i) = c.search_items(&about).await?.into_iter().next() else { return Ok(None) };
            if i.is_locked().await? { i.unlock(None).await?; }
            i.secret().await.map(|s| Some(s.as_bytes().to_vec()))
        })?;
        found.map(|b| String::from_utf8(b).map_err(|_| Error::Secret(t!("not text").into()))).transpose()
    }
    fn set(&self, key: &str, value: &str) -> Result<()> {
        self.ask(Some(key), async |c, about| c.create_item(&format!("{}: {key}", self.service), &about, value, true, None).await.map(|_| ()))
    }
    fn delete(&self, key: &str) -> Result<()> {
        self.ask(Some(key), async |c, about| { for i in c.search_items(&about).await? { i.delete(None).await? } Ok(()) })
    }
}

/// Windows takes 2560 bytes for one secret, and a token can be longer. A long one is kept in several, the first of which
/// begins with how many there are and how long it is.
#[cfg(any(windows, test))]
mod parts {
    pub const MOST: usize = 2400;
    pub fn split(v: &str) -> Vec<Vec<u8>> {
        let mut p: Vec<Vec<u8>> = v.as_bytes().chunks(MOST).map(<[u8]>::to_vec).collect();
        if p.is_empty() { p.push(vec![]) }
        let head = format!("{} {}\n", p.len(), v.len());
        p[0].splice(0..0, head.into_bytes());
        p
    }
    /// How many, how long, and the beginning.
    pub fn first(b: &[u8]) -> Option<(usize, usize, &[u8])> {
        let at = b.iter().position(|c| *c == b'\n')?;
        let (n, len) = std::str::from_utf8(&b[..at]).ok()?.split_once(' ')?;
        Some((n.parse().ok().filter(|n| (1..=64).contains(n))?, len.parse().ok()?, &b[at + 1..]))
    }
}

#[cfg(windows)]
impl KeychainSecrets {
    fn target(&self, key: &str, part: usize) -> Vec<u16> {
        let part = if part == 0 { String::new() } else { format!("#{part}") };
        format!("{}/{key}{part}\0", self.service).encode_utf16().collect()
    }
    fn read(&self, key: &str, part: usize) -> Result<Option<Vec<u8>>> {
        use windows::Win32::{Foundation::ERROR_NOT_FOUND, Security::Credentials::*};
        let (name, mut c) = (self.target(key, part), std::ptr::null_mut());
        // SAFETY: the name ends in a zero and lives through the call; what comes back is read once and given back.
        unsafe {
            match CredReadW(windows::core::PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, None, &mut c) {
                Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => return Ok(None),
                Err(e) => return Err(Error::Secret(e.message())),
                Ok(()) => {}
            }
            let v = if (*c).CredentialBlobSize == 0 { vec![] } else { std::slice::from_raw_parts((*c).CredentialBlob, (*c).CredentialBlobSize as usize).to_vec() };
            CredFree(c.cast());
            Ok(Some(v))
        }
    }
    fn remove(&self, key: &str, part: usize) -> Result<bool> {
        use windows::Win32::{Foundation::ERROR_NOT_FOUND, Security::Credentials::*};
        let name = self.target(key, part);
        // SAFETY: the name ends in a zero and lives through the call.
        match unsafe { CredDeleteW(windows::core::PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, None) } {
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(false),
            Err(e) => Err(Error::Secret(e.message())),
            Ok(()) => Ok(true),
        }
    }
}
#[cfg(windows)]
impl SecretStore for KeychainSecrets {
    fn get(&self, key: &str) -> Result<Option<String>> {
        let Some(b) = self.read(key, 0)? else { return Ok(None) };
        let damaged = || Error::Secret(t!("a password in Windows Credential Manager is damaged").into());
        let (n, len, start) = parts::first(&b).ok_or_else(damaged)?;
        let mut all = start.to_vec();
        for i in 1..n { all.extend(self.read(key, i)?.ok_or_else(damaged)?) }
        if all.len() != len { return Err(damaged()) }
        String::from_utf8(all).map(Some).map_err(|_| damaged())
    }
    fn set(&self, key: &str, value: &str) -> Result<()> {
        use windows::Win32::Security::Credentials::*;
        let all = parts::split(value);
        // The first one last: it says how many belong together.
        for (i, mut b) in all.iter().cloned().enumerate().rev() {
            let mut name = self.target(key, i);
            let c = CREDENTIALW { Type: CRED_TYPE_GENERIC, TargetName: windows::core::PWSTR(name.as_mut_ptr()), CredentialBlobSize: b.len() as u32, CredentialBlob: b.as_mut_ptr(), Persist: CRED_PERSIST_LOCAL_MACHINE, ..Default::default() };
            // SAFETY: everything the structure points to lives through the call.
            unsafe { CredWriteW(&c, 0) }.map_err(|e| Error::Secret(e.message()))?;
        }
        // Left over from a longer one.
        let mut i = all.len();
        while self.remove(key, i)? { i += 1 }
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<()> {
        let mut i = 0;
        while self.remove(key, i)? { i += 1 }
        Ok(())
    }
}

/// The key that encrypts the database, created on first use. A key that is
/// missing while a database exists is an error, not a reason to make a new one.
pub fn database_key(secrets: &dyn SecretStore, database_exists: bool) -> Result<[u8; 32]> {
    const NAME: &str = "database-key";
    if let Some(hex) = secrets.get(NAME)? {
        let bytes: Vec<u8> = (0..hex.len() / 2).filter_map(|i| u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()).collect();
        return bytes.try_into().map_err(|_| Error::Secret(t!("the database key is damaged").into()));
    }
    if database_exists {
        return Err(Error::Secret(t!("the key for the existing mail database is missing from {}", if cfg!(windows) { "Windows Credential Manager" } else { t!("the keychain") })));
    }
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).map_err(|e| Error::Secret(e.to_string()))?;
    secrets.set(NAME, &key.iter().map(|b| format!("{b:02x}")).collect::<String>())?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_secrets_come_in_parts() {
        for n in [0, 1, parts::MOST, parts::MOST + 1, 9000] {
            let v = "k".repeat(n);
            let p = parts::split(&v);
            assert!(p.iter().all(|b| b.len() <= 2560));
            let (count, len, start) = parts::first(&p[0]).unwrap();
            let all = [start.to_vec(), p[1..].concat()].concat();
            assert_eq!((count, len, all), (p.len(), n, v.into_bytes()));
        }
        for bad in [&b""[..], b"hello", b"0 5\n", b"x 5\nabc", b"999 5\n"] { assert!(parts::first(bad).is_none()) }
    }
    /// The real store of this system, under a name of its own. Only where a test machine asks for it.
    #[test]
    fn the_system_keeps_secrets() {
        if std::env::var_os("UGOT_TEST_SECRETS").is_none() { return }
        let s = KeychainSecrets::new(format!("Ugot test {}", std::process::id()));
        assert_eq!(s.get("a").unwrap(), None);
        for v in ["first", &"é".repeat(4000), "", "short"] { s.set("a", v).unwrap(); s.set("b", "other").unwrap(); assert_eq!(s.get("a").unwrap().as_deref(), Some(v)); }
        s.delete("a").unwrap();
        s.delete("a").unwrap();
        assert_eq!((s.get("a").unwrap(), s.get("b").unwrap().as_deref()), (None, Some("other")));
        s.delete("b").unwrap();
    }
}
