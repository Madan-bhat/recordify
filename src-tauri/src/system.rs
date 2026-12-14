#[cfg(target_os = "macos")]
mod macos {
    use std::ptr::NonNull;
    use std::sync::Arc;

    use block2::RcBlock;
    use objc2_app_kit::{NSBeep, NSSound, NSWorkspace, NSWorkspaceDidWakeNotification, NSWorkspaceWillSleepNotification};
    use objc2_foundation::{NSDistributedNotificationCenter, NSNotification, NSNotificationCenter, NSString};
    use tauri::AppHandle;

    use crate::controller::Controller;

    pub fn beep(app: &AppHandle) {
        let _ = app.run_on_main_thread(|| NSBeep());
    }

    pub fn play_sound(app: &AppHandle, name: &'static str) {
        let _ = app.run_on_main_thread(move || {
            if let Some(sound) = NSSound::soundNamed(&NSString::from_str(name)) {
                sound.play();
            }
        });
    }

    fn observe(center: &NSNotificationCenter, name: &NSString, action: impl Fn() + Send + Clone + 'static) {
        let block = RcBlock::new(move |_: NonNull<NSNotification>| {
            let action = action.clone();
            std::thread::spawn(action);
        });
        std::mem::forget(unsafe { center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block) });
    }

    pub fn observe_sleep_and_lock(controller: &Arc<Controller>) {
        let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
        let distributed = NSDistributedNotificationCenter::defaultCenter();
        let (c1, c2, c3, c4) = (controller.clone(), controller.clone(), controller.clone(), controller.clone());
        unsafe {
            observe(&workspace, NSWorkspaceWillSleepNotification, move || c1.pause("Paused while the Mac sleeps."));
            observe(&workspace, NSWorkspaceDidWakeNotification, move || c2.resume());
        }
        observe(&distributed, &NSString::from_str("com.apple.screenIsLocked"), move || {
            c3.pause("Paused while the screen is locked.")
        });
        observe(&distributed, &NSString::from_str("com.apple.screenIsUnlocked"), move || c4.resume());
    }
}

#[cfg(target_os = "macos")]
pub use macos::{beep, observe_sleep_and_lock, play_sound};

#[cfg(not(target_os = "macos"))]
use tauri::AppHandle;

#[cfg(not(target_os = "macos"))]
pub fn beep(_app: &AppHandle) {}

#[cfg(not(target_os = "macos"))]
pub fn play_sound(_app: &AppHandle, _name: &'static str) {}

#[cfg(target_os = "windows")]
pub fn observe_sleep_and_lock(controller: &std::sync::Arc<crate::controller::Controller>) {
    let _ = controller;
}

#[cfg(target_os = "linux")]
pub fn observe_sleep_and_lock(controller: &std::sync::Arc<crate::controller::Controller>) {
    let _ = controller;
}

const PRIVACY_KEYWORDS: &[&str] = &[
    "bank",
    "chase",
    "wellsfargo",
    "paypal",
    "venmo",
    "password",
    "1password",
    "bitwarden",
    "lastpass",
    "keeper",
    "signin",
    "sign in",
    "log in",
    "login",
    "account.google",
    "accounts.google",
    "id.me",
    "okta",
    "auth0",
    "banking",
    "wallet",
];

fn is_sensitive_focus(title: &str, bundle_or_exe: &str) -> bool {
    let hay = format!("{title} {bundle_or_exe}").to_ascii_lowercase();
    PRIVACY_KEYWORDS.iter().any(|k| hay.contains(k))
}

/// Poll the focused app and pause capture when privacy mode matches sensitive windows.
pub fn observe_privacy_focus(controller: &std::sync::Arc<crate::controller::Controller>) {
    let controller = controller.clone();
    std::thread::Builder::new()
        .name("recordify-privacy".into())
        .spawn(move || {
            let mut paused_for_privacy = false;
            loop {
                std::thread::sleep(std::time::Duration::from_millis(900));
                if !controller.config().privacy_mode {
                    if paused_for_privacy {
                        paused_for_privacy = false;
                        controller.resume();
                    }
                    continue;
                }
                let (title, identity) = foreground_app();
                let sensitive = is_sensitive_focus(&title, &identity);
                if sensitive && !paused_for_privacy {
                    paused_for_privacy = true;
                    controller.pause("Privacy mode — sensitive window focused.");
                } else if !sensitive && paused_for_privacy {
                    paused_for_privacy = false;
                    controller.resume();
                }
            }
        })
        .ok();
}

fn foreground_app() -> (String, String) {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::NSWorkspace;
        let workspace = NSWorkspace::sharedWorkspace();
        let Some(app) = workspace.frontmostApplication() else {
            return (String::new(), String::new());
        };
        let title = app.localizedName().map(|s| s.to_string()).unwrap_or_default();
        let bundle = app.bundleIdentifier().map(|s| s.to_string()).unwrap_or_default();
        return (title, bundle);
    }
    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        #[link(name = "user32")]
        extern "system" {
            fn GetForegroundWindow() -> isize;
            fn GetWindowTextW(hwnd: isize, lp_string: *mut u16, n_max_count: i32) -> i32;
        }
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd == 0 {
            return (String::new(), String::new());
        }
        let mut buf = [0u16; 512];
        let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        let title = if len > 0 {
            OsString::from_wide(&buf[..len as usize])
                .to_string_lossy()
                .into_owned()
        } else {
            String::new()
        };
        return (title, String::new());
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        (String::new(), String::new())
    }
}

/// Local time as `yyyy-mm-dd at HH.MM.SS`.
pub fn local_timestamp() -> String {
    #[cfg(not(windows))]
    {
        let now = unsafe { libc::time(std::ptr::null_mut()) };
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        unsafe { libc::localtime_r(&now, &mut tm) };
        return format!(
            "{:04}-{:02}-{:02} at {:02}.{:02}.{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        );
    }
    #[cfg(windows)]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        // Format via Windows localtime without pulling Unix-only libc symbols.
        let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        extern "C" {
            fn _localtime64_s(tm: *mut LibcTm, time: *const i64) -> i32;
        }
        #[repr(C)]
        struct LibcTm {
            tm_sec: i32,
            tm_min: i32,
            tm_hour: i32,
            tm_mday: i32,
            tm_mon: i32,
            tm_year: i32,
            tm_wday: i32,
            tm_yday: i32,
            tm_isdst: i32,
        }
        let mut tm = LibcTm {
            tm_sec: 0,
            tm_min: 0,
            tm_hour: 0,
            tm_mday: 1,
            tm_mon: 0,
            tm_year: 70,
            tm_wday: 0,
            tm_yday: 0,
            tm_isdst: 0,
        };
        unsafe {
            let _ = _localtime64_s(&mut tm, &secs);
        }
        format!(
            "{:04}-{:02}-{:02} at {:02}.{:02}.{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}
