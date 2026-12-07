use objc2_foundation::NSError;
use recordify_core::{codes, CaptureError};

/// Map an NSError from ScreenCaptureKit into a shared CaptureError.
pub(crate) fn from_ns(error: &NSError) -> CaptureError {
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
    CaptureError {
        code: (domain.ends_with("SCStreamErrorDomain")).then_some(code),
        message,
    }
}

pub(crate) fn from_ptr(error: *mut NSError, fallback: &str) -> CaptureError {
    match unsafe { error.as_ref() } {
        Some(e) => from_ns(e),
        None => CaptureError::new(fallback),
    }
}
