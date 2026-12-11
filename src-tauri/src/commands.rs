use std::sync::Arc;

use recordify_platform::permissions::{self, PermissionState};
use recordify_platform::{list_sources as list_capture_sources, media, trim, SourceList, TrimMode};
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
    controller: Ctl<'_>,
    cache: State<'_, Arc<DurationCache>>,
) -> Result<Vec<ClipInfo>, String> {
    let dir = controller.clips_dir();
    let thumbs = controller.thumbnails_dir();
    controller.allow_media_dir(&dir);
    controller.allow_media_dir(&thumbs);
    let cache = cache.inner().clone();
    blocking(move || clips::list(&dir, &thumbs, &cache)).await
}

#[tauri::command]
pub fn delete_clip(app: AppHandle, controller: Ctl, path: String) -> Result<(), String> {
    let path = clips::resolve_in(&controller.clips_dir(), &path)?;
    media::move_to_trash(&path).map_err(|e| e.message)?;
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
pub fn relaunch(app: AppHandle) {
    app.restart();
}

#[tauri::command]
pub fn hide_window(app: AppHandle) {
    crate::hide_main_window(&app);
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
        Ok::<_, String>((video_id, path))
    })
    .await??;

    let studio_url = crate::youtube::studio_edit_url(&video_id);
    let watch = crate::youtube::watch_url(&video_id);
    if open_studio {
        let _ = crate::youtube::open_url(&studio_url);
    }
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
    let ctl = controller.inner().clone();
    let app_for_upload = app.clone();
    let privacy_owned = privacy.unwrap_or_else(|| ctl.config().youtube_upload_privacy.clone());
    let privacy = crate::youtube::YoutubePrivacy::parse(&privacy_owned);
    let open_studio = open_studio.unwrap_or(false);
    let result = blocking(move || {
        crate::youtube::upload_many(&app_for_upload, &ctl, &paths, privacy, open_studio)
    })
    .await??;
    let _ = app.emit("clips-changed", ());
    Ok(result)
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
