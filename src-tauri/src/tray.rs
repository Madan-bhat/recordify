use std::sync::Mutex;
use std::time::Duration;

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
#[cfg(not(target_os = "macos"))]
use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::controller::{Controller, Status};

const TRAY_ID: &str = "main";

// macOS menu-bar templates are black+alpha (system recolors them).
#[cfg(target_os = "macos")]
const ICON_IDLE: &[u8] = include_bytes!("../icons/tray-idle.png");
#[cfg(target_os = "macos")]
const ICON_RECORDING: &[u8] = include_bytes!("../icons/tray-recording.png");
#[cfg(target_os = "macos")]
const ICON_SAVED: &[u8] = include_bytes!("../icons/tray-saved.png");

// Windows/Linux need opaque colored icons or the tray looks empty on a dark taskbar.
#[cfg(not(target_os = "macos"))]
const ICON_IDLE: &[u8] = include_bytes!("../icons/tray-color-idle.png");
#[cfg(not(target_os = "macos"))]
const ICON_RECORDING: &[u8] = include_bytes!("../icons/tray-color-recording.png");
#[cfg(not(target_os = "macos"))]
const ICON_SAVED: &[u8] = include_bytes!("../icons/tray-color-saved.png");

pub struct TrayItems {
    status: MenuItem<Wry>,
    save: MenuItem<Wry>,
    toggle: MenuItem<Wry>,
    recording: Mutex<bool>,
}

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let status = MenuItem::with_id(app, "status", "Not buffering", false, None::<&str>)?;
    let save = MenuItem::with_id(app, "save", "Save Clip", true, None::<&str>)?;
    let toggle = MenuItem::with_id(app, "toggle", "Start Buffering", true, None::<&str>)?;
    let open = MenuItem::with_id(app, "open", "Open Recordify…", true, None::<&str>)?;
    #[cfg(target_os = "macos")]
    let quit = MenuItem::with_id(app, "quit", "Quit Recordify", true, Some("Cmd+Q"))?;
    #[cfg(not(target_os = "macos"))]
    let quit = MenuItem::with_id(app, "quit", "Quit Recordify", true, Some("Ctrl+Q"))?;
    let separator = || PredefinedMenuItem::separator(app);
    let menu = Menu::with_items(app, &[&status, &separator()?, &save, &toggle, &separator()?, &open, &quit])?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Recordify")
        .menu(&menu)
        .on_menu_event(|app, event| {
            let controller = app.state::<std::sync::Arc<Controller>>().inner().clone();
            match event.id.as_ref() {
                "save" => controller.save_clip(),
                "toggle" => {
                    std::thread::spawn(move || controller.toggle());
                }
                "open" => crate::show_main_window(app),
                "quit" => app.exit(0),
                _ => {}
            }
        });

    #[cfg(target_os = "macos")]
    {
        builder = builder
            .icon_templated(Image::from_bytes(ICON_IDLE)?)
            .show_menu_on_left_click(true);
    }
    #[cfg(not(target_os = "macos"))]
    {
        // Left-click opens the window; right-click still gets the context menu from the OS.
        builder = builder.icon(Image::from_bytes(ICON_IDLE)?).show_menu_on_left_click(false).on_tray_icon_event(
            |tray, event| match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => crate::show_main_window(tray.app_handle()),
                _ => {}
            },
        );
    }

    builder.build(app)?;

    app.manage(TrayItems {
        status,
        save,
        toggle,
        recording: Mutex::new(false),
    });
    Ok(())
}

fn set_icon(app: &AppHandle, bytes: &[u8]) {
    if let (Some(tray), Ok(image)) = (app.tray_by_id(TRAY_ID), Image::from_bytes(bytes)) {
        #[cfg(target_os = "macos")]
        let _ = tray.set_icon_templated(Some(image));
        #[cfg(not(target_os = "macos"))]
        let _ = tray.set_icon(Some(image));
    }
}

pub fn update(app: &AppHandle, status: &Status) {
    let Some(items) = app.try_state::<TrayItems>() else {
        return;
    };
    let text = match status {
        Status::Idle => "Not buffering".to_owned(),
        Status::Starting => "Starting…".to_owned(),
        Status::Recording => "Buffering".to_owned(),
        Status::Waiting(m) | Status::Error(m) => m.clone(),
    };
    let _ = items.status.set_text(truncate(&text, 60));
    let _ = items.toggle.set_text(if status.is_active() {
        "Stop Buffering"
    } else {
        "Start Buffering"
    });
    let recording = *status == Status::Recording;
    *items.recording.lock().unwrap() = recording;
    set_icon(app, if recording { ICON_RECORDING } else { ICON_IDLE });
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(format!("Recordify — {text}")));
    }
}

pub fn set_hotkey(app: &AppHandle, hotkey: &str) {
    if let Some(items) = app.try_state::<TrayItems>() {
        let _ = items
            .save
            .set_text(format!("Save Clip  ({})", crate::hotkey_label(hotkey)));
    }
}

/// Briefly swaps in a checkmark icon to confirm a save.
pub fn flash_saved(app: &AppHandle) {
    set_icon(app, ICON_SAVED);
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        let recording = app
            .try_state::<TrayItems>()
            .is_some_and(|i| *i.recording.lock().unwrap());
        set_icon(&app, if recording { ICON_RECORDING } else { ICON_IDLE });
    });
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        format!("{}…", text.chars().take(max - 1).collect::<String>())
    }
}
