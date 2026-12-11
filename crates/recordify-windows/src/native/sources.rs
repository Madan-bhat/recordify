use recordify_core::{CaptureError, CaptureSource, SourceList, SourceOption};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
};

pub fn list_sources() -> Result<SourceList, CaptureError> {
    Ok(SourceList {
        displays: list_displays()?,
        windows: list_windows()?,
    })
}

pub fn list_displays() -> Result<Vec<SourceOption>, CaptureError> {
    let mut displays = Vec::new();
    // Pass the Vec through LPARAM — never hold a Mutex across Enum* callbacks (non-reentrant).
    let ok = unsafe {
        EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(enum_monitor),
            LPARAM(&mut displays as *mut Vec<SourceOption> as isize),
        )
    };
    if !ok.as_bool() && displays.is_empty() {
        return Err(CaptureError::new("Couldn't enumerate displays."));
    }
    Ok(displays)
}

fn list_windows() -> Result<Vec<SourceOption>, CaptureError> {
    let mut windows_list = Vec::new();
    let _ = unsafe { EnumWindows(Some(enum_window), LPARAM(&mut windows_list as *mut Vec<SourceOption> as isize)) };
    Ok(windows_list)
}

unsafe extern "system" fn enum_monitor(
    monitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let displays = unsafe { &mut *(lparam.0 as *mut Vec<SourceOption>) };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) }.as_bool() {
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

unsafe extern "system" fn enum_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let windows_list = unsafe { &mut *(lparam.0 as *mut Vec<SourceOption>) };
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
        windows_list.push(SourceOption {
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
