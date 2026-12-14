//! Native hotkey capture — bypasses WebView2, which swallows many Ctrl+Shift chords on Windows.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static CANCEL: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);

pub fn cancel() {
    CANCEL.store(true, Ordering::SeqCst);
}

pub fn capture_blocking(timeout: Duration) -> Result<String, String> {
    if BUSY.swap(true, Ordering::SeqCst) {
        return Err("Already capturing a shortcut.".into());
    }
    CANCEL.store(false, Ordering::SeqCst);

    let result = {
        #[cfg(windows)]
        {
            windows_poll(timeout)
        }
        #[cfg(not(windows))]
        {
            let _ = timeout;
            Err("Use the on-screen shortcut recorder on this platform.".into())
        }
    };

    BUSY.store(false, Ordering::SeqCst);
    result
}

#[cfg(windows)]
fn windows_poll(timeout: Duration) -> Result<String, String> {
    let start = std::time::Instant::now();
    let mut prev_down = [false; 256];

    while start.elapsed() < timeout {
        if CANCEL.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }

        let ctrl = down(0x11) || down(0xA2) || down(0xA3); // VK_CONTROL / L / R
        let alt = down(0x12) || down(0xA4) || down(0xA5); // VK_MENU / L / R
        let shift = down(0x10) || down(0xA0) || down(0xA1); // VK_SHIFT / L / R
        let win = down(0x5B) || down(0x5C); // VK_LWIN / RWIN

        if down(0x1B) && !ctrl && !alt && !shift && !win {
            // Escape alone cancels.
            return Err("cancelled".into());
        }

        for vk in 0x08u32..=0xFE {
            let is_down = down(vk as i32);
            let was = prev_down[vk as usize];
            prev_down[vk as usize] = is_down;
            if !is_down || was {
                continue;
            }
            if is_modifier_vk(vk) || vk == 0x1B {
                continue;
            }
            let Some(key) = vk_name(vk) else {
                continue;
            };
            let is_fn = key.starts_with('F') && key.as_bytes().get(1).is_some_and(u8::is_ascii_digit);
            if !ctrl && !alt && !shift && !win && !is_fn {
                continue;
            }

            let mut parts = Vec::new();
            if win {
                parts.push("Super");
            }
            if ctrl {
                parts.push("Ctrl");
            }
            if alt {
                parts.push("Alt");
            }
            if shift {
                parts.push("Shift");
            }
            parts.push(key);
            return Ok(parts.join("+"));
        }

        std::thread::sleep(Duration::from_millis(15));
    }

    Err("Timed out waiting for a shortcut.".into())
}

#[cfg(windows)]
fn down(vk: i32) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    unsafe { GetAsyncKeyState(vk) as u16 & 0x8000 != 0 }
}

#[cfg(windows)]
fn is_modifier_vk(vk: u32) -> bool {
    matches!(
        vk,
        0x10 | 0xA0 | 0xA1 | // shift
        0x11 | 0xA2 | 0xA3 | // ctrl
        0x12 | 0xA4 | 0xA5 | // alt
        0x5B | 0x5C | 0x5D // win / apps
    )
}

#[cfg(windows)]
fn vk_name(vk: u32) -> Option<&'static str> {
    Some(match vk {
        0x41 => "A",
        0x42 => "B",
        0x43 => "C",
        0x44 => "D",
        0x45 => "E",
        0x46 => "F",
        0x47 => "G",
        0x48 => "H",
        0x49 => "I",
        0x4A => "J",
        0x4B => "K",
        0x4C => "L",
        0x4D => "M",
        0x4E => "N",
        0x4F => "O",
        0x50 => "P",
        0x51 => "Q",
        0x52 => "R",
        0x53 => "S",
        0x54 => "T",
        0x55 => "U",
        0x56 => "V",
        0x57 => "W",
        0x58 => "X",
        0x59 => "Y",
        0x5A => "Z",
        0x30 => "0",
        0x31 => "1",
        0x32 => "2",
        0x33 => "3",
        0x34 => "4",
        0x35 => "5",
        0x36 => "6",
        0x37 => "7",
        0x38 => "8",
        0x39 => "9",
        0x70 => "F1",
        0x71 => "F2",
        0x72 => "F3",
        0x73 => "F4",
        0x74 => "F5",
        0x75 => "F6",
        0x76 => "F7",
        0x77 => "F8",
        0x78 => "F9",
        0x79 => "F10",
        0x7A => "F11",
        0x7B => "F12",
        0x20 => "Space",
        0x09 => "Tab",
        0x0D => "Enter",
        0x08 => "Backspace",
        0x2E => "Delete",
        0x2D => "Insert",
        0x24 => "Home",
        0x23 => "End",
        0x21 => "PageUp",
        0x22 => "PageDown",
        0x25 => "ArrowLeft",
        0x27 => "ArrowRight",
        0x26 => "ArrowUp",
        0x28 => "ArrowDown",
        0xBD => "Minus",
        0xBB => "Equal",
        0xBC => "Comma",
        0xBE => "Period",
        0xBA => "Semicolon",
        0xBF => "Slash",
        0xC0 => "Backquote",
        0xDB => "BracketLeft",
        0xDC => "Backslash",
        0xDD => "BracketRight",
        0xDE => "Quote",
        _ => return None,
    })
}
