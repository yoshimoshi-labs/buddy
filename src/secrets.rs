use anyhow::Context;

#[cfg(not(debug_assertions))]
const SERVICE: &str = "buddy";

pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> anyhow::Result<Option<String>>;
    fn set(&self, key: &str, value: &str) -> anyhow::Result<()>;
    fn delete(&self, key: &str) -> anyhow::Result<()>;
}

/// OS keychain-backed secret store (macOS Keychain, etc.).
pub struct KeyringStore;

impl SecretStore for KeyringStore {
    fn get(&self, key: &str) -> anyhow::Result<Option<String>> {
        #[cfg(debug_assertions)]
        return DevFileStore.get(key);
        #[cfg(not(debug_assertions))]
        {
            let entry = keyring::Entry::new(SERVICE, key)
                .context("keyring entry creation failed")?;
            match entry.get_password() {
                Ok(v) => Ok(Some(v)),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(e) => Err(anyhow::anyhow!("keyring read error for {key}: {e}")),
            }
        }
    }

    fn set(&self, key: &str, value: &str) -> anyhow::Result<()> {
        #[cfg(debug_assertions)]
        return DevFileStore.set(key, value);
        #[cfg(not(debug_assertions))]
        {
            let entry = keyring::Entry::new(SERVICE, key)
                .context("keyring entry creation failed")?;
            entry.set_password(value).context("keyring write failed")
        }
    }

    fn delete(&self, key: &str) -> anyhow::Result<()> {
        #[cfg(debug_assertions)]
        return DevFileStore.delete(key);
        #[cfg(not(debug_assertions))]
        {
            let entry = keyring::Entry::new(SERVICE, key)
                .context("keyring entry creation failed")?;
            match entry.delete_password() {
                Ok(()) => Ok(()),
                Err(keyring::Error::NoEntry) => Ok(()),
                Err(e) => Err(anyhow::anyhow!("keyring delete error for {key}: {e}")),
            }
        }
    }
}

/// Plain JSON file store used in debug builds to avoid macOS Keychain prompts
/// (unsigned dev binaries get a new identity on every rebuild, triggering a popup
/// for every keychain access). Reads/writes ~/.config/buddy/dev-secrets.json.
#[cfg(debug_assertions)]
struct DevFileStore;

#[cfg(debug_assertions)]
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

#[cfg(debug_assertions)]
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

/// Resolves a secret: env var → OS keychain → error.
pub fn resolve_key(env_var: &str, keychain_key: &str) -> anyhow::Result<String> {
    if let Ok(v) = std::env::var(env_var) {
        return Ok(v);
    }
    KeyringStore
        .get(keychain_key)?
        .ok_or_else(|| anyhow::anyhow!("{env_var} not set and not found in keychain"))
}

/// Whether a key is present in the keychain (ignores env vars).
pub fn is_set(keychain_key: &str) -> bool {
    KeyringStore.get(keychain_key).ok().flatten().is_some()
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
