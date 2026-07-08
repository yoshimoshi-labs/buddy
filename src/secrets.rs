use anyhow::Context;

#[cfg(not(debug_assertions))]
const SERVICE: &str = "buddy";

pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> anyhow::Result<Option<String>>;
    fn set(&self, key: &str, value: &str) -> anyhow::Result<()>;
    fn delete(&self, key: &str) -> anyhow::Result<()>;
}

/// OS keychain-backed secret store (macOS Keychain, etc.).
///
/// All secrets are stored as a single JSON blob under one keychain entry so macOS
/// only prompts once ("Always Allow") rather than once per key.
#[cfg(not(debug_assertions))]
struct KeychainBackend;

#[cfg(not(debug_assertions))]
const ACCOUNT: &str = "secrets";

#[cfg(not(debug_assertions))]
type SecretMap = std::collections::HashMap<String, String>;

#[cfg(not(debug_assertions))]
impl KeychainBackend {
    fn entry() -> anyhow::Result<keyring::Entry> {
        keyring::Entry::new(SERVICE, ACCOUNT).context("keyring entry creation failed")
    }

    fn load() -> anyhow::Result<SecretMap> {
        let entry = Self::entry()?;
        match entry.get_password() {
            Ok(json) => serde_json::from_str(&json).context("keyring blob parse failed"),
            Err(keyring::Error::NoEntry) => Ok(SecretMap::new()),
            Err(e) => Err(anyhow::anyhow!("keyring read error: {e}")),
        }
    }

    fn save(map: &SecretMap) -> anyhow::Result<()> {
        let json = serde_json::to_string(map).context("keyring blob serialize failed")?;
        Self::entry()?.set_password(&json).context("keyring write failed")
    }
}

#[cfg(not(debug_assertions))]
impl SecretStore for KeychainBackend {
    fn get(&self, key: &str) -> anyhow::Result<Option<String>> {
        Ok(Self::load()?.remove(key))
    }

    fn set(&self, key: &str, value: &str) -> anyhow::Result<()> {
        let mut map = Self::load()?;
        map.insert(key.to_string(), value.to_string());
        Self::save(&map)
    }

    fn delete(&self, key: &str) -> anyhow::Result<()> {
        let mut map = Self::load()?;
        map.remove(key);
        if map.is_empty() {
            match Self::entry()?.delete_password() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(e) => Err(anyhow::anyhow!("keyring delete error: {e}")),
            }
        } else {
            Self::save(&map)
        }
    }
}

/// Plain JSON file store. In debug builds this is always used to avoid macOS Keychain prompts
/// (unsigned dev binaries get a new identity on every rebuild). In release builds it is used
/// when the user has opted out of keychain storage via `use_keychain = false` in settings.
/// Reads/writes ~/.config/buddy/dev-secrets.json.
struct DevFileStore;

impl DevFileStore {
    fn path() -> std::path::PathBuf {
        let base = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
        std::path::PathBuf::from(base).join(".config").join("buddy").join("dev-secrets.json")
    }

    fn load() -> std::collections::HashMap<String, String> {
        let path = Self::path();
        let Ok(data) = std::fs::read_to_string(&path) else { return Default::default() };
        serde_json::from_str(&data).unwrap_or_default()
    }

    fn save(map: &std::collections::HashMap<String, String>) -> anyhow::Result<()> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).context("create dev-secrets dir")?;
        }
        let data = serde_json::to_string_pretty(map).context("serialize dev-secrets")?;
        std::fs::write(&path, data).context("write dev-secrets")?;
        Ok(())
    }
}

impl SecretStore for DevFileStore {
    fn get(&self, key: &str) -> anyhow::Result<Option<String>> {
        Ok(Self::load().get(key).cloned())
    }

    fn set(&self, key: &str, value: &str) -> anyhow::Result<()> {
        let mut map = Self::load();
        map.insert(key.to_string(), value.to_string());
        Self::save(&map)
    }

    fn delete(&self, key: &str) -> anyhow::Result<()> {
        let mut map = Self::load();
        map.remove(key);
        Self::save(&map)
    }
}

/// Returns the active secret store based on the current `use_keychain` setting.
/// In debug builds always returns `DevFileStore`. Never caches — reflects current disk state.
pub fn active_store() -> Box<dyn SecretStore + Send + Sync> {
    #[cfg(not(debug_assertions))]
    if crate::settings::load_use_keychain() {
        return Box::new(KeychainBackend);
    }
    Box::new(DevFileStore)
}

/// Migrates all secrets between the keychain and the plain-file store.
///
/// `from_keychain: true`  — reads the keychain blob, writes each entry to the file store,
///                          then deletes the keychain entry.
/// `from_keychain: false` — reads each key in `keys` from the file store, writes them as
///                          a single keychain blob, then removes them from the file store.
///
/// Missing keys in the source store are silently skipped (idempotent).
pub fn migrate(from_keychain: bool, keys: &[&str]) -> anyhow::Result<()> {
    #[cfg(not(debug_assertions))]
    {
        if from_keychain {
            let map = KeychainBackend::load()?;
            for (k, v) in &map {
                DevFileStore.set(k, v)?;
            }
            match KeychainBackend::entry()?.delete_password() {
                Ok(()) | Err(keyring::Error::NoEntry) => {}
                Err(e) => return Err(anyhow::anyhow!("keychain delete error: {e}")),
            }
        } else {
            let mut map = std::collections::HashMap::new();
            for &k in keys {
                if let Some(v) = DevFileStore.get(k)? {
                    map.insert(k.to_string(), v);
                }
            }
            KeychainBackend::save(&map)?;
            for &k in keys {
                DevFileStore.delete(k)?;
            }
        }
    }
    // In debug builds there is no keychain — migration is a no-op.
    let _ = (from_keychain, keys);
    Ok(())
}

/// Resolves a secret: env var → active store → error.
pub fn resolve_key(env_var: &str, store_key: &str) -> anyhow::Result<String> {
    if let Ok(v) = std::env::var(env_var) {
        return Ok(v);
    }
    active_store()
        .get(store_key)?
        .ok_or_else(|| anyhow::anyhow!("{env_var} not set and not found in secret store"))
}

/// Whether a key is present in the active store (ignores env vars).
pub fn is_set(store_key: &str) -> bool {
    active_store().get(store_key).ok().flatten().is_some()
}

/// In-memory store for use in tests.
#[cfg(test)]
pub struct MemoryStore(std::sync::Mutex<std::collections::HashMap<String, String>>);

#[cfg(test)]
impl MemoryStore {
    pub fn new() -> Self {
        Self(std::sync::Mutex::new(Default::default()))
    }
}

#[cfg(test)]
impl SecretStore for MemoryStore {
    fn get(&self, key: &str) -> anyhow::Result<Option<String>> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }

    fn set(&self, key: &str, value: &str) -> anyhow::Result<()> {
        self.0.lock().unwrap().insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn delete(&self, key: &str) -> anyhow::Result<()> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_round_trip() {
        let store = MemoryStore::new();
        assert!(store.get("k").unwrap().is_none());
        store.set("k", "v").unwrap();
        assert_eq!(store.get("k").unwrap().as_deref(), Some("v"));
        store.delete("k").unwrap();
        assert!(store.get("k").unwrap().is_none());
    }

    #[test]
    fn memory_store_delete_missing_is_ok() {
        let store = MemoryStore::new();
        store.delete("nonexistent").unwrap();
    }
}
