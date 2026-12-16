#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod clip_meta;
mod clips;
mod commands;
mod config;
mod controller;
mod hotkey_capture;
#[cfg(windows)]
mod hotkey_win;
mod logging;
mod share;
mod system;
mod tray;
mod youtube;

use std::sync::Arc;

use tauri::{AppHandle, Manager, RunEvent, WindowEvent};

#[cfg(target_os = "macos")]
use tauri::ActivationPolicy;

use crate::clips::DurationCache;
use crate::controller::Controller;

/// Human-readable form of a shortcut string like `Alt+Shift+S` (⌥⇧S).
pub fn hotkey_label(hotkey: &str) -> String {
    hotkey
        .split('+')
        .map(|part| match part.to_ascii_lowercase().as_str() {
            "cmd" | "command" | "super" | "commandorcontrol" | "cmdorctrl" => "⌘".to_owned(),
            "ctrl" | "control" => "⌃".to_owned(),
            "alt" | "option" => "⌥".to_owned(),
            "shift" => "⇧".to_owned(),
            _ => part.trim_start_matches("Key").trim_start_matches("Digit").to_owned(),
        })
        .collect()
}

/// Shows the window (and the Dock icon on macOS).
pub fn show_main_window(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(ActivationPolicy::Regular);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

pub fn hide_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(ActivationPolicy::Accessory);
}

#[cfg(windows)]
fn show_windows_startup_error(err: &impl std::fmt::Display) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(
            hwnd: *mut core::ffi::c_void,
            text: *const u16,
            caption: *const u16,
            ty: u32,
        ) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    let msg = format!(
        "Recordify failed to start:\n{err}\n\nIf WebView2 is missing, install the Evergreen Runtime from Microsoft, then try again."
    );
    let text = wide(&msg);
    let caption = wide("Recordify");
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), 0x10);
    }
}

fn main() {
    logging::init();

    let app = tauri::Builder::default()
        // A second launch forwards its arguments here, so `Recordify --save-clip` works from
        // scripts, Shortcuts, or a Stream Deck while the app is running.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            let controller = app.state::<Arc<Controller>>().inner().clone();
            if args.iter().any(|a| a == "--save-clip") {
                controller.save_clip();
            } else if args.iter().any(|a| a == "--toggle-capture") {
                std::thread::spawn(move || controller.toggle());
            } else {
                show_main_window(app);
            }
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            commands::get_platform,
            commands::get_status,
            commands::get_config,
            commands::set_config,
            commands::list_sources,
            commands::list_audio_apps,
            commands::start_capture,
            commands::stop_capture,
            commands::save_clip,
            commands::list_clips,
            commands::delete_clip,
            commands::rename_clip,
            commands::export_clip,
            commands::get_permissions,
            commands::request_screen_permission,
            commands::request_microphone_permission,
            commands::open_privacy_settings,
            commands::reveal_clip,
            commands::open_clips_folder,
            commands::logs_path,
            commands::open_logs_folder,
            commands::relaunch,
            commands::hide_window,
            commands::pause_hotkey,
            commands::resume_hotkey,
            commands::capture_hotkey,
            commands::cancel_hotkey_capture,
            commands::youtube_status,
            commands::youtube_connect,
            commands::youtube_disconnect,
            commands::youtube_upload,
            commands::youtube_upload_many,
            commands::youtube_open_studio,
            commands::youtube_queue,
            commands::youtube_queue_retry,
            commands::youtube_queue_clear_finished,
            commands::suggest_youtube_title,
            commands::share_clip,
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            let config_path = app.path().app_config_dir()?.join("settings.json");
            let controller = Controller::new(handle.clone(), config_path);
            app.manage(controller.clone());
            app.manage(Arc::new(DurationCache::default()));

            if let Err(e) = tray::build(&handle) {
                log::error!("tray setup failed: {e}");
            }
            controller.register_hotkey();
            controller.allow_media_dir(&controller.clips_dir());
            controller.allow_media_dir(&controller.thumbnails_dir());
            system::observe_sleep_and_lock(&controller);
            system::observe_privacy_focus(&controller);
            youtube::queue::kick(&handle);

            let config = controller.config();
            if config.onboarding_complete {
                #[cfg(target_os = "macos")]
                let _ = handle.set_activation_policy(ActivationPolicy::Accessory);
                // macOS is tray-first; Windows/Linux users expect a window on launch.
                #[cfg(not(target_os = "macos"))]
                show_main_window(&handle);
                if config.start_capture_at_launch {
                    let c = controller.clone();
                    std::thread::spawn(move || c.start());
                }
            } else {
                show_main_window(&handle);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                hide_main_window(window.app_handle());
            }
        })
        .build(tauri::generate_context!())
        .unwrap_or_else(|e| {
            log::error!("failed to start Recordify: {e}");
            #[cfg(windows)]
            show_windows_startup_error(&e);
            panic!("error while building Recordify: {e}");
        });

    app.run(|app, event| match event {
        RunEvent::Exit => {
            if let Some(controller) = app.try_state::<Arc<Controller>>() {
                controller.shutdown();
            }
        }
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => show_main_window(app),
        _ => {}
    });
}
