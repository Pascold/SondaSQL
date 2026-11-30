//! Saved passwords. They live in the system password store (Windows
//! Credential Manager, macOS Keychain, Secret Service on Linux) under the
//! service name `SondaSQL` and never in a file.

/// Where passwords are kept. The calls may block (the system can ask the
/// user to unlock the store), so they run on the worker, not in the UI.
pub trait SecretStore: Send + Sync {
    /// The saved password of a session, `None` if there is none.
    fn get(&self, session_id: &str) -> Result<Option<String>, String>;
    fn set(&self, session_id: &str, password: &str) -> Result<(), String>;
    /// Removes the saved password; succeeds if there was none.
    fn delete(&self, session_id: &str) -> Result<(), String>;
}

/// The system password store.
#[derive(Debug, Default)]
pub struct KeyringStore;

impl KeyringStore {
    fn entry(session_id: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(crate::APP_NAME, &account(session_id)).map_err(|e| e.to_string())
    }
}

/// Account name of a session's password in the store.
fn account(session_id: &str) -> String {
    format!("session-{session_id}")
}

impl SecretStore for KeyringStore {
    fn get(&self, session_id: &str) -> Result<Option<String>, String> {
        match Self::entry(session_id)?.get_password() {
            Ok(password) => Ok(Some(password)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&self, session_id: &str, password: &str) -> Result<(), String> {
        Self::entry(session_id)?
            .set_password(password)
            .map_err(|e| e.to_string())
    }

    fn delete(&self, session_id: &str) -> Result<(), String> {
        match Self::entry(session_id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Keeps passwords in memory only; for tests.
#[cfg(test)]
#[derive(Debug, Default)]
pub struct MemoryStore(std::sync::Mutex<std::collections::HashMap<String, String>>);

#[cfg(test)]
impl SecretStore for MemoryStore {
    fn get(&self, session_id: &str) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().get(session_id).cloned())
    }

    fn set(&self, session_id: &str, password: &str) -> Result<(), String> {
        self.0
            .lock()
            .unwrap()
            .insert(session_id.to_owned(), password.to_owned());
        Ok(())
    }

    fn delete(&self, session_id: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(session_id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_names() {
        assert_eq!(account("0a1b2c"), "session-0a1b2c");
    }

    #[test]
    fn memory_store() {
        let store = MemoryStore::default();
        assert_eq!(store.get("a").unwrap(), None);
        store.set("a", "pw").unwrap();
        assert_eq!(store.get("a").unwrap().as_deref(), Some("pw"));
        store.delete("a").unwrap();
        store.delete("a").unwrap();
        assert_eq!(store.get("a").unwrap(), None);
    }

    /// Writes, reads and removes a real entry in the system password store.
    #[test]
    #[ignore = "uses the system password store"]
    fn keyring_round_trip() {
        let store = KeyringStore;
        let id = "test-round-trip";
        store.set(id, "zażółć-123").unwrap();
        assert_eq!(store.get(id).unwrap().as_deref(), Some("zażółć-123"));
        store.delete(id).unwrap();
        assert_eq!(store.get(id).unwrap(), None);
        store.delete(id).unwrap();
    }
}
