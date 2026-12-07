pub use recordify_core::PermissionState;

/// Windows 10 1903+ allows Graphics Capture without a TCC-style gate. Mic still needs consent.
pub fn screen_recording() -> PermissionState {
    PermissionState::Granted
}

pub fn request_screen_recording() -> bool {
    true
}

#[cfg(windows)]
pub fn microphone() -> PermissionState {
    // Best-effort: treat as not determined until a capture attempt; Windows prompts on first WASAPI open.
    PermissionState::NotDetermined
}

#[cfg(not(windows))]
pub fn microphone() -> PermissionState {
    PermissionState::Denied
}

#[cfg(windows)]
pub fn request_microphone() -> bool {
    // Opening a capture client triggers the system prompt; we report success optimistically.
    true
}

#[cfg(not(windows))]
pub fn request_microphone() -> bool {
    false
}
