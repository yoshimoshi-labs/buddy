//! Tiny host-OS probes. Kept out of the engine/service code so the only place
//! that reasons about "is this host new enough for the Apple engine?" is here.

/// The macOS major version (e.g. `26` on Tahoe), or `None` off macOS / on parse
/// failure. Read from `sw_vers -productVersion`, which is stable across releases.
pub fn macos_major_version() -> Option<u32> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let out = std::process::Command::new("sw_vers")
        .arg("-productVersion")
        .output()
        .ok()?;
    let version = String::from_utf8_lossy(&out.stdout);
    version.trim().split('.').next()?.parse().ok()
}

/// Whether the host is at least macOS `major`. Used to gate the Apple
/// transcription engine (requires macOS 26 / Tahoe for `SpeechAnalyzer`).
pub fn macos_at_least(major: u32) -> bool {
    macos_major_version().map(|v| v >= major).unwrap_or(false)
}
