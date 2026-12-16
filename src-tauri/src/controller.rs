use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use recordify_core::{check_space, new_clip_path, remove_stale_partials, BufferStats};
use recordify_platform::permissions::{self, PermissionState};
use recordify_platform::{media, write_clip, CaptureEngine, CaptureEvent, CaptureInfo, AUDIO_BITRATE};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
#[cfg(not(windows))]
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use crate::config::{normalize_hotkey, AppConfig};
use crate::{system, tray};

const MAX_RETRIES: u32 = 3;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(tag = "state", content = "message", rename_all = "camelCase")]
pub enum Status {
    #[default]
    Idle,
    Starting,
    Recording,
    /// Capture is expected to resume on its own (retrying, sleeping, window hidden).
    Waiting(String),
    Error(String),
}

impl Status {
    pub fn is_active(&self) -> bool {
        matches!(self, Status::Starting | Status::Recording | Status::Waiting(_))
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureHealth {
    pub target_fps: u32,
    pub resolution: Option<String>,
    pub encoder: Option<String>,
    pub bitrate_mbps: Option<f64>,
    pub privacy_paused: bool,
    pub queue_pending: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusSnapshot {
    pub status: Status,
    pub info: Option<CaptureInfo>,
    pub stats: BufferStats,
    pub buffer_seconds: f64,
    pub saves_in_flight: usize,
    pub hotkey: String,
    pub hotkey_registered: bool,
    pub memory_estimate_bytes: u64,
    pub health: CaptureHealth,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Toast {
    pub text: String,
    pub is_error: bool,
}

#[derive(Default)]
struct RunState {
    status: Status,
    info: Option<CaptureInfo>,
    retries: u32,
    started_at: Option<Instant>,
    /// The user wants capture running; pauses and failures don't clear it.
    wants_capture: bool,
}

pub struct Controller {
    app: AppHandle,
    engine: CaptureEngine,
    config: Mutex<AppConfig>,
    config_path: PathBuf,
    run: Mutex<RunState>,
    /// Serializes start/stop so overlapping requests can't interleave.
    capture_lock: Mutex<()>,
    /// Bumped to cancel scheduled restarts.
    generation: AtomicU64,
    saves_in_flight: AtomicUsize,
    last_save: Mutex<Option<Instant>>,
    hotkey_registered: AtomicBool,
}

impl Controller {
    pub fn new(app: AppHandle, config_path: PathBuf) -> Arc<Self> {
        let config = AppConfig::load(&config_path);
        let _ = std::fs::create_dir_all(&config.save_dir);
        remove_stale_partials(&config.save_dir);
        let controller = Arc::new(Self {
            app,
            engine: CaptureEngine::new(),
            config: Mutex::new(config),
            config_path,
            run: Mutex::default(),
            capture_lock: Mutex::new(()),
            generation: AtomicU64::new(0),
            saves_in_flight: AtomicUsize::new(0),
            last_save: Mutex::new(None),
            hotkey_registered: AtomicBool::new(false),
        });
        let weak = Arc::downgrade(&controller);
        controller.engine.set_event_handler(Arc::new(move |event| {
            if let Some(c) = weak.upgrade() {
                c.handle_event(event);
            }
        }));
        controller
    }

    pub fn config(&self) -> AppConfig {
        self.config.lock().unwrap().clone()
    }

    pub fn status(&self) -> Status {
        self.run.lock().unwrap().status.clone()
    }

    pub fn snapshot(&self) -> StatusSnapshot {
        let config = self.config();
        let run = self.run.lock().unwrap();
        let (w, h) = media::main_display_pixel_size();
        let privacy_paused = matches!(
            &run.status,
            Status::Waiting(msg) if msg.to_ascii_lowercase().contains("privacy")
        );
        let queue = crate::youtube::queue::snapshot(&self.app);
        let queue_pending = queue.pending + queue.uploading;
        let health = CaptureHealth {
            target_fps: config.capture.frames_per_second,
            resolution: run.info.as_ref().map(|i| format!("{}×{}", i.width, i.height)),
            encoder: run.info.as_ref().map(|i| {
                if i.hardware_encoder {
                    "Hardware".into()
                } else {
                    "Software".into()
                }
            }),
            bitrate_mbps: run.info.as_ref().map(|i| f64::from(i.bitrate) / 1_000_000.0),
            privacy_paused,
            queue_pending,
        };
        StatusSnapshot {
            status: run.status.clone(),
            info: run.info.clone(),
            stats: self.engine.stats(),
            buffer_seconds: config.capture.buffer_seconds,
            saves_in_flight: self.saves_in_flight.load(Ordering::SeqCst),
            hotkey: config.hotkey.clone(),
            hotkey_registered: self.hotkey_registered.load(Ordering::SeqCst),
            memory_estimate_bytes: config.capture_for_engine().estimated_buffer_bytes(w, h),
            health,
        }
    }

    fn set_status(&self, status: Status) {
        {
            let mut run = self.run.lock().unwrap();
            if run.status == status {
                return;
            }
            run.status = status.clone();
        }
        tray::update(&self.app, &status);
        let _ = self.app.emit("status-changed", ());
    }

    pub fn toast(&self, text: impl Into<String>, is_error: bool) {
        let toast = Toast { text: text.into(), is_error };
        log::info!("toast: {}", toast.text);
        let _ = self.app.emit("toast", toast);
    }

    // MARK: capture

    /// User-initiated start: cancels any pending automatic restart.
    pub fn start(self: &Arc<Self>) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        {
            let mut run = self.run.lock().unwrap();
            run.retries = 0;
            run.wants_capture = true;
        }
        self.start_capture();
    }

    fn start_capture(self: &Arc<Self>) {
        // Take the lock only to claim the start; release before DXGI/encoder work so Stop
        // can always interrupt a stuck Starting state.
        {
            let _guard = self.capture_lock.lock().unwrap();
            if permissions::screen_recording() != PermissionState::Granted {
                permissions::request_screen_recording();
                self.set_status(Status::Error("Screen Recording permission is required.".into()));
                return;
            }
            self.set_status(Status::Starting);
        }

        let config = self.config();
        let mut settings = config.capture_for_engine();
        if settings.capture_microphone {
            let granted = match permissions::microphone() {
                PermissionState::Granted => true,
                PermissionState::NotDetermined => permissions::request_microphone(),
                PermissionState::Denied => false,
            };
            if !granted {
                settings.capture_microphone = false;
                self.toast("Microphone access is off, so the microphone won't be recorded.", true);
            }
        }

        let result = self.engine.start(config.source.as_ref(), &settings);
        let _guard = self.capture_lock.lock().unwrap();
        // A Stop pressed while we were starting wins.
        if !self.run.lock().unwrap().wants_capture {
            self.engine.stop();
            self.set_status(Status::Idle);
            return;
        }
        match result {
            Ok(info) => {
                {
                    let mut run = self.run.lock().unwrap();
                    run.info = Some(info);
                    run.started_at = Some(Instant::now());
                }
                self.set_status(Status::Recording);
            }
            Err(e) => {
                log::error!("start failed: {e}");
                let retry = {
                    let mut run = self.run.lock().unwrap();
                    run.info = None;
                    let retry = run.retries < MAX_RETRIES && !e.is_permission_denied();
                    if retry {
                        run.retries += 1;
                    }
                    retry
                };
                if retry {
                    self.set_status(Status::Waiting(format!("{} Retrying…", e.message)));
                    drop(_guard);
                    self.schedule_restart(Duration::from_secs(5));
                } else {
                    self.set_status(Status::Error(e.message));
                }
            }
        }
    }

    pub fn stop(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        {
            let mut run = self.run.lock().unwrap();
            run.wants_capture = false;
            run.info = None;
        }
        // Stop the engine before taking capture_lock so a stuck Starting start can't block Stop.
        self.engine.stop();
        let _guard = self.capture_lock.lock().unwrap();
        self.set_status(Status::Idle);
    }

    pub fn toggle(self: &Arc<Self>) {
        if self.status().is_active() {
            self.stop();
        } else {
            self.start();
        }
    }

    fn schedule_restart(self: &Arc<Self>, delay: Duration) {
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let this = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            if this.generation.load(Ordering::SeqCst) == generation {
                this.start_capture();
            }
        });
    }

    fn handle_event(self: &Arc<Self>, event: CaptureEvent) {
        match event {
            CaptureEvent::Stopped(error) => {
                let mut run = self.run.lock().unwrap();
                run.info = None;
                if error.is_user_stopped() {
                    run.wants_capture = false;
                    drop(run);
                    self.set_status(Status::Idle);
                    self.toast("Capture was stopped from the macOS screen-sharing menu.", false);
                    return;
                }
                if run.started_at.is_some_and(|t| t.elapsed() > Duration::from_secs(60)) {
                    run.retries = 0;
                }
                if run.retries >= MAX_RETRIES {
                    drop(run);
                    self.set_status(Status::Error(error.message));
                    return;
                }
                run.retries += 1;
                drop(run);
                self.set_status(Status::Waiting(format!("{} Retrying…", error.message)));
                self.schedule_restart(Duration::from_secs(3));
            }
            CaptureEvent::SourceInactive => {
                self.set_status(Status::Waiting("The captured window is closed or hidden.".into()))
            }
            CaptureEvent::SourceActive => self.set_status(Status::Recording),
            CaptureEvent::Warning(message) => self.toast(message, true),
        }
    }

    // MARK: saving

    pub fn save_clip(self: &Arc<Self>) {
        {
            let mut last = self.last_save.lock().unwrap();
            if last.is_some_and(|t| t.elapsed() < Duration::from_millis(750)) {
                return;
            }
            *last = Some(Instant::now());
        }
        let Some(plan) = self.engine.snapshot() else {
            system::beep(&self.app);
            let text = if self.status().is_active() { "Nothing is buffered yet." } else { "Start buffering first." };
            self.toast(text, true);
            return;
        };
        let config = self.config();
        let dir = config.save_dir.clone();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            system::beep(&self.app);
            self.toast(format!("Can't create the clips folder: {e}"), true);
            return;
        }
        if let Err(e) = check_space(plan.estimated_file_bytes(AUDIO_BITRATE), &dir) {
            system::beep(&self.app);
            self.toast(e.to_string(), true);
            return;
        }
        let label = self.run.lock().unwrap().info.as_ref().map(|i| i.source_label.clone());
        let path = new_clip_path(&dir, label.as_deref(), &system::local_timestamp());

        self.saves_in_flight.fetch_add(1, Ordering::SeqCst);
        let _ = self.app.emit("status-changed", ());
        let this = self.clone();
        std::thread::Builder::new()
            .name("recordify-save".into())
            .spawn(move || {
                let result = write_clip(&plan, &path);
                drop(plan);
                this.saves_in_flight.fetch_sub(1, Ordering::SeqCst);
                match result {
                    Ok(()) => {
                        if config.play_sound_on_save {
                            system::play_sound(&this.app, "Glass");
                        }
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        this.toast(format!("Saved {name}"), false);
                        tray::flash_saved(&this.app);
                        let _ = this.app.emit("clips-changed", path.to_string_lossy().into_owned());
                        if config.youtube_auto_upload {
                            let duration = media::duration(&path);
                            let thumb = if config.youtube_upload_thumbnail {
                                // Thumbnail may not exist until the next list_clips; skip for now.
                                None
                            } else {
                                None
                            };
                            crate::youtube::auto_upload_saved_clip(
                                &this.app,
                                &path,
                                &name,
                                &config.youtube_upload_privacy,
                                &config.youtube_shorts_mode,
                                duration,
                                thumb,
                            );
                        }
                    }
                    Err(e) => {
                        system::beep(&this.app);
                        this.toast(e.message, true);
                    }
                }
                let _ = this.app.emit("status-changed", ());
            })
            .expect("spawn save thread");
    }

    // MARK: settings

    pub fn update_config(self: &Arc<Self>, new: AppConfig) -> Result<AppConfig, String> {
        let new = new.sanitized();
        let old = {
            let mut config = self.config.lock().unwrap();
            if *config == new {
                return Ok(new);
            }
            std::mem::replace(&mut *config, new.clone())
        };
        if let Err(e) = new.save(&self.config_path) {
            log::error!("saving settings failed: {e}");
        }
        if new.hotkey != old.hotkey {
            self.register_hotkey();
        }
        if new.save_dir != old.save_dir {
            let _ = std::fs::create_dir_all(&new.save_dir);
            self.allow_media_dir(&new.save_dir);
            let _ = self.app.emit("clips-changed", ());
        }
        if new.capture.capture_microphone && !old.capture.capture_microphone {
            std::thread::spawn(|| {
                if permissions::microphone() == PermissionState::NotDetermined {
                    permissions::request_microphone();
                }
            });
        }
        if self.status().is_active() && new.needs_capture_restart(&old) {
            self.run.lock().unwrap().retries = 0;
            self.schedule_restart(Duration::from_millis(400));
        }
        let _ = self.app.emit("status-changed", ());
        Ok(new)
    }

    pub fn pause_hotkey(&self) {
        #[cfg(windows)]
        {
            // Keep the WH_KEYBOARD_LL hook installed; just suppress firing while capturing.
            crate::hotkey_win::pause(true);
            self.hotkey_registered.store(false, Ordering::SeqCst);
            let _ = self.app.emit("status-changed", ());
            return;
        }
        #[cfg(not(windows))]
        {
            let shortcuts = self.app.global_shortcut();
            let _ = shortcuts.unregister_all();
            self.hotkey_registered.store(false, Ordering::SeqCst);
            let _ = self.app.emit("status-changed", ());
        }
    }

    pub fn register_hotkey(self: &Arc<Self>) {
        let hotkey = normalize_hotkey(&self.config().hotkey);

        #[cfg(windows)]
        {
            // echoclip-style WH_KEYBOARD_LL — works even when RegisterHotKey would fail
            // (already taken, F12, game focus, etc.).
            let weak = Arc::downgrade(self);
            crate::hotkey_win::start(Box::new(move || {
                if let Some(c) = weak.upgrade() {
                    c.save_clip();
                }
            }));
            let result = crate::hotkey_win::set(&hotkey);
            if let Err(e) = &result {
                log::warn!("couldn't register {hotkey}: {e}");
            }
            self.hotkey_registered.store(result.is_ok(), Ordering::SeqCst);
            tray::set_hotkey(&self.app, &hotkey);
            let _ = self.app.emit("status-changed", ());
            return;
        }

        #[cfg(not(windows))]
        {
            let shortcuts = self.app.global_shortcut();
            let _ = shortcuts.unregister_all();
            let weak = Arc::downgrade(self);
            let result = shortcuts.on_shortcut(hotkey.as_str(), move |_app, _shortcut, event| {
                if event.state == ShortcutState::Pressed {
                    if let Some(c) = weak.upgrade() {
                        c.save_clip();
                    }
                }
            });
            if let Err(e) = &result {
                log::warn!("couldn't register {hotkey}: {e}");
            }
            self.hotkey_registered.store(result.is_ok(), Ordering::SeqCst);
            tray::set_hotkey(&self.app, &hotkey);
            let _ = self.app.emit("status-changed", ());
        }
    }

    pub fn allow_media_dir(&self, dir: &Path) {
        if let Err(e) = self.app.asset_protocol_scope().allow_directory(dir, true) {
            log::warn!("asset scope: {e}");
        }
    }

    // MARK: system events

    /// Stops capture while the Mac sleeps or the screen is locked; ScreenCaptureKit has no
    /// displays to offer while locked.
    pub fn pause(&self, reason: &str) {
        if !self.run.lock().unwrap().wants_capture {
            return;
        }
        self.generation.fetch_add(1, Ordering::SeqCst);
        let _guard = self.capture_lock.lock().unwrap();
        self.engine.stop();
        self.run.lock().unwrap().info = None;
        self.set_status(Status::Waiting(reason.to_owned()));
    }

    /// Restarts capture after a pause, or after start attempts failed while the screen was locked.
    pub fn resume(self: &Arc<Self>) {
        {
            let mut run = self.run.lock().unwrap();
            if !run.wants_capture || matches!(run.status, Status::Recording | Status::Starting) {
                return;
            }
            run.retries = 0;
        }
        // Footage from before the pause is dropped on restart.
        self.schedule_restart(Duration::from_secs(2));
    }

    /// Stops capture and lets in-flight saves finish (bounded) before the app quits.
    pub fn shutdown(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.engine.stop();
        let deadline = Instant::now() + Duration::from_secs(15);
        while self.saves_in_flight.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    pub fn clips_dir(&self) -> PathBuf {
        self.config().save_dir
    }

    pub fn thumbnails_dir(&self) -> PathBuf {
        self.app.path().app_cache_dir().unwrap_or_else(|_| std::env::temp_dir()).join("thumbnails")
    }
}
