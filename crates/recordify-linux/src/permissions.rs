pub use recordify_core::PermissionState;

/// On Linux, screen access is granted through the portal when capture starts.
pub fn screen_recording() -> PermissionState {
    PermissionState::NotDetermined
}

pub fn request_screen_recording() -> bool {
    // The portal dialog appears on the first Start Capture.
    true
}

pub fn microphone() -> PermissionState {
    PermissionState::NotDetermined
}

pub fn request_microphone() -> bool {
    true
}
