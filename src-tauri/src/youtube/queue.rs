//! Persistent YouTube upload queue — survives relaunch and retries after quota.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::clips;
use crate::controller::{Controller, Toast};
use crate::youtube::titles::{auto_description, auto_title};
use crate::youtube::upload::{
    is_auth_error, is_quota_or_limit_error, is_transient_error, upload_video, UploadProgress, YoutubePrivacy,
};
use crate::youtube::{emit_progress, set_thumbnail, status};

static WORKER_RUNNING: AtomicBool = AtomicBool::new(false);
static QUEUE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum QueueItemStatus {
    Pending,
    Uploading,
    Done,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueItem {
    pub id: String,
    pub path: String,
    pub title: String,
    pub description: String,
    pub privacy: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub thumbnail_path: Option<String>,
    pub status: QueueItemStatus,
    pub video_id: Option<String>,
    pub error: Option<String>,
    pub attempts: u32,
    pub created_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UploadQueue {
    #[serde(default)]
    pub items: Vec<QueueItem>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueSnapshot {
    pub pending: u32,
    pub uploading: u32,
    pub failed: u32,
    pub items: Vec<QueueItem>,
}

fn queue_path(app: &AppHandle) -> PathBuf {
    app.path()
        .app_config_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("upload_queue.json")
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn load_queue(path: &Path) -> UploadQueue {
    let Ok(data) = std::fs::read(path) else {
        return UploadQueue::default();
    };
    serde_json::from_slice(&data).unwrap_or_default()
}

fn save_queue(path: &Path, queue: &UploadQueue) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if let Ok(bytes) = serde_json::to_vec_pretty(queue) {
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }
}

fn emit_queue(app: &AppHandle) {
    let snap = snapshot(app);
    let _ = app.emit("youtube-queue-changed", snap);
}

pub fn snapshot(app: &AppHandle) -> QueueSnapshot {
    let _guard = QUEUE_LOCK.lock().unwrap();
    let queue = load_queue(&queue_path(app));
    let mut pending = 0u32;
    let mut uploading = 0u32;
    let mut failed = 0u32;
    for item in &queue.items {
        match item.status {
            QueueItemStatus::Pending => pending += 1,
            QueueItemStatus::Uploading => uploading += 1,
            QueueItemStatus::Failed => failed += 1,
            QueueItemStatus::Done => {}
        }
    }
    QueueSnapshot {
        pending,
        uploading,
        failed,
        items: queue.items,
    }
}

pub struct EnqueueRequest {
    pub path: PathBuf,
    pub title: Option<String>,
    pub description: Option<String>,
    pub privacy: String,
    pub tags: Vec<String>,
    pub thumbnail_path: Option<PathBuf>,
    pub duration_secs: Option<f64>,
    pub shorts_mode: String,
}

pub fn enqueue(app: &AppHandle, request: EnqueueRequest) -> Result<QueueItem, String> {
    let path = request.path;
    if !path.is_file() {
        return Err("That clip no longer exists.".into());
    }
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Clip".into());
    let title = request
        .title
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| auto_title(&stem, request.duration_secs, &request.shorts_mode));
    let description = request.description.unwrap_or_else(|| {
        auto_description(request.duration_secs, &request.shorts_mode)
    });

    let item = QueueItem {
        id: format!("{}-{}", now_ms(), path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()),
        path: path.to_string_lossy().into_owned(),
        title,
        description,
        privacy: request.privacy,
        tags: request.tags,
        thumbnail_path: request.thumbnail_path.map(|p| p.to_string_lossy().into_owned()),
        status: QueueItemStatus::Pending,
        video_id: None,
        error: None,
        attempts: 0,
        created_ms: now_ms(),
    };

    {
        let _guard = QUEUE_LOCK.lock().unwrap();
        let qpath = queue_path(app);
        let mut queue = load_queue(&qpath);
        // Avoid duplicate pending for the same file.
        if queue.items.iter().any(|i| {
            i.path == item.path && matches!(i.status, QueueItemStatus::Pending | QueueItemStatus::Uploading)
        }) {
            return Err("That clip is already in the upload queue.".into());
        }
        queue.items.push(item.clone());
        // Cap retained history.
        if queue.items.len() > 200 {
            let drain = queue.items.len() - 200;
            queue.items.drain(0..drain);
        }
        save_queue(&qpath, &queue);
    }
    emit_queue(app);
    kick(app);
    Ok(item)
}

pub fn enqueue_paths(
    app: &AppHandle,
    controller: &Controller,
    paths: &[String],
    privacy: &str,
    shorts_mode: &str,
    use_clip_thumbnail: bool,
) -> Result<u32, String> {
    let thumbs = controller.thumbnails_dir();
    let cache = clips::DurationCache::default();
    let listed = clips::list(&controller.clips_dir(), &thumbs, &cache);
    let by_path: std::collections::HashMap<_, _> = listed.into_iter().map(|c| (c.path.clone(), c)).collect();

    let mut added = 0u32;
    for raw in paths {
        let path = clips::resolve_in(&controller.clips_dir(), raw)?;
        let clip = by_path.get(&path.to_string_lossy().into_owned());
        let duration = clip.and_then(|c| c.duration);
        let thumb = if use_clip_thumbnail {
            clip.and_then(|c| c.thumbnail.as_ref().map(PathBuf::from))
        } else {
            None
        };
        match enqueue(
            app,
            EnqueueRequest {
                path,
                title: None,
                description: None,
                privacy: privacy.to_owned(),
                tags: Vec::new(),
                thumbnail_path: thumb,
                duration_secs: duration,
                shorts_mode: shorts_mode.to_owned(),
            },
        ) {
            Ok(_) => added += 1,
            Err(e) if e.contains("already in the upload queue") => {}
            Err(e) => return Err(e),
        }
    }
    Ok(added)
}

pub fn retry_failed(app: &AppHandle) -> u32 {
    let mut n = 0u32;
    {
        let _guard = QUEUE_LOCK.lock().unwrap();
        let qpath = queue_path(app);
        let mut queue = load_queue(&qpath);
        for item in &mut queue.items {
            if item.status == QueueItemStatus::Failed {
                item.status = QueueItemStatus::Pending;
                item.error = None;
                n += 1;
            }
        }
        save_queue(&qpath, &queue);
    }
    if n > 0 {
        emit_queue(app);
        kick(app);
    }
    n
}

pub fn clear_finished(app: &AppHandle) {
    {
        let _guard = QUEUE_LOCK.lock().unwrap();
        let qpath = queue_path(app);
        let mut queue = load_queue(&qpath);
        queue.items.retain(|i| !matches!(i.status, QueueItemStatus::Done));
        save_queue(&qpath, &queue);
    }
    emit_queue(app);
}

/// Start the background worker if it isn't already running.
pub fn kick(app: &AppHandle) {
    if WORKER_RUNNING
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let app = app.clone();
    std::thread::Builder::new()
        .name("recordify-yt-queue".into())
        .spawn(move || {
            loop {
                let next_id = {
                    let _guard = QUEUE_LOCK.lock().unwrap();
                    let qpath = queue_path(&app);
                    let mut queue = load_queue(&qpath);
                    // Reset interrupted uploads from a previous crash.
                    for item in &mut queue.items {
                        if item.status == QueueItemStatus::Uploading {
                            item.status = QueueItemStatus::Pending;
                        }
                    }
                    let id = queue
                        .items
                        .iter()
                        .find(|i| i.status == QueueItemStatus::Pending)
                        .map(|i| i.id.clone());
                    if let Some(ref id) = id {
                        if let Some(item) = queue.items.iter_mut().find(|i| i.id == *id) {
                            item.status = QueueItemStatus::Uploading;
                        }
                        save_queue(&qpath, &queue);
                    }
                    id
                };

                let Some(id) = next_id else {
                    break;
                };
                emit_queue(&app);
                process_one(&app, &id);
                emit_queue(&app);
            }
            WORKER_RUNNING.store(false, Ordering::SeqCst);
            // Another enqueue may have raced us — restart if pending remain.
            let snap = snapshot(&app);
            if snap.pending > 0 {
                kick(&app);
            }
        })
        .ok();
}

fn process_one(app: &AppHandle, id: &str) {
    let item = {
        let _guard = QUEUE_LOCK.lock().unwrap();
        load_queue(&queue_path(app))
            .items
            .into_iter()
            .find(|i| i.id == id)
    };
    let Some(mut item) = item else { return };

    if !status(app).connected {
        fail(app, &item.id, "Sign in with Google in Settings first.".into(), true);
        return;
    }

    let path = PathBuf::from(&item.path);
    if !path.is_file() {
        fail(app, &item.id, "That clip no longer exists.".into(), false);
        return;
    }

    item.attempts += 1;
    update_attempts(app, &item.id, item.attempts);

    let privacy = YoutubePrivacy::parse(&item.privacy);
    emit_progress(
        app,
        UploadProgress {
            phase: format!("queue:{}", item.title),
            bytes_sent: 0,
            total_bytes: 0,
            percent: 0.0,
        },
    );

    let mut attempt = 0u32;
    let outcome = loop {
        attempt += 1;
        match upload_video(app, &path, &item.title, &item.description, privacy, &item.tags) {
            Ok(video_id) => break Ok(video_id),
            Err(e) if attempt < 3 && is_transient_error(&e) => {
                log::warn!("queue upload retry {attempt} for {}: {e}", path.display());
                std::thread::sleep(std::time::Duration::from_secs(2 * u64::from(attempt)));
            }
            Err(e) => break Err(e),
        }
    };

    match outcome {
        Ok(video_id) => {
            if let Some(thumb) = item.thumbnail_path.as_ref().map(PathBuf::from) {
                if thumb.is_file() {
                    if let Err(e) = set_thumbnail(app, &video_id, &thumb) {
                        log::warn!("thumbnail set failed for {video_id}: {e}");
                        let _ = app.emit(
                            "toast",
                            Toast {
                                text: format!("Uploaded, but thumbnail failed: {e}"),
                                is_error: true,
                            },
                        );
                    }
                }
            }
            crate::clip_meta::record_upload(app, &path, &video_id);
            succeed(app, &item.id, &video_id);
            let _ = app.emit("clips-changed", ());
            let _ = app.emit(
                "toast",
                Toast {
                    text: format!("Uploaded “{}”", item.title),
                    is_error: false,
                },
            );
        }
        Err(e) => {
            let abort_rest = is_quota_or_limit_error(&e) || is_auth_error(&e);
            fail(app, &item.id, e.clone(), abort_rest);
            let _ = app.emit(
                "toast",
                Toast {
                    text: e,
                    is_error: true,
                },
            );
        }
    }
}

fn update_attempts(app: &AppHandle, id: &str, attempts: u32) {
    let _guard = QUEUE_LOCK.lock().unwrap();
    let qpath = queue_path(app);
    let mut queue = load_queue(&qpath);
    if let Some(item) = queue.items.iter_mut().find(|i| i.id == id) {
        item.attempts = attempts;
        save_queue(&qpath, &queue);
    }
}

fn succeed(app: &AppHandle, id: &str, video_id: &str) {
    let _ = video_id;
    let _guard = QUEUE_LOCK.lock().unwrap();
    let qpath = queue_path(app);
    let mut queue = load_queue(&qpath);
    if let Some(item) = queue.items.iter_mut().find(|i| i.id == id) {
        item.status = QueueItemStatus::Done;
        item.video_id = Some(video_id.to_owned());
        item.error = None;
        save_queue(&qpath, &queue);
    }
}

fn fail(app: &AppHandle, id: &str, error: String, skip_remaining: bool) {
    let _guard = QUEUE_LOCK.lock().unwrap();
    let qpath = queue_path(app);
    let mut queue = load_queue(&qpath);
    if let Some(item) = queue.items.iter_mut().find(|i| i.id == id) {
        item.status = QueueItemStatus::Failed;
        item.error = Some(error.clone());
    }
    if skip_remaining {
        for item in &mut queue.items {
            if item.status == QueueItemStatus::Pending {
                item.status = QueueItemStatus::Failed;
                item.error = Some(format!("Skipped: {error}"));
            }
        }
    }
    save_queue(&qpath, &queue);
}

