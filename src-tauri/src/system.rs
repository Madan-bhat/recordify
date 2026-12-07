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

/// Local time as `yyyy-mm-dd at HH.MM.SS`.
pub fn local_timestamp() -> String {
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    #[cfg(windows)]
    unsafe {
        libc::localtime_s(&mut tm, &now);
    }
    #[cfg(not(windows))]
    unsafe {
        libc::localtime_r(&now, &mut tm);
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
