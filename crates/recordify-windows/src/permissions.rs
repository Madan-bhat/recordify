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
    // We don't query the privacy store; treat as not determined until a capture attempt.
    PermissionState::NotDetermined
}

#[cfg(not(windows))]
pub fn microphone() -> PermissionState {
    PermissionState::Denied
}

#[cfg(windows)]
pub fn request_microphone() -> bool {
    // Opening a WASAPI capture client triggers the Windows microphone privacy prompt.
    crate::probe_microphone()
}

#[cfg(not(windows))]
pub fn request_microphone() -> bool {
    false
}
