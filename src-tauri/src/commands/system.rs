//! Settings, permissions, and OS-integration commands.

use serde::Serialize;
use tauri::State;

use buddy::services::App;
use buddy::settings::{self, RunningApp, Settings};

#[tauri::command]
pub fn get_settings(state: State<'_, App>) -> Settings {
    state.settings.get()
}

#[tauri::command]
pub fn save_settings(state: State<'_, App>, new_settings: Settings) -> Result<(), String> {
    state.settings.set(new_settings)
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
