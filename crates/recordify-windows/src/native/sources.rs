use std::sync::Mutex;

use recordify_core::{CaptureError, CaptureSource, SourceList, SourceOption};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
};

static DISPLAYS: Mutex<Vec<SourceOption>> = Mutex::new(Vec::new());
static WINDOWS: Mutex<Vec<SourceOption>> = Mutex::new(Vec::new());

pub fn list_sources() -> Result<SourceList, CaptureError> {
    {
        let mut displays = DISPLAYS.lock().unwrap();
        displays.clear();
        unsafe {
            let _ = EnumDisplayMonitors(HDC::default(), None, Some(enum_monitor), LPARAM(0));
        }
    }
    {
        let mut windows_list = WINDOWS.lock().unwrap();
        windows_list.clear();
        unsafe {
            let _ = EnumWindows(Some(enum_window), LPARAM(0));
        }
    }
    Ok(SourceList {
        displays: DISPLAYS.lock().unwrap().clone(),
        windows: WINDOWS.lock().unwrap().clone(),
    })
}

unsafe extern "system" fn enum_monitor(
    monitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    _lparam: LPARAM,
) -> BOOL {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    // GetMonitorInfoW returns BOOL; GetClientRect returns Result in this windows crate revision.
    if unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) }.as_bool() {
        let mut displays = DISPLAYS.lock().unwrap();
        let index = displays.len();
        let id = monitor.0 as usize as u32;
        let name = if index == 0 {
            "Primary Display".to_owned()
        } else {
            format!("Display {}", index + 1)
        };
        let w = info.monitorInfo.rcMonitor.right - info.monitorInfo.rcMonitor.left;
        let h = info.monitorInfo.rcMonitor.bottom - info.monitorInfo.rcMonitor.top;
        displays.push(SourceOption {
            source: CaptureSource::Display { id },
            name,
            detail: format!("{w}×{h}"),
        });
    }
    BOOL(1)
}

unsafe extern "system" fn enum_window(hwnd: HWND, _lparam: LPARAM) -> BOOL {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }
        let mut rect = RECT::default();
        if GetClientRect(hwnd, &mut rect).is_err() {
            return BOOL(1);
        }
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w < 200 || h < 150 {
            return BOOL(1);
        }
        let mut title = [0u16; 512];
        let len = GetWindowTextW(hwnd, &mut title);
        if len == 0 {
            return BOOL(1);
        }
        let title = String::from_utf16_lossy(&title[..len as usize]);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == std::process::id() {
            return BOOL(1);
        }
        WINDOWS.lock().unwrap().push(SourceOption {
            source: CaptureSource::Window {
                id: hwnd.0 as usize as u32,
                bundle_id: Some(format!("pid:{pid}")),
                title: Some(title.clone()),
            },
            name: title,
            detail: format!("{w}×{h}"),
        });
    }
    BOOL(1)
}
