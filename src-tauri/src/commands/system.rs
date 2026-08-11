//! Settings, permissions, and OS-integration commands.

use serde::Serialize;
use tauri::State;

use buddy::plugins::ollama::ENDPOINT_KEY;
use buddy::secrets::{self as secrets_mod};
use buddy::services::App;
use buddy::settings::{self, RunningApp, Settings};

#[tauri::command]
pub fn get_settings(state: State<'_, App>) -> Settings {
    state.settings.get()
}

#[tauri::command]
pub fn save_settings(state: State<'_, App>, new_settings: Settings) -> Result<(), String> {
    // API key fields are skip_serializing on Settings — they're accepted here for backwards
    // compatibility so the frontend can still send them, but we intercept and route to keychain.
    let mut s = new_settings;
    let store = secrets_mod::active_store();
    let pairs = [
        (&mut s.anthropic_api_key, "anthropic_api_key"),
        (&mut s.google_gemini_api_key, "google_gemini_api_key"),
        (&mut s.openai_api_key, "openai_api_key"),
    ];
    for (field, keychain_key) in pairs {
        if let Some(key) = field.take() {
            let result = if key.is_empty() {
                store.delete(keychain_key)
            } else {
                store.set(keychain_key, &key)
            };
            if let Err(e) = result {
                log::warn!("Failed to update keychain for {keychain_key}: {e}");
            }
        }
    }
    // `allow_preview` takes effect at the next recording start (the preview
    // engine is loaded on demand from the current setting), so nothing needs to
    // load/unload here.
    state.settings.set(s)?;
    Ok(())
}

#[derive(Serialize)]
pub struct ApiKeyStatus {
    pub anthropic: bool,
    pub gemini: bool,
    pub openai: bool,
}

#[tauri::command]
pub fn get_api_key_status() -> ApiKeyStatus {
    ApiKeyStatus {
        anthropic: secrets_mod::is_set("anthropic_api_key"),
        gemini: secrets_mod::is_set("google_gemini_api_key"),
        openai: secrets_mod::is_set("openai_api_key"),
    }
}

#[tauri::command]
pub fn set_api_key(provider: String, key: Option<String>) -> Result<(), String> {
    let keychain_key = match provider.as_str() {
        "anthropic" => "anthropic_api_key",
        "gemini" => "google_gemini_api_key",
        "openai" => "openai_api_key",
        _ => return Err(format!("Unknown provider: {provider}")),
    };
    let store = secrets_mod::active_store();
    let result = match key.as_deref() {
        Some(k) if !k.is_empty() => store.set(keychain_key, k),
        _ => store.delete(keychain_key),
    };
    result.map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_running_apps() -> Vec<RunningApp> {
    settings::list_running_apps()
}

#[derive(Serialize)]
pub struct PermissionStatus {
    pub microphone: bool,
    pub screen_recording: bool,
}

#[tauri::command]
pub fn check_permissions() -> PermissionStatus {
    #[cfg(target_os = "macos")]
    {
        use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};

        #[link(name = "CoreGraphics", kind = "framework")]
        extern "C" {
            fn CGPreflightScreenCaptureAccess() -> bool;
        }

        let mic_granted = unsafe {
            // AVMediaTypeAudio is a static Option<&AVMediaType>; it is always Some on macOS.
            let media_type = AVMediaTypeAudio.expect("AVMediaTypeAudio is always present");
            AVCaptureDevice::authorizationStatusForMediaType(media_type)
                == AVAuthorizationStatus::Authorized
        };
        let screen_granted = unsafe { CGPreflightScreenCaptureAccess() };

        PermissionStatus { microphone: mic_granted, screen_recording: screen_granted }
    }
    #[cfg(not(target_os = "macos"))]
    {
        PermissionStatus { microphone: false, screen_recording: false }
    }
}

#[tauri::command]
pub fn get_ollama_endpoint() -> Option<String> {
    std::env::var("OLLAMA_HOST")
        .ok()
        .or_else(|| secrets_mod::active_store().get(ENDPOINT_KEY).ok().flatten())
}

#[tauri::command]
pub fn set_ollama_endpoint(endpoint: Option<String>) -> Result<(), String> {
    let store = secrets_mod::active_store();
    let result = match endpoint.as_deref() {
        Some(e) if !e.is_empty() => store.set(ENDPOINT_KEY, e),
        _ => store.delete(ENDPOINT_KEY),
    };
    result.map_err(|e| e.to_string())
}

const MIGRATABLE_KEYS: &[&str] =
    &["anthropic_api_key", "google_gemini_api_key", "openai_api_key", "ollama_endpoint"];

#[tauri::command]
pub fn toggle_keychain_storage(state: State<'_, App>, enable: bool) -> Result<(), String> {
    let mut current = state.settings.get();
    if current.use_keychain == enable {
        return Ok(());
    }
    secrets_mod::migrate(!enable, MIGRATABLE_KEYS).map_err(|e| e.to_string())?;
    current.use_keychain = enable;
    state.settings.set(current)
}

/// Whether the native Apple transcription engine is usable on this host
/// (macOS 26 / Tahoe or later). The frontend hides the Apple engine option when
/// this is false, so an unsupported host never selects it.
#[tauri::command]
pub fn apple_transcription_available() -> bool {
    buddy::platform::macos_at_least(26)
}

#[tauri::command]
pub fn open_system_settings(section: &str) {
    let url = match section {
        "microphone" => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
        }
        "screen-recording" => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
        }
        _ => "x-apple.systempreferences:",
    };
    let _ = std::process::Command::new("open").arg(url).spawn();
}
