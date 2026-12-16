//! Per-app macOS audio listing and capture.
//!
//! - Listing combines `NSWorkspace.runningApplications`, visible desktop windows
//!   (`CGWindowListCopyWindowInfo`), and CoreAudio's process-object list
//!   (`kAudioHardwarePropertyProcessObjectList`, macOS 14.2+). That covers normal `.app` bundles
//!   as well as bundleless executables like `java` (Minecraft), Python, or Wine games.
//! - Capture runs a dedicated lightweight `SCStream` using
//!   `SCContentFilter(display:includingApplications:exceptingWindows:)` so the main video stream
//!   continues capturing the full display or chosen window without hiding any apps' windows.

use std::collections::{BTreeMap, HashMap, HashSet};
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
use objc2_core_graphics::{
    kCGWindowLayer, kCGWindowName, kCGWindowOwnerName, kCGWindowOwnerPID, CGMainDisplayID,
    CGWindowListCopyWindowInfo, CGWindowListOption,
};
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

// CoreAudio AudioObject FFI for detecting processes registered with CoreAudio and which ones
// are actively outputting audio (macOS 14.2+).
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
const K_CF_NUMBER_SINT64_TYPE: isize = 4;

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

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFArrayGetCount(array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
    fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;
    fn CFGetTypeID(cf: *const c_void) -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: *const c_void, the_type: isize, value_ptr: *mut c_void) -> u8;
    fn CFStringGetTypeID() -> usize;
}

extern "C" {
    fn proc_pidpath(pid: i32, buffer: *mut c_void, buffersize: u32) -> i32;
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

const DAEMON_EXES: &[&str] = &[
    "coreaudiod",
    "audiomxd",
    "systemsoundserverd",
    "avconferenced",
    "callservicesd",
    "mediaserverd",
    "bluetoothd",
    "airplayxpchelper",
    "controlcenter",
    "dock",
    "finder",
    "windowserver",
    "loginwindow",
    "spotlight",
    "notificationcenter",
    "screencaptureui",
    "universalcontrol",
    "systemuiserver",
    "siri",
    "sirittsd",
    "voicebankingd",
    "mediaremoted",
    "replayd",
];

const GENERIC_RUNTIMES: &[&str] = &[
    "java",
    "javaw",
    "python",
    "python3",
    "node",
    "electron",
    "wine",
    "wine64",
    "wine64-preloader",
    "wine-preloader",
];

struct AudioProcessSnapshot {
    active_pids: HashSet<i32>,
    active_bundles: HashSet<String>,
    all_pids: HashSet<i32>,
}

/// Returns processes registered with CoreAudio and which ones are actively outputting audio.
/// Gracefully returns empty sets on macOS versions prior to 14.2.
fn audio_processes() -> AudioProcessSnapshot {
    let mut active_pids = HashSet::new();
    let mut active_bundles = HashSet::new();
    let mut all_pids = HashSet::new();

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
        return AudioProcessSnapshot { active_pids, active_bundles, all_pids };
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
        return AudioProcessSnapshot { active_pids, active_bundles, all_pids };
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
            all_pids.insert(pid);
        }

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

        if pid > 0 {
            active_pids.insert(pid);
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
                    active_bundles.insert(lower);
                }
            }
        }
    }

    AudioProcessSnapshot { active_pids, active_bundles, all_pids }
}

fn exe_name_for_pid(pid: i32) -> Option<String> {
    if pid <= 0 {
        return None;
    }
    let mut buf = [0u8; 4096];
    let len = unsafe { proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if len <= 0 {
        return None;
    }
    let path = std::str::from_utf8(&buf[..len as usize]).ok()?;
    std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
}

fn cf_dict_i64(dict: *const c_void, key: &CFString) -> Option<i64> {
    unsafe {
        let val = CFDictionaryGetValue(dict, key as *const CFString as *const c_void);
        if val.is_null() || CFGetTypeID(val) != CFNumberGetTypeID() {
            return None;
        }
        let mut out = 0i64;
        (CFNumberGetValue(val, K_CF_NUMBER_SINT64_TYPE, (&mut out as *mut i64).cast()) != 0)
            .then_some(out)
    }
}

fn cf_dict_string(dict: *const c_void, key: &CFString) -> Option<String> {
    unsafe {
        let val = CFDictionaryGetValue(dict, key as *const CFString as *const c_void);
        if val.is_null() || CFGetTypeID(val) != CFStringGetTypeID() {
            return None;
        }
        let s = &*(val as *const CFString);
        let text = s.to_string();
        (!text.is_empty()).then_some(text)
    }
}

/// Returns `pid -> (owner_name, optional_window_title)` for visible layer-0 desktop windows.
fn desktop_windows_by_pid() -> HashMap<i32, (Option<String>, Option<String>)> {
    let mut map: HashMap<i32, (Option<String>, Option<String>)> = HashMap::new();
    let opts = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(list) = CGWindowListCopyWindowInfo(opts, 0) else {
        return map;
    };
    let array = (&*list as *const objc2_core_foundation::CFArray) as *const c_void;
    let count = unsafe { CFArrayGetCount(array) };
    for i in 0..count {
        let dict = unsafe { CFArrayGetValueAtIndex(array, i) };
        if dict.is_null() {
            continue;
        }
        let layer = unsafe { cf_dict_i64(dict, kCGWindowLayer) }.unwrap_or(-1);
        if layer != 0 {
            continue;
        }
        let Some(pid) = (unsafe { cf_dict_i64(dict, kCGWindowOwnerPID) }).and_then(|p| i32::try_from(p).ok()) else {
            continue;
        };
        if pid <= 0 {
            continue;
        }
        let owner = unsafe { cf_dict_string(dict, kCGWindowOwnerName) };
        let title = unsafe { cf_dict_string(dict, kCGWindowName) };
        map.entry(pid)
            .and_modify(|entry| {
                if entry.0.is_none() {
                    entry.0 = owner.clone();
                }
                if entry.1.is_none() {
                    entry.1 = title.clone();
                }
            })
            .or_insert((owner, title));
    }
    map
}

fn stable_app_id(bundle: Option<&str>, pid: i32, fallback_name: Option<&str>) -> Option<String> {
    if let Some(b) = bundle.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(b.to_ascii_lowercase());
    }
    if let Some(exe) = exe_name_for_pid(pid) {
        return Some(format!("exec:{}", exe.to_ascii_lowercase()));
    }
    fallback_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|n| format!("name:{}", n.to_ascii_lowercase()))
}

fn display_name_for(base_name: &str, exe: Option<&str>, window_title: Option<&str>) -> String {
    let base_lower = base_name.to_ascii_lowercase();
    let exe_lower = exe.map(|e| e.to_ascii_lowercase()).unwrap_or_default();
    let is_generic = GENERIC_RUNTIMES.contains(&base_lower.as_str())
        || GENERIC_RUNTIMES.contains(&exe_lower.as_str());
    if is_generic {
        if let Some(title) = window_title.map(str::trim).filter(|t| !t.is_empty()) {
            let short_title: String = title.chars().take(40).collect();
            let runtime = exe.unwrap_or(base_name);
            return format!("{short_title} ({runtime})");
        }
    }
    base_name.to_owned()
}

/// Lists running macOS apps (including bundleless executables like `java` / Minecraft)
/// selectable for per-app audio capture.
pub fn list_audio_apps() -> Result<Vec<AudioAppOption>, CaptureError> {
    let self_pid = std::process::id() as i32;
    let audio = audio_processes();
    let windows = desktop_windows_by_pid();
    let workspace = NSWorkspace::sharedWorkspace();
    let running = workspace.runningApplications();

    // id -> (display_name, active)
    let mut apps: BTreeMap<String, (String, bool)> = BTreeMap::new();
    let mut seen_pids: HashSet<i32> = HashSet::new();

    // 1. Applications known to NSWorkspace (both .app bundles and GUI-attached executables like java).
    for app in running.iter() {
        let pid = app.processIdentifier();
        if pid <= 0 || pid == self_pid {
            continue;
        }
        seen_pids.insert(pid);

        let bundle = app
            .bundleIdentifier()
            .map(|b| b.to_string())
            .filter(|s| !s.is_empty());
        let localized = app
            .localizedName()
            .map(|n| n.to_string())
            .filter(|n| !n.is_empty());
        let exe = exe_name_for_pid(pid);
        let win_info = windows.get(&pid);
        let win_title = win_info.and_then(|(_, t)| t.as_deref());

        let Some(id) = stable_app_id(bundle.as_deref(), pid, localized.as_deref()) else {
            continue;
        };

        let is_regular = app.activationPolicy() == NSApplicationActivationPolicy::Regular;
        let has_window = win_info.is_some();
        let has_audio_client = audio.all_pids.contains(&pid);
        let is_active = audio.active_pids.contains(&pid)
            || bundle.as_deref().is_some_and(|b| {
                let lower = b.to_ascii_lowercase();
                let prefix = format!("{lower}.");
                audio.active_bundles.contains(&lower)
                    || audio.active_bundles.iter().any(|ab| ab.starts_with(&prefix))
            });

        let is_noise_bundle = NOISE_BUNDLES.contains(&id.as_str());
        let is_daemon_exe = exe
            .as_deref()
            .is_some_and(|e| DAEMON_EXES.contains(&e.to_ascii_lowercase().as_str()));

        if !is_active && (is_noise_bundle || is_daemon_exe || (!is_regular && !has_window && !has_audio_client)) {
            continue;
        }

        let base_name = localized
            .or_else(|| win_info.and_then(|(o, _)| o.clone()))
            .or_else(|| exe.clone())
            .unwrap_or_else(|| id.clone());
        let name = display_name_for(&base_name, exe.as_deref(), win_title);

        apps.entry(id)
            .and_modify(|entry| {
                entry.1 |= is_active;
                if win_title.is_some() && GENERIC_RUNTIMES.contains(&entry.0.to_ascii_lowercase().as_str()) {
                    entry.0 = name.clone();
                }
            })
            .or_insert((name, is_active));
    }

    // 2. Processes with visible windows or CoreAudio sessions not listed in NSWorkspace
    //    (e.g., direct CLI `java` Minecraft launches or background audio processes).
    let extra_pids: HashSet<i32> = windows
        .keys()
        .chain(audio.all_pids.iter())
        .copied()
        .filter(|&pid| pid > 0 && pid != self_pid && !seen_pids.contains(&pid))
        .collect();

    for pid in extra_pids {
        let Some(exe) = exe_name_for_pid(pid) else { continue };
        let exe_lower = exe.to_ascii_lowercase();
        let is_active = audio.active_pids.contains(&pid);
        if !is_active && DAEMON_EXES.contains(&exe_lower.as_str()) {
            continue;
        }
        let win_info = windows.get(&pid);
        let win_owner = win_info.and_then(|(o, _)| o.as_deref());
        let win_title = win_info.and_then(|(_, t)| t.as_deref());
        let id = format!("exec:{exe_lower}");
        let base_name = win_owner.unwrap_or(&exe);
        let name = display_name_for(base_name, Some(&exe), win_title);

        apps.entry(id)
            .and_modify(|entry| {
                entry.1 |= is_active;
                if win_title.is_some() && GENERIC_RUNTIMES.contains(&entry.0.to_ascii_lowercase().as_str()) {
                    entry.0 = name.clone();
                }
            })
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
    if bundle_lower.is_empty() {
        return false;
    }
    if wanted.contains(bundle_lower) {
        return true;
    }
    wanted
        .iter()
        .any(|w| bundle_lower.starts_with(w) && bundle_lower.as_bytes().get(w.len()) == Some(&b'.'))
}

fn app_matches(bundle_lower: &str, app_name_lower: &str, exe_lower: Option<&str>, wanted: &HashSet<String>) -> bool {
    if bundle_matches(bundle_lower, wanted) {
        return true;
    }
    if let Some(exe) = exe_lower {
        if !exe.is_empty() && (wanted.contains(&format!("exec:{exe}")) || wanted.contains(exe)) {
            return true;
        }
    }
    !app_name_lower.is_empty() && wanted.contains(&format!("name:{app_name_lower}"))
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
                // Collect SCRunningApplications from both `content.applications()` and
                // `content.windows().owningApplication()` (deduped by PID) so bundleless
                // executables like `java` are never missed.
                let mut by_pid: BTreeMap<i32, Retained<SCRunningApplication>> = BTreeMap::new();
                for app in unsafe { content.applications() }.iter() {
                    if !is_own(&app) {
                        by_pid.entry(unsafe { app.processID() }).or_insert(app);
                    }
                }
                for win in unsafe { content.windows() }.iter() {
                    if let Some(app) = unsafe { win.owningApplication() } {
                        if !is_own(&app) {
                            by_pid.entry(unsafe { app.processID() }).or_insert(app);
                        }
                    }
                }

                let mut matching: Vec<Retained<SCRunningApplication>> = Vec::new();
                let mut pids: Vec<i32> = Vec::new();
                for (pid, app) in by_pid {
                    let bundle = unsafe { app.bundleIdentifier() }.to_string().to_ascii_lowercase();
                    let name = unsafe { app.applicationName() }.to_string().to_ascii_lowercase();
                    let exe = exe_name_for_pid(pid).map(|e| e.to_ascii_lowercase());
                    if app_matches(&bundle, &name, exe.as_deref(), &wanted) {
                        pids.push(pid);
                        matching.push(app);
                    }
                }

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
    fn app_matches_bundleless_java_by_exec() {
        let wanted: HashSet<String> = ["exec:java".into()].into();
        assert!(app_matches("", "java", Some("java"), &wanted));
        assert!(!app_matches("", "safari", Some("safari"), &wanted));
    }

    #[test]
    fn display_name_uses_window_title_for_generic_runtimes() {
        assert_eq!(
            display_name_for("java", Some("java"), Some("Minecraft 1.21.4")),
            "Minecraft 1.21.4 (java)"
        );
        assert_eq!(
            display_name_for("Discord", Some("Discord"), Some("#general - Discord")),
            "Discord"
        );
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
