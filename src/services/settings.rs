//! Thin settings service: an in-memory `Settings` behind a mutex, persisted on
//! every change. Other services hold an `Arc<SettingsService>` and read/update
//! through it rather than passing `Settings` around by value.

use std::sync::Mutex;

use crate::settings::{self, Settings};

pub struct SettingsService {
    inner: Mutex<Settings>,
}

impl Default for SettingsService {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsService {
    pub fn new() -> Self {
        Self { inner: Mutex::new(settings::load()) }
    }

    /// A snapshot clone of the current settings.
    pub fn get(&self) -> Settings {
        self.inner.lock().unwrap().clone()
    }

    /// Replace the whole settings object and persist it.
    pub fn set(&self, new: Settings) -> Result<(), String> {
        settings::save(&new).map_err(|e| e.to_string())?;
        *self.inner.lock().unwrap() = new;
        Ok(())
    }

    /// Mutate the settings in place, persist, and return the closure's result.
    pub fn update<R>(&self, f: impl FnOnce(&mut Settings) -> R) -> Result<R, String> {
        let mut guard = self.inner.lock().unwrap();
        let out = f(&mut guard);
        settings::save(&guard).map_err(|e| e.to_string())?;
        Ok(out)
    }
}
