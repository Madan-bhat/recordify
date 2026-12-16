//! Per-app Windows audio capture using WASAPI Process Loopback (Windows 10 2004+).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use recordify_core::{AudioAppOption, CaptureError, CaptureEvent, PcmChunk, CHANNELS, SAMPLE_RATE};
use windows::core::{implement, Interface, HRESULT, PCWSTR, PROPVARIANT, PWSTR};
use windows::Win32::Foundation::{BOOL, CloseHandle, HANDLE, HWND, LPARAM, MAX_PATH, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    eRender, ActivateAudioInterfaceAsync, AudioSessionStateActive,
    IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
    IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, DEVICE_STATE_ACTIVE,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    WAVEFORMATEX,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    CreateEventW, OpenProcess, QueryFullProcessImageNameW, SetEvent, WaitForSingleObject,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
};

use super::audio::StreamClock;
use super::capture::Shared;

const NS100_PER_SEC: i64 = 10_000_000;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 0x0003;
const VT_BLOB: u16 = 65;

const SHELL_NOISE: &[&str] = &[
    "explorer.exe",
    "applicationframehost.exe",
    "textinputhost.exe",
    "shellexperiencehost.exe",
    "searchhost.exe",
    "startmenuexperiencehost.exe",
    "lockapp.exe",
    "systemsettings.exe",
    "taskmgr.exe",
];

/// Lists running applications that can be selected for per-app audio capture.
/// Combines active/inactive WASAPI audio sessions with visible desktop windows so games/apps
/// that are currently quiet can still be selected before audio starts.
pub fn list_audio_apps() -> Result<Vec<AudioAppOption>, CaptureError> {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let self_pid = std::process::id();
    // id (lowercase exe) -> (display_name, active_audio)
    let mut apps: BTreeMap<String, (String, bool)> = BTreeMap::new();

    // 1. Audio sessions on all active render devices.
    unsafe {
        if let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) {
            if let Ok(coll) = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) {
                for i in 0..coll.GetCount().unwrap_or(0) {
                    let Ok(dev) = coll.Item(i) else { continue };
                    let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
                    let Ok(list) = mgr.GetSessionEnumerator() else { continue };
                    for j in 0..list.GetCount().unwrap_or(0) {
                        let Ok(ctl) = list.GetSession(j) else { continue };
                        let active = ctl.GetState().ok() == Some(AudioSessionStateActive);
                        let Ok(c2) = ctl.cast::<IAudioSessionControl2>() else { continue };
                        let Ok(pid) = c2.GetProcessId() else { continue };
                        if pid == 0 || pid == self_pid {
                            continue;
                        }
                        let Some(exe) = exe_name_for_pid(pid) else { continue };
                        let id = exe.to_ascii_lowercase();
                        let name = friendly_app_name(&id);
                        apps.entry(id)
                            .and_modify(|e| e.1 |= active)
                            .or_insert((name, active));
                    }
                }
            }
        }
    }

    // 2. Visible top-level windows (so silent games/apps can be pre-selected, and
    //    generic runtimes like java/javaw show their window title, e.g. Minecraft).
    let mut win_entries = Vec::<(u32, String)>::new();
    let _ = unsafe {
        EnumWindows(
            Some(collect_window_pids),
            LPARAM(&mut win_entries as *mut Vec<(u32, String)> as isize),
        )
    };
    let mut title_by_id: HashMap<String, String> = HashMap::new();
    for (pid, title) in win_entries {
        if pid == 0 || pid == self_pid {
            continue;
        }
        let Some(exe) = exe_name_for_pid(pid) else { continue };
        let id = exe.to_ascii_lowercase();
        if SHELL_NOISE.contains(&id.as_str()) {
            continue;
        }
        if !title.is_empty() {
            title_by_id.entry(id.clone()).or_insert(title);
        }
        let name = friendly_app_name(&id);
        apps.entry(id).or_insert((name, false));
    }

    for (id, (name, _)) in apps.iter_mut() {
        if matches!(id.as_str(), "java.exe" | "javaw.exe" | "python.exe" | "pythonw.exe") {
            if let Some(title) = title_by_id.get(id) {
                let short: String = title.chars().take(40).collect();
                *name = format!("{short} ({name})");
            }
        }
    }

    let mut out: Vec<AudioAppOption> = apps
        .into_iter()
        .map(|(id, (name, active))| AudioAppOption { id, name, active })
        .collect();
    out.sort_by(|a, b| b.active.cmp(&a.active).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(out)
}

unsafe extern "system" fn collect_window_pids(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let entries = &mut *(lparam.0 as *mut Vec<(u32, String)>);
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }
    let mut title = [0u16; 128];
    let len = GetWindowTextW(hwnd, &mut title);
    if len <= 0 {
        return BOOL(1);
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid != 0 {
        let text = String::from_utf16_lossy(&title[..len as usize]).trim().to_owned();
        entries.push((pid, text));
    }
    BOOL(1)
}

/// Spawns a supervisor thread that captures audio only from the selected app IDs (lowercase exe names).
/// Handles multi-process apps (Chrome/Discord/Electron) by attaching to root PIDs with
/// `PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE`, and automatically picks up apps launched
/// after capture starts.
pub fn spawn_apps(
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    selected_apps: Vec<String>,
) -> Result<(), CaptureError> {
    let wanted: HashSet<String> = selected_apps
        .into_iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if wanted.is_empty() {
        return Ok(());
    }

    log::info!("audio: per-app loopback supervisor watching {:?}", wanted);
    std::thread::Builder::new()
        .name("recordify-audio-apps".into())
        .spawn(move || run_supervisor(shared, stop, wanted))
        .map_err(|e| CaptureError::new(format!("Couldn't start per-app audio supervisor: {e}")))?;
    Ok(())
}

fn run_supervisor(shared: Arc<Mutex<Shared>>, stop: Arc<AtomicBool>, wanted: HashSet<String>) {
    let self_pid = std::process::id();
    let mut active: HashMap<u32, Arc<AtomicBool>> = HashMap::new();
    let mut failed_pids: HashSet<u32> = HashSet::new();
    let mut warned_unsupported = false;

    while !stop.load(Ordering::SeqCst) {
        let procs = snapshot_processes();
        let alive: HashSet<u32> = procs.iter().map(|p| p.0).collect();

        // Clean up exited processes.
        active.retain(|pid, child_stop| {
            if !alive.contains(pid) {
                child_stop.store(true, Ordering::SeqCst);
                false
            } else {
                true
            }
        });
        failed_pids.retain(|pid| alive.contains(pid));

        // Map pid -> exe_lower so we only attach to root processes of each wanted app
        // (avoids double-capturing child processes already covered by INCLUDE_TARGET_PROCESS_TREE).
        let exe_by_pid: HashMap<u32, &str> = procs.iter().map(|(pid, _, exe)| (*pid, exe.as_str())).collect();

        for (pid, ppid, exe) in &procs {
            if *pid == 0 || *pid == self_pid || !wanted.contains(exe) {
                continue;
            }
            if exe_by_pid.get(ppid).is_some_and(|parent_exe| *parent_exe == exe.as_str()) {
                continue;
            }
            if active.contains_key(pid) || failed_pids.contains(pid) {
                continue;
            }

            let pid_val = *pid;
            let exe_name = exe.clone();
            let child_stop = Arc::new(AtomicBool::new(false));
            let child_stop_t = child_stop.clone();
            let outer_stop_t = stop.clone();
            let shared_t = shared.clone();
            let warn_flag = !warned_unsupported;

            active.insert(pid_val, child_stop);
            let spawn_res = std::thread::Builder::new()
                .name(format!("recordify-audio-pid-{pid_val}"))
                .spawn(move || {
                    if let Err(e) =
                        run_process_loopback(pid_val, &exe_name, shared_t.clone(), outer_stop_t, child_stop_t)
                    {
                        log::warn!("audio: process loopback failed for {exe_name} (pid {pid_val}): {e}");
                        if warn_flag {
                            if let Ok(guard) = shared_t.lock() {
                                if let Some(handler) = guard.handler.clone() {
                                    handler(CaptureEvent::Warning(format!(
                                        "Per-app audio for {exe_name} couldn't start (needs Windows 10 2004+): {e}"
                                    )));
                                }
                            }
                        }
                    }
                });
            if spawn_res.is_err() {
                active.remove(&pid_val);
                failed_pids.insert(pid_val);
            } else {
                warned_unsupported = true;
            }
        }

        for _ in 0..15 {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    for (_, child_stop) in active {
        child_stop.store(true, Ordering::SeqCst);
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct LoopbackHandler {
    event: isize,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for LoopbackHandler_Impl {
    fn ActivateCompleted(
        &self,
        _activateoperation: Option<&IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let _ = unsafe { SetEvent(HANDLE(self.event as *mut _)) };
        Ok(())
    }
}

fn activate_process_loopback(pid: u32) -> Result<IAudioClient, CaptureError> {
    unsafe {
        let ev = CreateEventW(None, false, false, PCWSTR::null())
            .map_err(|e| CaptureError::new(format!("CreateEventW failed: {e}")))?;
        let handler: IActivateAudioInterfaceCompletionHandler =
            LoopbackHandler { event: ev.0 as isize }.into();

        let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };
        let raw_pv = windows::core::imp::PROPVARIANT {
            Anonymous: windows::core::imp::PROPVARIANT_0 {
                Anonymous: windows::core::imp::PROPVARIANT_0_0 {
                    vt: VT_BLOB,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: windows::core::imp::PROPVARIANT_0_0_0 {
                        blob: windows::core::imp::BLOB {
                            cbSize: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                            pBlobData: (&mut params as *mut AUDIOCLIENT_ACTIVATION_PARAMS).cast(),
                        },
                    },
                },
            },
        };
        // Stack-backed blob: prevent PropVariantClear from freeing `params`.
        let pv = ManuallyDrop::new(PROPVARIANT::from_raw(raw_pv));

        let op = match ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*pv as *const PROPVARIANT),
            &handler,
        ) {
            Ok(op) => op,
            Err(e) => {
                let _ = CloseHandle(ev);
                return Err(CaptureError::new(format!("ActivateAudioInterfaceAsync: {e}")));
            }
        };

        let waited = WaitForSingleObject(ev, 5_000);
        let _ = CloseHandle(ev);
        if waited != WAIT_OBJECT_0 {
            return Err(CaptureError::new("Timed out activating process loopback"));
        }

        let mut hr = HRESULT(0);
        let mut unk = None;
        op.GetActivateResult(&mut hr, &mut unk)
            .map_err(|e| CaptureError::new(format!("GetActivateResult: {e}")))?;
        hr.ok()
            .map_err(|e| CaptureError::new(format!("Process loopback activation failed: {e}")))?;
        let unk = unk.ok_or_else(|| CaptureError::new("Process loopback returned null client"))?;
        unk.cast::<IAudioClient>()
            .map_err(|e| CaptureError::new(format!("Cast IAudioClient failed: {e}")))
    }
}

fn run_process_loopback(
    pid: u32,
    exe_name: &str,
    shared: Arc<Mutex<Shared>>,
    outer_stop: Arc<AtomicBool>,
    child_stop: Arc<AtomicBool>,
) -> Result<(), CaptureError> {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let client = activate_process_loopback(pid)?;

    let rate = SAMPLE_RATE as u32;
    let ch = CHANNELS as u16;
    let fmt = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
        nChannels: ch,
        nSamplesPerSec: rate,
        nAvgBytesPerSec: rate * u32::from(ch) * 4,
        nBlockAlign: ch * 4,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
        | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

    unsafe {
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                NS100_PER_SEC / 10,
                0,
                &fmt,
                None,
            )
            .map_err(|e| CaptureError::new(format!("Process loopback Initialize: {e}")))?;
        let ev = CreateEventW(None, false, false, PCWSTR::null())
            .map_err(|e| CaptureError::new(format!("CreateEventW: {e}")))?;
        if let Err(e) = client.SetEventHandle(ev) {
            let _ = CloseHandle(ev);
            return Err(CaptureError::new(format!("SetEventHandle: {e}")));
        }
        let cap: IAudioCaptureClient = match client.GetService() {
            Ok(c) => c,
            Err(e) => {
                let _ = CloseHandle(ev);
                return Err(CaptureError::new(format!("GetService: {e}")));
            }
        };
        if let Err(e) = client.Start() {
            let _ = CloseHandle(ev);
            return Err(CaptureError::new(format!("Start: {e}")));
        }

        log::info!("audio: capturing process loopback for {exe_name} (pid {pid})");
        let silent_flag = AUDCLNT_BUFFERFLAGS_SILENT.0 as u32;
        let mut clock = StreamClock::new();
        let track_key = format!("pid:{pid}");

        'run: while !outer_stop.load(Ordering::SeqCst) && !child_stop.load(Ordering::SeqCst) {
            let _ = WaitForSingleObject(ev, 200);
            loop {
                match cap.GetNextPacketSize() {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(_) => break 'run,
                }
                let (mut ptr, mut frames, mut fl) = (std::ptr::null_mut::<u8>(), 0u32, 0u32);
                if cap
                    .GetBuffer(&mut ptr, &mut frames, &mut fl, None, None)
                    .is_err()
                {
                    break 'run;
                }
                if frames > 0 {
                    let n = frames as usize * CHANNELS;
                    let samples = if fl & silent_flag != 0 || ptr.is_null() {
                        vec![0.0f32; n]
                    } else {
                        let raw = std::slice::from_raw_parts(ptr, n * 4);
                        raw.chunks_exact(4)
                            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                            .collect()
                    };
                    let start = clock.stamp(frames as usize, SAMPLE_RATE);
                    let chunk = PcmChunk::new(start, samples);
                    if let Ok(shared) = shared.lock() {
                        shared.buffer.push_app_audio(&track_key, chunk);
                    }
                }
                let _ = cap.ReleaseBuffer(frames);
            }
        }

        let _ = client.Stop();
        let _ = CloseHandle(ev);
        log::info!("audio: stopped process loopback for {exe_name} (pid {pid})");
        Ok(())
    }
}

/// Returns `(pid, parent_pid, lowercase_exe_name)` for every running process.
fn snapshot_processes() -> Vec<(u32, u32, String)> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let exe = String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase();
                out.push((entry.th32ProcessID, entry.th32ParentProcessID, exe));
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    out
}

fn exe_name_for_pid(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; MAX_PATH as usize * 2];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        std::path::Path::new(&path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
    }
}

fn friendly_app_name(exe_lower: &str) -> String {
    let stem = exe_lower.strip_suffix(".exe").unwrap_or(exe_lower);
    let known = [
        ("discord", "Discord"),
        ("discordcanary", "Discord Canary"),
        ("discordptb", "Discord PTB"),
        ("spotify", "Spotify"),
        ("chrome", "Chrome"),
        ("msedge", "Edge"),
        ("firefox", "Firefox"),
        ("brave", "Brave"),
        ("opera", "Opera"),
        ("opera_gx", "Opera GX"),
        ("vivaldi", "Vivaldi"),
        ("zen", "Zen"),
        ("vlc", "VLC"),
        ("obs64", "OBS Studio"),
        ("steam", "Steam"),
        ("steamwebhelper", "Steam"),
        ("teams", "Teams"),
        ("ms-teams", "Teams"),
        ("msteams", "Teams"),
        ("zoom", "Zoom"),
        ("slack", "Slack"),
        ("telegram", "Telegram"),
        ("whatsapp", "WhatsApp"),
        ("ts3client_win64", "TeamSpeak"),
        ("teamspeak", "TeamSpeak"),
        ("mumble", "Mumble"),
        ("itunes", "iTunes"),
        ("applemusic", "Apple Music"),
        ("tidal", "TIDAL"),
        ("foobar2000", "foobar2000"),
        ("java", "Java"),
        ("javaw", "Java"),
    ];
    for (k, v) in known {
        if stem == k {
            return v.to_owned();
        }
    }
    let mut chars = stem.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => exe_lower.to_owned(),
    }
}
