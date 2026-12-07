use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use recordify_core::VIDEO_EXTENSIONS;
use recordify_platform::media;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipInfo {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub modified_ms: u64,
    pub duration: Option<f64>,
    pub thumbnail: Option<String>,
}

/// Durations keyed by path and modification time, so unchanged files aren't re-read.
#[derive(Default)]
pub struct DurationCache(Mutex<HashMap<PathBuf, (SystemTime, Option<f64>)>>);

fn thumbnail_path(thumbs: &Path, clip: &Path, modified: SystemTime) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    clip.hash(&mut hasher);
    modified.hash(&mut hasher);
    thumbs.join(format!("{:016x}.jpg", hasher.finish()))
}

pub fn is_clip(path: &Path) -> bool {
    let hidden = path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'));
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    !hidden && VIDEO_EXTENSIONS.contains(&ext.as_str())
}

pub fn list(dir: &Path, thumbs: &Path, cache: &DurationCache) -> Vec<ClipInfo> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let _ = std::fs::create_dir_all(thumbs);
    let mut clips: Vec<(SystemTime, ClipInfo)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let meta = entry.metadata().ok()?;
            if !meta.is_file() || !is_clip(&path) {
                return None;
            }
            let modified = meta.modified().unwrap_or(UNIX_EPOCH);
            let duration = {
                let mut cache = cache.0.lock().unwrap();
                match cache.get(&path) {
                    Some((m, d)) if *m == modified => *d,
                    _ => {
                        let d = media::duration(&path);
                        cache.insert(path.clone(), (modified, d));
                        d
                    }
                }
            };
            let thumb = thumbnail_path(thumbs, &path, modified);
            let thumbnail = (thumb.exists() || media::write_thumbnail(&path, &thumb, 480.0).is_ok())
                .then(|| thumb.to_string_lossy().into_owned());
            Some((
                modified,
                ClipInfo {
                    name: path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                    path: path.to_string_lossy().into_owned(),
                    size: meta.len(),
                    modified_ms: modified.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0),
                    duration,
                    thumbnail,
                },
            ))
        })
        .collect();
    clips.sort_by(|a, b| b.0.cmp(&a.0));
    let clips: Vec<ClipInfo> = clips.into_iter().map(|(_, c)| c).collect();
    prune_thumbnails(thumbs, &clips);
    clips
}

fn prune_thumbnails(thumbs: &Path, clips: &[ClipInfo]) {
    let Ok(entries) = std::fs::read_dir(thumbs) else { return };
    let used: std::collections::HashSet<&str> = clips.iter().filter_map(|c| c.thumbnail.as_deref()).collect();
    for entry in entries.flatten() {
        let path = entry.path();
        if !used.contains(path.to_string_lossy().as_ref()) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Resolves `path` and checks it's a clip inside `dir`, so commands can't touch other files.
pub fn resolve_in(dir: &Path, path: &str) -> Result<PathBuf, String> {
    let path = Path::new(path).canonicalize().map_err(|_| "That clip no longer exists.".to_owned())?;
    let dir = dir.canonicalize().map_err(|_| "The clips folder is missing.".to_owned())?;
    if path.parent() != Some(dir.as_path()) || !is_clip(&path) {
        return Err("That file isn't in the clips folder.".into());
    }
    Ok(path)
}

/// Removes characters that are invalid or confusing in macOS file names.
pub fn sanitize_name(name: &str) -> Option<String> {
    let cleaned: String =
        name.trim().chars().map(|c| if matches!(c, '/' | ':' | '\\') || c.is_control() { '-' } else { c }).collect();
    let cleaned = cleaned.trim_start_matches('.').trim().to_owned();
    (!cleaned.is_empty() && cleaned.len() <= 200).then_some(cleaned)
}

pub fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut path = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem} {n}.{ext}"));
        n += 1;
    }
    path
}
