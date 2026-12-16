//! Per-app macOS audio listing and capture.
//!
//! - Listing combines `NSWorkspace.runningApplications` with CoreAudio's process-object list
//!   (`kAudioHardwarePropertyProcessObjectList`, macOS 14.2+) so currently playing apps show an
//!   active badge.
//! - Capture runs a dedicated lightweight `SCStream` using
//!   `SCContentFilter(display:includingApplications:exceptingWindows:)` so the main video stream
//!   continues capturing the full display or chosen window without hiding any apps' windows.

use std::collections::{BTreeMap, HashSet};
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass};
use objc2_app_kit::{NSApplicationActivationPolicy, NSWorkspace};
use objc2_core_foundation::{CFRetained, CFString};
use objc2_core_graphics::CGMainDisplayID;
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol, NSString};
use objc2_screen_capture_kit::{
    SCContentFilter, SCRunningApplication, SCStream, SCStreamConfiguration, SCStreamDelegate,
    SCStreamOutput, SCStreamOutputType, SCWindow,
};
use recordify_core::{AudioAppOption, AudioSource, CaptureError};

use crate::capture::Shared;
use crate::error;
use crate::sources::{is_own, shareable_content};

// CoreAudio AudioObject FFI for detecting which processes are currently outputting audio (macOS 14.2+).
type AudioObjectID = u32;
type OSStatus = i32;

#[repr(C)]
struct AudioObjectPropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

const AUDIO_OBJECT_SYSTEM: AudioObjectID = 1;
const SCOPE_GLOBAL: u32 = u32::from_be_bytes(*b"glob");
const ELEMENT_MAIN: u32 = 0;
const PROP_PROCESS_OBJECT_LIST: u32 = u32::from_be_bytes(*b"prs#");
const PROP_PROCESS_PID: u32 = u32::from_be_bytes(*b"ppid");
const PROP_PROCESS_BUNDLE_ID: u32 = u32::from_be_bytes(*b"pbid");
const PROP_PROCESS_IS_RUNNING_OUTPUT: u32 = u32::from_be_bytes(*b"piro");

#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectGetPropertyDataSize(
        object_id: AudioObjectID,
        address: *const AudioObjectPropertyAddress,
        qualifier_data_size: u32,
        qualifier_data: *const c_void,
        out_data_size: *mut u32,
    ) -> OSStatus;

    fn AudioObjectGetPropertyData(
        object_id: AudioObjectID,
        address: *const AudioObjectPropertyAddress,
        qualifier_data_size: u32,
        qualifier_data: *const c_void,
        io_data_size: *mut u32,
        out_data: *mut c_void,
    ) -> OSStatus;
}

const NOISE_BUNDLES: &[&str] = &[
    "com.apple.finder",
    "com.apple.dock",
    "com.apple.controlcenter",
    "com.apple.notificationcenterui",
    "com.apple.windowmanager",
    "com.apple.systemuiserver",
    "com.apple.spotlight",
    "com.apple.loginwindow",
    "com.apple.screencaptureui",
];

/// Returns `(active_pids, active_bundle_ids_lowercase)` for processes currently outputting audio.
/// Gracefully returns empty sets on macOS versions prior to 14.2.
fn active_audio_processes() -> (HashSet<i32>, HashSet<String>) {
    let mut pids = HashSet::new();
    let mut bundles = HashSet::new();

    let list_addr = AudioObjectPropertyAddress {
        selector: PROP_PROCESS_OBJECT_LIST,
        scope: SCOPE_GLOBAL,
        element: ELEMENT_MAIN,
    };
    let mut size: u32 = 0;
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            AUDIO_OBJECT_SYSTEM,
            &list_addr,
            0,
            ptr::null(),
            &mut size,
        )
    };
    if status != 0 || size == 0 {
        return (pids, bundles);
    }

    let count = (size as usize) / std::mem::size_of::<AudioObjectID>();
    let mut objects = vec![0 as AudioObjectID; count];
    let status = unsafe {
        AudioObjectGetPropertyData(
            AUDIO_OBJECT_SYSTEM,
            &list_addr,
            0,
            ptr::null(),
            &mut size,
            objects.as_mut_ptr().cast(),
        )
    };
    if status != 0 {
        return (pids, bundles);
    }
    objects.truncate((size as usize) / std::mem::size_of::<AudioObjectID>());

    let running_addr = AudioObjectPropertyAddress {
        selector: PROP_PROCESS_IS_RUNNING_OUTPUT,
        scope: SCOPE_GLOBAL,
        element: ELEMENT_MAIN,
    };
    let pid_addr = AudioObjectPropertyAddress {
        selector: PROP_PROCESS_PID,
        scope: SCOPE_GLOBAL,
        element: ELEMENT_MAIN,
    };
    let bundle_addr = AudioObjectPropertyAddress {
        selector: PROP_PROCESS_BUNDLE_ID,
        scope: SCOPE_GLOBAL,
        element: ELEMENT_MAIN,
    };

    for obj in objects {
        let mut running: u32 = 0;
        let mut running_size = std::mem::size_of::<u32>() as u32;
        let st = unsafe {
            AudioObjectGetPropertyData(
                obj,
                &running_addr,
                0,
                ptr::null(),
                &mut running_size,
                (&mut running as *mut u32).cast(),
            )
        };
        if st != 0 || running == 0 {
            continue;
        }

        let mut pid: i32 = 0;
        let mut pid_size = std::mem::size_of::<i32>() as u32;
        if unsafe {
            AudioObjectGetPropertyData(
                obj,
                &pid_addr,
                0,
                ptr::null(),
                &mut pid_size,
                (&mut pid as *mut i32).cast(),
            )
        } == 0
            && pid > 0
        {
            pids.insert(pid);
        }

        let mut cf_str: *const CFString = ptr::null();
        let mut cf_size = std::mem::size_of::<*const CFString>() as u32;
        if unsafe {
            AudioObjectGetPropertyData(
                obj,
                &bundle_addr,
                0,
                ptr::null(),
                &mut cf_size,
                (&mut cf_str as *mut *const CFString).cast(),
            )
        } == 0
        {
            if let Some(nn) = NonNull::new(cf_str as *mut CFString) {
                let s = unsafe { CFRetained::from_raw(nn) };
                let lower = s.to_string().to_ascii_lowercase();
                if !lower.is_empty() {
                    bundles.insert(lower);
                }
            }
        }
    }

    (pids, bundles)
}

/// Lists running macOS apps selectable for per-app audio capture.
pub fn list_audio_apps() -> Result<Vec<AudioAppOption>, CaptureError> {
    let self_pid = std::process::id() as i32;
    let (active_pids, active_bundles) = active_audio_processes();
    let workspace = NSWorkspace::sharedWorkspace();
    let running = workspace.runningApplications();

    // id (lowercase bundle identifier) -> (display_name, active)
    let mut apps: BTreeMap<String, (String, bool)> = BTreeMap::new();

    for app in running.iter() {
        let pid = app.processIdentifier();
        if pid <= 0 || pid == self_pid {
            continue;
        }
        let Some(bundle) = app.bundleIdentifier() else { continue };
        let id = bundle.to_string().to_ascii_lowercase();
        if id.is_empty() {
            continue;
        }
        let name = app
            .localizedName()
            .map(|n| n.to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| id.clone());

        let is_regular = app.activationPolicy() == NSApplicationActivationPolicy::Regular;
        let prefix = format!("{id}.");
        let is_active = active_pids.contains(&pid)
            || active_bundles.contains(&id)
            || active_bundles.iter().any(|b| b.starts_with(&prefix));

        if !is_active && (!is_regular || NOISE_BUNDLES.contains(&id.as_str())) {
            continue;
        }

        apps.entry(id)
            .and_modify(|entry| entry.1 |= is_active)
            .or_insert((name, is_active));
    }

    let mut out: Vec<AudioAppOption> = apps
        .into_iter()
        .map(|(id, (name, active))| AudioAppOption { id, name, active })
        .collect();
    out.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(out)
}

fn bundle_matches(bundle_lower: &str, wanted: &HashSet<String>) -> bool {
    if wanted.contains(bundle_lower) {
        return true;
    }
    wanted
        .iter()
        .any(|w| bundle_lower.starts_with(w) && bundle_lower.as_bytes().get(w.len()) == Some(&b'.'))
}

struct AppHandlerIvars {
    shared: Arc<Shared>,
    alive: Arc<AtomicBool>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "RecordifyAppAudioHandler"]
    #[ivars = AppHandlerIvars]
    struct AppAudioHandler;

    unsafe impl NSObjectProtocol for AppAudioHandler {}

    unsafe impl SCStreamOutput for AppAudioHandler {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn stream_did_output(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            if !unsafe { sample.is_valid() } {
                return;
            }
            if kind == SCStreamOutputType::Audio {
                self.ivars().shared.handle_audio(sample, AudioSource::System);
            }
        }
    }

    unsafe impl SCStreamDelegate for AppAudioHandler {
        #[unsafe(method(stream:didStopWithError:))]
        fn stream_did_stop(&self, _stream: &SCStream, error: &NSError) {
            log::warn!("per-app audio stream stopped: {}", error::from_ns(error));
            self.ivars().alive.store(false, Ordering::SeqCst);
        }
    }
);

impl AppAudioHandler {
    fn new(shared: Arc<Shared>, alive: Arc<AtomicBool>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(AppHandlerIvars { shared, alive });
        unsafe { msg_send![super(this), init] }
    }
}

struct ActiveAppStream {
    stream: Retained<SCStream>,
    _handler: Retained<AppAudioHandler>,
    _queues: Vec<DispatchRetained<DispatchQueue>>,
    alive: Arc<AtomicBool>,
}

fn wait_completion(start: impl FnOnce(&block2::DynBlock<dyn Fn(*mut NSError)>)) -> Result<(), CaptureError> {
    let (tx, rx) = mpsc::sync_channel(1);
    let block = RcBlock::new(move |err: *mut NSError| {
        let res = if err.is_null() {
            Ok(())
        } else {
            Err(error::from_ptr(err, "Per-app audio capture failed."))
        };
        let _ = tx.send(res);
    });
    start(&block);
    rx.recv_timeout(Duration::from_secs(10))
        .map_err(|_| CaptureError::new("ScreenCaptureKit app-audio stream timed out."))?
}

fn stop_app_stream(active: ActiveAppStream) {
    if active.alive.swap(false, Ordering::SeqCst) {
        if let Err(e) = wait_completion(|done| unsafe {
            active.stream.stopCaptureWithCompletionHandler(Some(done))
        }) {
            log::warn!("stop per-app audio stream failed: {e}");
        }
    }
}

fn start_app_stream(
    filter: &SCContentFilter,
    shared: Arc<Shared>,
) -> Result<ActiveAppStream, CaptureError> {
    let config = unsafe { SCStreamConfiguration::new() };
    unsafe {
        // Minimal 1 fps dummy video so SCStream stays lightweight while delivering 48 kHz stereo audio.
        config.setWidth(64);
        config.setHeight(64);
        config.setMinimumFrameInterval(CMTime::new(1, 1));
        config.setQueueDepth(3);
        config.setShowsCursor(false);
        config.setCapturesAudio(true);
        config.setSampleRate(48_000);
        config.setChannelCount(2);
        config.setExcludesCurrentProcessAudio(true);
        config.setCaptureMicrophone(false);
        config.setStreamName(Some(&NSString::from_str("Recordify App Audio")));
    }

    let alive = Arc::new(AtomicBool::new(false));
    let handler = AppAudioHandler::new(shared, alive.clone());
    let delegate = ProtocolObject::<dyn SCStreamDelegate>::from_ref(&*handler);
    let output = ProtocolObject::<dyn SCStreamOutput>::from_ref(&*handler);
    let stream = unsafe {
        SCStream::initWithFilter_configuration_delegate(
            SCStream::alloc(),
            filter,
            &config,
            Some(delegate),
        )
    };

    let mut queues = Vec::new();
    for (kind, label) in [
        (SCStreamOutputType::Audio, "recordify.capture.app_audio"),
        (SCStreamOutputType::Screen, "recordify.capture.app_audio_noop"),
    ] {
        let queue = DispatchQueue::new(label, None);
        unsafe { stream.addStreamOutput_type_sampleHandlerQueue_error(output, kind, Some(&queue)) }
            .map_err(|e| error::from_ns(&e))?;
        queues.push(queue);
    }

    alive.store(true, Ordering::SeqCst);
    if let Err(e) = wait_completion(|done| unsafe {
        stream.startCaptureWithCompletionHandler(Some(done))
    }) {
        alive.store(false, Ordering::SeqCst);
        return Err(e);
    }

    Ok(ActiveAppStream {
        stream,
        _handler: handler,
        _queues: queues,
        alive,
    })
}

/// Manages a background supervisor that keeps an audio-only `SCStream` synced with the selected apps.
pub(crate) struct AppAudioCapture {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl AppAudioCapture {
    pub(crate) fn start(shared: Arc<Shared>, selected_apps: Vec<String>) -> Self {
        let wanted: HashSet<String> = selected_apps
            .into_iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_t = stop.clone();

        log::info!("audio: macOS per-app audio supervisor watching {:?}", wanted);
        let thread = std::thread::Builder::new()
            .name("recordify-macos-app-audio".into())
            .spawn(move || run_supervisor(shared, stop_t, wanted))
            .ok();

        Self { stop, thread }
    }

    pub(crate) fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for AppAudioCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run_supervisor(shared: Arc<Shared>, stop: Arc<AtomicBool>, wanted: HashSet<String>) {
    let mut active: Option<ActiveAppStream> = None;
    let mut current_pids: Vec<i32> = Vec::new();

    while !stop.load(Ordering::SeqCst) {
        // Drop stream if ScreenCaptureKit stopped it externally.
        if active.as_ref().is_some_and(|a| !a.alive.load(Ordering::SeqCst)) {
            active = None;
            current_pids.clear();
        }

        if let Ok(content) = shareable_content() {
            let displays = unsafe { content.displays() };
            let main_id = CGMainDisplayID();
            let display = displays
                .iter()
                .find(|d| unsafe { d.displayID() } == main_id)
                .or_else(|| displays.iter().next());

            if let Some(display) = display {
                let matching: Vec<Retained<SCRunningApplication>> = unsafe { content.applications() }
                    .iter()
                    .filter(|a| {
                        if is_own(a) {
                            return false;
                        }
                        let bundle = unsafe { a.bundleIdentifier() }.to_string().to_ascii_lowercase();
                        !bundle.is_empty() && bundle_matches(&bundle, &wanted)
                    })
                    .collect();

                let mut pids: Vec<i32> = matching.iter().map(|a| unsafe { a.processID() }).collect();
                pids.sort_unstable();
                pids.dedup();

                if pids.is_empty() {
                    if let Some(old) = active.take() {
                        log::info!("audio: selected macOS apps closed; pausing per-app audio stream");
                        stop_app_stream(old);
                        current_pids.clear();
                    }
                } else if active.is_none() || pids != current_pids {
                    let apps_arr = NSArray::from_retained_slice(&matching);
                    let no_windows = NSArray::<SCWindow>::new();
                    let filter = unsafe {
                        SCContentFilter::initWithDisplay_includingApplications_exceptingWindows(
                            SCContentFilter::alloc(),
                            &display,
                            &apps_arr,
                            &no_windows,
                        )
                    };

                    if let Some(ref stream) = active {
                        match wait_completion(|done| unsafe {
                            stream.stream.updateContentFilter_completionHandler(&filter, Some(done))
                        }) {
                            Ok(()) => {
                                log::info!("audio: updated macOS per-app filter ({} app(s))", pids.len());
                                current_pids = pids;
                            }
                            Err(e) => {
                                log::warn!("audio: updateContentFilter failed ({e}); restarting app-audio stream");
                                if let Some(old) = active.take() {
                                    stop_app_stream(old);
                                }
                                current_pids.clear();
                            }
                        }
                    } else {
                        match start_app_stream(&filter, shared.clone()) {
                            Ok(started) => {
                                log::info!("audio: started macOS per-app audio stream ({} app(s))", pids.len());
                                active = Some(started);
                                current_pids = pids;
                            }
                            Err(e) => {
                                log::warn!("audio: failed to start macOS per-app audio stream: {e}");
                            }
                        }
                    }
                }
            }
        }

        for _ in 0..15 {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    if let Some(old) = active.take() {
        stop_app_stream(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_matches_exact_and_helper_prefixes() {
        let wanted: HashSet<String> = ["com.google.chrome".into(), "com.spotify.client".into()].into();
        assert!(bundle_matches("com.google.chrome", &wanted));
        assert!(bundle_matches("com.google.chrome.helper.renderer", &wanted));
        assert!(!bundle_matches("com.google.chromecanary", &wanted));
        assert!(bundle_matches("com.spotify.client", &wanted));
    }

    #[test]
    fn lists_running_macos_audio_apps() {
        let apps = list_audio_apps().expect("list_audio_apps should succeed on macOS");
        assert!(apps.iter().all(|a| !a.id.is_empty() && !a.name.is_empty()));
        // Verify sorted order: active apps first.
        let seen_inactive = apps.iter().skip_while(|a| a.active).any(|a| a.active);
        assert!(!seen_inactive, "active apps should sort before inactive apps");
    }
}
