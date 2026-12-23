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

/// The macOS/iOS Keychain.
pub struct KeychainSecrets { service: String }
impl KeychainSecrets {
    pub fn new(service: impl Into<String>) -> Self { Self { service: service.into() } }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
impl SecretStore for KeychainSecrets {
    fn get(&self, key: &str) -> Result<Option<String>> {
        match security_framework::passwords::get_generic_password(&self.service, key) {
            Ok(b) => String::from_utf8(b).map(Some).map_err(|_| Error::Secret("not text".into())),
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

/// The key that encrypts the database, created on first use. A key that is
/// missing while a database exists is an error, not a reason to make a new one.
pub fn database_key(secrets: &dyn SecretStore, database_exists: bool) -> Result<[u8; 32]> {
    const NAME: &str = "database-key";
    if let Some(hex) = secrets.get(NAME)? {
        let bytes: Vec<u8> = (0..hex.len() / 2).filter_map(|i| u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()).collect();
        return bytes.try_into().map_err(|_| Error::Secret("the database key is damaged".into()));
    }
    if database_exists {
        return Err(Error::Secret("the key for the existing mail database is missing from the keychain".into()));
    }
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).map_err(|e| Error::Secret(e.to_string()))?;
    secrets.set(NAME, &key.iter().map(|b| format!("{b:02x}")).collect::<String>())?;
    Ok(key)
}
