use std::path::Path;

use recordify_core::CaptureError;

pub fn duration(path: &Path) -> Option<f64> {
    let data = std::fs::read(path).ok()?;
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
    #[cfg(target_os = "linux")]
    {
        // Prefer trash-cli / FreeDesktop trash when available; otherwise delete.
        let home = std::env::var_os("HOME");
        if let Some(home) = home {
            let trash = Path::new(&home).join(".local/share/Trash/files");
            if trash.is_dir() {
                let name = path.file_name().ok_or_else(|| CaptureError::new("Invalid path."))?;
                let dest = trash.join(name);
                let dest = if dest.exists() {
                    trash.join(format!(
                        "{}_{}",
                        name.to_string_lossy(),
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0)
                    ))
                } else {
                    dest
                };
                return std::fs::rename(path, dest)
                    .or_else(|_| std::fs::remove_file(path))
                    .map_err(|e| CaptureError::new(format!("Couldn't delete the clip: {e}.")));
            }
        }
    }
    std::fs::remove_file(path).map_err(|e| CaptureError::new(format!("Couldn't delete the clip: {e}.")))
}

pub fn main_display_pixel_size() -> (f64, f64) {
    (1920.0, 1080.0)
}
