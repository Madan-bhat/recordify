use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionState {
    Granted,
    Denied,
    NotDetermined,
}

/// Screen Recording access as macOS currently reports it. A grant made while the app is running
/// only takes effect after relaunching, so `Denied` may persist until then.
pub fn screen_recording() -> PermissionState {
    if objc2_core_graphics::CGPreflightScreenCaptureAccess() {
        PermissionState::Granted
    } else {
        PermissionState::Denied
    }
}

/// Shows the system prompt the first time; afterwards macOS only lists the app in System Settings.
pub fn request_screen_recording() -> bool {
    objc2_core_graphics::CGRequestScreenCaptureAccess()
}

pub fn microphone() -> PermissionState {
    let Some(audio) = (unsafe { AVMediaTypeAudio }) else { return PermissionState::Denied };
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(audio) } {
        AVAuthorizationStatus::Authorized => PermissionState::Granted,
        AVAuthorizationStatus::NotDetermined => PermissionState::NotDetermined,
        _ => PermissionState::Denied,
    }
}

/// Prompts for microphone access and blocks until the user answers.
pub fn request_microphone() -> bool {
    let Some(audio) = (unsafe { AVMediaTypeAudio }) else { return false };
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let handler = block2::RcBlock::new(move |granted: objc2::runtime::Bool| {
        let _ = tx.send(granted.as_bool());
    });
    unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(audio, &handler) };
    rx.recv().unwrap_or(false)
}
