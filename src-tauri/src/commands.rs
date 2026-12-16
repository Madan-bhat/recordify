use std::sync::Arc;

use recordify_platform::permissions::{self, PermissionState};
use recordify_platform::{
    list_audio_apps as list_platform_audio_apps, list_sources as list_capture_sources, media, trim, AudioAppOption,
    SourceList, TrimMode,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::clips::{self, ClipInfo, DurationCache};
use crate::config::AppConfig;
use crate::controller::{Controller, StatusSnapshot};

type Ctl<'a> = State<'a, Arc<Controller>>;

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_platform() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "macos"
    }
    #[cfg(target_os = "windows")]
    {
        "windows"
    }
    #[cfg(target_os = "linux")]
    {
        "linux"
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        "unknown"
    }
}

#[tauri::command]
pub fn get_status(controller: Ctl) -> StatusSnapshot {
    controller.snapshot()
}

#[tauri::command]
pub fn get_config(controller: Ctl) -> AppConfig {
    controller.config()
}

#[tauri::command]
pub fn set_config(controller: Ctl, config: AppConfig) -> Result<AppConfig, String> {
    controller.update_config(config)
}

#[tauri::command]
pub async fn list_sources() -> Result<SourceList, String> {
    blocking(list_capture_sources).await?.map_err(|e| e.message)
}

#[tauri::command]
pub async fn list_audio_apps() -> Result<Vec<AudioAppOption>, String> {
    blocking(list_platform_audio_apps).await?.map_err(|e| e.message)
}

#[tauri::command]
pub async fn start_capture(controller: Ctl<'_>) -> Result<(), String> {
    let c = controller.inner().clone();
    blocking(move || c.start()).await
}

#[tauri::command]
pub async fn stop_capture(controller: Ctl<'_>) -> Result<(), String> {
    let c = controller.inner().clone();
    blocking(move || c.stop()).await
}

#[tauri::command]
pub fn save_clip(controller: Ctl) {
    controller.save_clip();
}

#[tauri::command]
pub async fn list_clips(
    app: AppHandle,
    controller: Ctl<'_>,
    cache: State<'_, Arc<DurationCache>>,
) -> Result<Vec<ClipInfo>, String> {
    let dir = controller.clips_dir();
    let thumbs = controller.thumbnails_dir();
    controller.allow_media_dir(&dir);
    controller.allow_media_dir(&thumbs);
    let cache = cache.inner().clone();
    let uploads = crate::clip_meta::all_uploads(&app);
    blocking(move || clips::list_with_uploads(&dir, &thumbs, &cache, &uploads)).await
}

#[tauri::command]
pub fn delete_clip(app: AppHandle, controller: Ctl, path: String) -> Result<(), String> {
    let path = clips::resolve_in(&controller.clips_dir(), &path)?;
    media::move_to_trash(&path).map_err(|e| e.message)?;
    crate::clip_meta::remove_path(&app, &path);
    let _ = app.emit("clips-changed", ());
    Ok(())
}

#[tauri::command]
pub fn rename_clip(app: AppHandle, controller: Ctl, path: String, name: String) -> Result<String, String> {
    let path = clips::resolve_in(&controller.clips_dir(), &path)?;
    let name = clips::sanitize_name(&name).ok_or("Enter a name.")?;
    let ext = path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_else(|| "mp4".into());
    if path.file_stem().is_some_and(|s| s.to_string_lossy() == name) {
        return Ok(path.to_string_lossy().into_owned());
    }
    let dir = path.parent().ok_or("Invalid path.")?;
    let target = clips::unique_path(dir, &name, &ext);
    std::fs::rename(&path, &target).map_err(|e| format!("Rename failed: {e}"))?;
    crate::clip_meta::rename_path(&app, &path, &target);
    let _ = app.emit("clips-changed", ());
    Ok(target.to_string_lossy().into_owned())
}

#[tauri::command]
pub async fn export_clip(
    app: AppHandle,
    controller: Ctl<'_>,
    path: String,
    start: f64,
    end: f64,
    mode: TrimMode,
) -> Result<String, String> {
    let source = clips::resolve_in(&controller.clips_dir(), &path)?;
    let result = blocking(move || {
        let stem = source.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Clip".into());
        let dir = source.parent().expect("clip has a parent").to_path_buf();
        let target = clips::unique_path(&dir, &format!("{stem} (edited)"), "mp4");
        trim(&source, &target, start, end, mode).map(|()| target)
    })
    .await?
    .map_err(|e| e.message)?;
    let _ = app.emit("clips-changed", ());
    Ok(result.to_string_lossy().into_owned())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Permissions {
    screen_recording: PermissionState,
    microphone: PermissionState,
}

#[tauri::command]
pub fn get_permissions() -> Permissions {
    Permissions { screen_recording: permissions::screen_recording(), microphone: permissions::microphone() }
}

/// Returns whether access is granted now. macOS shows its prompt only once; after that the
/// user has to enable Recordify in System Settings and relaunch.
#[tauri::command]
pub fn request_screen_permission() -> bool {
    permissions::request_screen_recording()
}

#[tauri::command]
pub async fn request_microphone_permission() -> Result<bool, String> {
    blocking(permissions::request_microphone).await
}

#[tauri::command]
pub fn open_privacy_settings(pane: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let anchor = match pane.as_str() {
            "microphone" => "Privacy_Microphone",
            _ => "Privacy_ScreenCapture",
        };
        let url = format!("x-apple.systempreferences:com.apple.preference.security?{anchor}");
        return tauri_plugin_opener::open_url(url, None::<&str>).map_err(|e| e.to_string());
    }
    #[cfg(target_os = "windows")]
    {
        let url = match pane.as_str() {
            "microphone" => "ms-settings:privacy-microphone",
            _ => "ms-settings:privacy-webcam",
        };
        return tauri_plugin_opener::open_url(url, None::<&str>).map_err(|e| e.to_string());
    }
    #[cfg(target_os = "linux")]
    {
        let _ = pane;
        // Portal prompts appear on Start; open GNOME settings when available.
        let _ = tauri_plugin_opener::open_url("settings://privacy", None::<&str>);
        return Ok(());
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = pane;
        Ok(())
    }
}

#[tauri::command]
pub fn reveal_clip(controller: Ctl, path: String) -> Result<(), String> {
    let path = clips::resolve_in(&controller.clips_dir(), &path)?;
    tauri_plugin_opener::reveal_item_in_dir(path).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn open_clips_folder(controller: Ctl) -> Result<(), String> {
    let dir = controller.clips_dir();
    let _ = std::fs::create_dir_all(&dir);
    tauri_plugin_opener::open_path(dir, None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn logs_path() -> String {
    crate::logging::log_file_path().to_string_lossy().into_owned()
}

#[tauri::command]
pub fn open_logs_folder() -> Result<(), String> {
    let dir = crate::logging::log_dir();
    let _ = std::fs::create_dir_all(&dir);
    tauri_plugin_opener::open_path(dir, None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn relaunch(app: AppHandle) {
    app.restart();
}

#[tauri::command]
pub fn hide_window(app: AppHandle) {
    crate::hide_main_window(&app);
}

#[tauri::command]
pub fn pause_hotkey(controller: Ctl) {
    controller.pause_hotkey();
}

#[tauri::command]
pub fn resume_hotkey(controller: Ctl<'_>) {
    controller.register_hotkey();
}

/// Native shortcut capture (Windows). Caller should `pause_hotkey` first and `resume_hotkey`
/// (or `set_config`) when finished — this only waits for the chord.
#[tauri::command]
pub async fn capture_hotkey() -> Result<String, String> {
    let hotkey = blocking(|| crate::hotkey_capture::capture_blocking(std::time::Duration::from_secs(30))).await??;
    Ok(crate::config::normalize_hotkey(&hotkey))
}

#[tauri::command]
pub fn cancel_hotkey_capture() {
    crate::hotkey_capture::cancel();
}

#[tauri::command]
pub fn youtube_status(app: AppHandle) -> crate::youtube::YoutubeStatus {
    crate::youtube::status(&app)
}

#[tauri::command]
pub async fn youtube_connect(app: AppHandle) -> Result<crate::youtube::YoutubeStatus, String> {
    let path = crate::youtube::token_path(&app);
    blocking(move || crate::youtube::connect(&path)).await??;
    Ok(crate::youtube::status(&app))
}

#[tauri::command]
pub fn youtube_disconnect(app: AppHandle) -> crate::youtube::YoutubeStatus {
    crate::youtube::clear_tokens(&crate::youtube::token_path(&app));
    crate::youtube::status(&app)
}

#[tauri::command]
pub async fn youtube_upload(
    app: AppHandle,
    controller: Ctl<'_>,
    request: crate::youtube::YoutubeUploadRequest,
) -> Result<crate::youtube::YoutubeUploadResult, String> {
    let open_studio = request.open_studio;
    let source_path = request.path.clone();
    let thumb = request.thumbnail_path.clone();
    let ctl = controller.inner().clone();
    let app_for_upload = app.clone();
    let (video_id, path) = blocking(move || {
        let path = crate::youtube::resolve_upload_path(&ctl, &request)?;
        let video_id = crate::youtube::upload_video(
            &app_for_upload,
            &path,
            &request.title,
            &request.description,
            request.privacy,
            &request.tags,
        )?;
        if let Some(thumb_path) = thumb.as_ref().map(std::path::PathBuf::from) {
            if thumb_path.is_file() {
                if let Err(e) = crate::youtube::set_thumbnail(&app_for_upload, &video_id, &thumb_path) {
                    log::warn!("custom thumbnail failed: {e}");
                }
            }
        }
        Ok::<_, String>((video_id, path))
    })
    .await??;

    let studio_url = crate::youtube::studio_edit_url(&video_id);
    let watch = crate::youtube::watch_url(&video_id);
    if open_studio {
        let _ = crate::youtube::open_url(&studio_url);
    }
    // Prefer the original clip path for the uploaded badge.
    let record_path = clips::resolve_in(&controller.clips_dir(), &source_path).unwrap_or(path.clone());
    crate::clip_meta::record_upload(&app, &record_path, &video_id);
    let _ = app.emit("clips-changed", ());
    Ok(crate::youtube::YoutubeUploadResult {
        video_id,
        studio_url,
        watch_url: watch,
        uploaded_path: path.to_string_lossy().into_owned(),
    })
}

#[tauri::command]
pub async fn youtube_upload_many(
    app: AppHandle,
    controller: Ctl<'_>,
    paths: Vec<String>,
    privacy: Option<String>,
    open_studio: Option<bool>,
) -> Result<crate::youtube::YoutubeBulkResult, String> {
    let _ = open_studio;
    let ctl = controller.inner().clone();
    let config = ctl.config();
    let privacy_owned = privacy.unwrap_or_else(|| config.youtube_upload_privacy.clone());
    let shorts = config.youtube_shorts_mode.clone();
    let use_thumb = config.youtube_upload_thumbnail;
    let app_for_upload = app.clone();
    let added = blocking(move || {
        crate::youtube::queue::enqueue_paths(
            &app_for_upload,
            &ctl,
            &paths,
            &privacy_owned,
            &shorts,
            use_thumb,
        )
    })
    .await??;
    Ok(crate::youtube::YoutubeBulkResult {
        uploaded: 0,
        failed: 0,
        skipped: 0,
        items: Vec::new(),
        stopped_reason: Some(format!("Queued {added} clip(s). Uploads continue in the background.")),
    })
}

#[tauri::command]
pub fn youtube_queue(app: AppHandle) -> crate::youtube::queue::QueueSnapshot {
    crate::youtube::queue::snapshot(&app)
}

#[tauri::command]
pub fn youtube_queue_retry(app: AppHandle) -> u32 {
    crate::youtube::queue::retry_failed(&app)
}

#[tauri::command]
pub fn youtube_queue_clear_finished(app: AppHandle) {
    crate::youtube::queue::clear_finished(&app);
}

#[tauri::command]
pub fn suggest_youtube_title(
    controller: Ctl,
    path: String,
    shorts: Option<bool>,
) -> Result<String, String> {
    let resolved = clips::resolve_in(&controller.clips_dir(), &path)?;
    let stem = resolved
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Clip".into());
    let duration = recordify_platform::media::duration(&resolved);
    let config = controller.config();
    let mode = if shorts == Some(true) {
        "always"
    } else if shorts == Some(false) {
        "off"
    } else {
        config.youtube_shorts_mode.as_str()
    };
    Ok(crate::youtube::auto_title(&stem, duration, mode))
}

#[tauri::command]
pub async fn share_clip(
    app: AppHandle,
    controller: Ctl<'_>,
    path: String,
    target: crate::share::ShareTarget,
) -> Result<crate::share::ShareResult, String> {
    let ctl = controller.inner().clone();
    blocking(move || crate::share::share_clip(&app, &ctl, &path, target)).await?
}

#[tauri::command]
pub fn youtube_open_studio(video_id: String, editor: Option<bool>) -> Result<(), String> {
    let id = video_id.trim();
    if id.is_empty() {
        return Err("Missing YouTube video id.".into());
    }
    let url = if editor.unwrap_or(false) {
        crate::youtube::studio_editor_url(id)
    } else {
        crate::youtube::studio_edit_url(id)
    };
    crate::youtube::open_url(&url)
}
