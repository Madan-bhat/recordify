//! Windows global hotkeys via a low-level keyboard hook (`WH_KEYBOARD_LL`), matching echoclip.
//!
//! Unlike `RegisterHotKey` (used by `tauri-plugin-global-shortcut`), this sees every key before
//! games do, works with F12, and never fails with `ERROR_HOTKEY_ALREADY_REGISTERED`.

#![cfg(windows)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, SetTimer, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Combo {
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
    vk: u32,
}

static COMBOS: Mutex<Vec<Combo>> = Mutex::new(Vec::new());
static DOWN: Mutex<[bool; 256]> = Mutex::new([false; 256]);
static LAST: Mutex<[u32; 256]> = Mutex::new([0; 256]);
static FIRED: Mutex<Option<Instant>> = Mutex::new(None);
static LAST_KEY_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);
static PAUSED_AT: Mutex<Option<Instant>> = Mutex::new(None);
static CB: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn key_age() -> u64 {
    unix_now().saturating_sub(LAST_KEY_AT.load(Ordering::Relaxed))
}

fn first_fire() -> bool {
    let mut fired = FIRED.lock().unwrap_or_else(|e| e.into_inner());
    if fired.is_some_and(|t| t.elapsed() < Duration::from_millis(400)) {
        return false;
    }
    *fired = Some(Instant::now());
    true
}

fn paused() -> bool {
    PAUSED_AT
        .lock()
        .map(|p| p.is_some_and(|t| t.elapsed() < Duration::from_secs(20)))
        .unwrap_or(false)
}

/// Pause hotkey firing while the Settings UI captures a new combo.
pub fn pause(on: bool) {
    *PAUSED_AT.lock().unwrap_or_else(|e| e.into_inner()) = on.then(Instant::now);
}

/// KeyboardEvent.code / Recordify shortcut key part → virtual-key code.
fn vk_of(code: &str) -> Option<u32> {
    let c = code.as_bytes();
    Some(match code {
        _ if code.starts_with("Key") && c.len() == 4 && c[3].is_ascii_alphabetic() => u32::from(c[3].to_ascii_uppercase()),
        _ if code.starts_with("Digit") && c.len() == 6 && c[5].is_ascii_digit() => u32::from(c[5]),
        _ if c.len() == 1 && c[0].is_ascii_alphabetic() => u32::from(c[0].to_ascii_uppercase()),
        _ if c.len() == 1 && c[0].is_ascii_digit() => u32::from(c[0]),
        _ if code.starts_with('F')
            && code[1..].parse::<u32>().is_ok_and(|n| (1..=24).contains(&n)) =>
        {
            0x6F + code[1..].parse::<u32>().unwrap()
        }
        "Space" | "Spacebar" => 0x20,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "Home" => 0x24,
        "End" => 0x23,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "ArrowLeft" => 0x25,
        "ArrowUp" => 0x26,
        "ArrowRight" => 0x27,
        "ArrowDown" => 0x28,
        "Backquote" => 0xC0,
        "Minus" => 0xBD,
        "Equal" => 0xBB,
        "BracketLeft" => 0xDB,
        "BracketRight" => 0xDD,
        "Backslash" => 0xDC,
        "Semicolon" => 0xBA,
        "Quote" => 0xDE,
        "Comma" => 0xBC,
        "Period" => 0xBE,
        "Slash" => 0xBF,
        "Tab" => 0x09,
        "Enter" | "Return" => 0x0D,
        "Backspace" => 0x08,
        _ => return None,
    })
}

fn parse(keys: &str) -> Option<Combo> {
    let mut combo = Combo {
        ctrl: false,
        alt: false,
        shift: false,
        win: false,
        vk: 0,
    };
    for part in keys.split('+') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        match p.to_ascii_lowercase().as_str() {
            "control" | "ctrl" => combo.ctrl = true,
            "alt" | "option" => combo.alt = true,
            "shift" => combo.shift = true,
            "super" | "meta" | "cmd" | "command" | "win" | "windows" => combo.win = true,
            _ => combo.vk = vk_of(p)?,
        }
    }
    (combo.vk != 0).then_some(combo)
}

/// Replace the active save-clip hotkey. Returns `Ok(())` when the combo parsed.
pub fn set(keys: &str) -> Result<(), String> {
    let combo = parse(keys).ok_or_else(|| format!("Couldn't parse shortcut '{keys}'"))?;
    *COMBOS.lock().unwrap_or_else(|e| e.into_inner()) = vec![combo];
    pause(false);
    Ok(())
}

fn run_combo(vk: u32, ctrl: bool, alt: bool, shift: bool, win: bool) {
    let Ok(combos) = COMBOS.try_lock() else {
        return;
    };
    let hit = combos
        .iter()
        .any(|c| c.vk == vk && c.ctrl == ctrl && c.alt == alt && c.shift == shift && c.win == win);
    drop(combos);
    if !hit || paused() || !first_fire() {
        return;
    }
    if let Some(cb) = CB.get() {
        std::thread::spawn(|| cb());
    }
}

unsafe extern "system" fn hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        LAST_KEY_AT.store(unix_now(), Ordering::Relaxed);
        let k = &*(l.0 as *const KBDLLHOOKSTRUCT);
        let vk = k.vkCode & 0xFF;
        let msg = w.0 as u32;
        let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        if let (Ok(mut d), Ok(mut last)) = (DOWN.try_lock(), LAST.try_lock()) {
            let now = k.time;
            let repeat = d[vk as usize] && now.wrapping_sub(last[vk as usize]) < 1100;
            if down {
                d[vk as usize] = true;
                last[vk as usize] = now;
            }
            if up {
                d[vk as usize] = false;
            }
            if down && !repeat {
                let held = |v: u16| (GetAsyncKeyState(i32::from(v)) as u16 & 0x8000) != 0;
                let ctrl = held(VK_CONTROL.0);
                let alt = held(VK_MENU.0) || (msg == WM_SYSKEYDOWN && k.flags.0 & 0x20 != 0);
                let shift = held(VK_SHIFT.0);
                let win = held(VK_LWIN.0) || held(VK_RWIN.0);
                run_combo(vk, ctrl, alt, shift, win);
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, w, l)
}

/// Install the keyboard hook once. Safe to call repeatedly.
pub fn start(cb: Box<dyn Fn() + Send + Sync>) {
    let _ = CB.set(cb);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    LAST_KEY_AT.store(unix_now(), Ordering::Relaxed);
    std::thread::Builder::new()
        .name("recordify-hotkey".into())
        .spawn(|| unsafe {
            let mut hk = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), None, 0) {
                Ok(h) => h,
                Err(e) => {
                    log::error!("hotkey: failed to install WH_KEYBOARD_LL: {e}");
                    STARTED.store(false, Ordering::SeqCst);
                    return;
                }
            };
            log::info!("hotkey: WH_KEYBOARD_LL installed");
            let _ = SetTimer(None, 0, 20_000, None);
            let mut logged: Option<Instant> = None;
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.message == WM_TIMER {
                    // Windows can silently drop a stalled LL hook; renew if PC is in use
                    // but we haven't seen a key for a minute.
                    if key_age() > 60 {
                        if let Ok(next) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), None, 0) {
                            let _ = UnhookWindowsHookEx(hk);
                            hk = next;
                            if logged.is_none_or(|t| t.elapsed().as_secs() > 3600) {
                                logged = Some(Instant::now());
                                log::warn!("hotkey: renewed WH_KEYBOARD_LL after a minute without keys");
                            }
                        }
                    }
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        })
        .expect("spawn hotkey thread");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_recordify_and_code_forms() {
        let a = parse("Alt+Shift+S").unwrap();
        assert!(a.alt && a.shift && !a.ctrl && a.vk == b'S' as u32);
        let b = parse("Ctrl+Shift+KeyS").unwrap();
        assert!(b.ctrl && b.shift && b.vk == b'S' as u32);
        let c = parse("Alt+F10").unwrap();
        assert!(c.alt && c.vk == 0x79);
        assert!(parse("JustS").is_some());
        assert!(parse("Ctrl+").is_none());
    }
}
