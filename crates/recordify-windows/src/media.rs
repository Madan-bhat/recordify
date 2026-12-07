use std::path::Path;

use recordify_core::CaptureError;

pub fn duration(path: &Path) -> Option<f64> {
    let data = std::fs::read(path).ok()?;
    find_mvhd_duration(&data)
}

fn find_mvhd_duration(data: &[u8]) -> Option<f64> {
    let mut pos = 0usize;
    while pos + 8 <= data.len() {
        let size = u32::from_be_bytes(data[pos..pos + 4].try_into().ok()?) as usize;
        if size < 8 || pos + size > data.len() {
            break;
        }
        if &data[pos + 4..pos + 8] == b"moov" {
            return walk_mvhd(&data[pos + 8..pos + size]);
        }
        pos += size;
    }
    None
}

fn walk_mvhd(data: &[u8]) -> Option<f64> {
    let mut pos = 0usize;
    while pos + 8 <= data.len() {
        let size = u32::from_be_bytes(data[pos..pos + 4].try_into().ok()?) as usize;
        if size < 8 || pos + size > data.len() {
            break;
        }
        let typ = &data[pos + 4..pos + 8];
        if typ == b"mvhd" && size >= 28 {
            let body = &data[pos + 8..pos + size];
            if body[0] == 0 && body.len() >= 20 {
                let timescale = u32::from_be_bytes(body[12..16].try_into().ok()?);
                let duration = u32::from_be_bytes(body[16..20].try_into().ok()?);
                if timescale > 0 {
                    return Some(duration as f64 / timescale as f64);
                }
            }
        } else if matches!(typ, b"trak" | b"mdia" | b"minf" | b"stbl") {
            if let Some(d) = walk_mvhd(&data[pos + 8..pos + size]) {
                return Some(d);
            }
        }
        pos += size;
    }
    None
}

pub fn write_thumbnail(_video: &Path, _output: &Path, _max_width: f64) -> Result<(), CaptureError> {
    Err(CaptureError::new("Thumbnails aren't available on this platform yet."))
}

pub fn move_to_trash(path: &Path) -> Result<(), CaptureError> {
    // Recycle-bin integration can be added later; delete so the library stays consistent.
    std::fs::remove_file(path).map_err(|e| CaptureError::new(format!("Couldn't delete the clip: {e}.")))
}

pub fn main_display_pixel_size() -> (f64, f64) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
        let w = unsafe { GetSystemMetrics(SM_CXSCREEN) } as f64;
        let h = unsafe { GetSystemMetrics(SM_CYSCREEN) } as f64;
        (w.max(1.0), h.max(1.0))
    }
    #[cfg(not(windows))]
    {
        (1920.0, 1080.0)
    }
}
