use std::fmt;

use objc2_foundation::NSError;
use serde::Serialize;

/// SCStreamError codes (see `SCError.h`).
pub mod codes {
    pub const USER_DECLINED: isize = -3801;
    pub const MISSING_ENTITLEMENTS: isize = -3803;
    pub const NO_CAPTURE_SOURCE: isize = -3815;
    pub const USER_STOPPED: isize = -3817;
    pub const FAILED_TO_START_AUDIO: isize = -3818;
    pub const FAILED_TO_START_MICROPHONE: isize = -3820;
    pub const SYSTEM_STOPPED: isize = -3821;
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureError {
    /// SCStreamError code when the error came from ScreenCaptureKit.
    pub code: Option<isize>,
    pub message: String,
}

impl CaptureError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { code: None, message: message.into() }
    }

    pub fn is_user_stopped(&self) -> bool {
        self.code == Some(codes::USER_STOPPED)
    }

    pub fn is_permission_denied(&self) -> bool {
        matches!(self.code, Some(codes::USER_DECLINED | codes::MISSING_ENTITLEMENTS))
    }

    pub(crate) fn from_ns(error: &NSError) -> Self {
        let domain = error.domain().to_string();
        let code = error.code();
        let message = if domain == "com.apple.ScreenCaptureKit.SCStreamErrorDomain" {
            match code {
                codes::USER_DECLINED => {
                    "Screen Recording permission was denied. Allow Recordify in System Settings › Privacy & Security."
                        .to_owned()
                }
                codes::MISSING_ENTITLEMENTS => {
                    "Recordify isn't allowed to record the screen. Check Screen Recording in System Settings.".to_owned()
                }
                codes::NO_CAPTURE_SOURCE => "The selected display or window isn't available.".to_owned(),
                codes::SYSTEM_STOPPED => "macOS stopped the capture.".to_owned(),
                codes::FAILED_TO_START_AUDIO => "System audio capture couldn't start.".to_owned(),
                codes::FAILED_TO_START_MICROPHONE => "Microphone capture couldn't start.".to_owned(),
                _ => error.localizedDescription().to_string(),
            }
        } else {
            error.localizedDescription().to_string()
        };
        Self { code: (domain.ends_with("SCStreamErrorDomain")).then_some(code), message }
    }

    pub(crate) fn from_ptr(error: *mut NSError, fallback: &str) -> Self {
        match unsafe { error.as_ref() } {
            Some(e) => Self::from_ns(e),
            None => Self::new(fallback),
        }
    }
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CaptureError {}
