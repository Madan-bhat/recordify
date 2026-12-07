use std::fmt;
use std::path::{Path, PathBuf};

/// Free space kept in reserve so saving a clip never fills the disk completely.
pub const RESERVE_BYTES: u64 = 500 * 1024 * 1024;
pub const VIDEO_EXTENSIONS: [&str; 3] = ["mp4", "mov", "m4v"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsufficientSpace {
    pub available: u64,
    pub needed: u64,
}

impl fmt::Display for InsufficientSpace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Not enough disk space: {} MB free, about {} MB needed.",
            self.available / 1_000_000,
            self.needed / 1_000_000
        )
    }
}

impl std::error::Error for InsufficientSpace {}

#[cfg(not(windows))]
pub fn available_bytes(dir: &Path) -> Option<u64> {
    use std::ffi::CString;
    let path = CString::new(dir.as_os_str().as_encoded_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    Some(stat.f_bavail as u64 * stat.f_frsize as u64)
}

#[cfg(windows)]
pub fn available_bytes(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            free_bytes_available: *mut u64,
            total_bytes: *mut u64,
            total_free_bytes: *mut u64,
        ) -> i32;
    }

    let mut wide: Vec<u16> = dir.as_os_str().encode_wide().collect();
    wide.push(0);
    let mut free = 0u64;
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

pub fn check_space(bytes: u64, dir: &Path) -> Result<(), InsufficientSpace> {
    let Some(available) = available_bytes(dir) else { return Ok(()) };
    let needed = bytes * 2 + RESERVE_BYTES;
    if available < needed {
        return Err(InsufficientSpace { available, needed });
    }
    Ok(())
}

/// `<label> <yyyy-mm-dd at HH.MM.SS>.mp4`, numbered if the name is taken.
pub fn new_clip_path(dir: &Path, label: Option<&str>, timestamp: &str) -> PathBuf {
    let label: String = label
        .unwrap_or("Clip")
        .chars()
        .map(|c| if matches!(c, '/' | ':' | '\\') { '-' } else { c })
        .collect();
    let base = format!("{label} {timestamp}");
    let mut path = dir.join(format!("{base}.mp4"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{base} {n}.mp4"));
        n += 1;
    }
    path
}

/// Hidden sibling that a clip is written to before being renamed into place.
pub fn partial_path(path: &Path) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    path.with_file_name(format!(".{name}.partial"))
}

/// Deletes `.partial` files left behind by a crash or force-quit during a save.
pub fn remove_stale_partials(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && name.ends_with(".partial") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_names_are_sanitized_and_unique() {
        let dir = std::env::temp_dir().join(format!("recordify-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = new_clip_path(&dir, Some("A/B:C"), "2026-01-01 at 10.00.00");
        assert_eq!(a.file_name().unwrap(), "A-B-C 2026-01-01 at 10.00.00.mp4");
        std::fs::write(&a, b"x").unwrap();
        let b = new_clip_path(&dir, Some("A/B:C"), "2026-01-01 at 10.00.00");
        assert_eq!(b.file_name().unwrap(), "A-B-C 2026-01-01 at 10.00.00 2.mp4");
        std::fs::write(partial_path(&b), b"x").unwrap();
        remove_stale_partials(&dir);
        assert!(!partial_path(&b).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reports_free_space() {
        assert!(available_bytes(&std::env::temp_dir()).unwrap() > 0);
        assert!(check_space(u64::MAX / 4, &std::env::temp_dir()).is_err());
    }
}
