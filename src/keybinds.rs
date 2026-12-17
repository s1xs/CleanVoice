//! Global, rebindable keybinds (keyboard keys and mouse buttons 3–5).
//!
//! `RegisterHotKey` cannot bind mouse buttons, so these use low-level
//! keyboard and mouse hooks on their own thread with a blocking message loop.
//! The hooks never swallow input (except the one press that is being
//! captured for a new binding), so games and other apps still see every key.
//!
//! Note: Windows does not deliver hook events to a non-elevated app while an
//! elevated (Run as administrator) window has focus.

use std::{
    cell::RefCell,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::Relaxed},
        mpsc,
    },
    thread,
};

use windows::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    UI::{
        Input::KeyboardAndMouse::{GetKeyNameTextW, MAPVK_VK_TO_VSC, MapVirtualKeyW},
        WindowsAndMessaging::{
            CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, MSG,
            MSLLHOOKSTRUCT, SetWindowsHookExW, TranslateMessage, WH_KEYBOARD_LL, WH_MOUSE_LL,
            WM_KEYDOWN, WM_KEYUP, WM_MBUTTONDOWN, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN,
        },
    },
};

use crate::{
    audio::params::Shared,
    control::{Action, Event},
};

/// A binding packed into a `u32`: `0` = none, `1..=254` = virtual-key code,
/// `MOUSE | n` = mouse button `n` (3 = middle, 4 = back, 5 = forward).
pub type Bind = u32;
pub const NONE: Bind = 0;
pub const MOUSE: Bind = 0x1_0000;
const VK_ESCAPE: u32 = 0x1B;

/// A fresh install starts with both keybinds unbound; the user picks them in
/// Settings.
pub const DEFAULT_HEAR: Bind = NONE;
pub const DEFAULT_MUTE: Bind = NONE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Hear,
    Mute,
}

static HEAR: AtomicU32 = AtomicU32::new(DEFAULT_HEAR);
static MUTE: AtomicU32 = AtomicU32::new(DEFAULT_MUTE);
/// 0 = not capturing, 1 = capturing for Hear, 2 = for Mute.
static CAPTURING: AtomicU8 = AtomicU8::new(0);
/// Result of a capture: `u32::MAX` = pending, `NONE` = cancelled (Esc).
static CAPTURED: AtomicU32 = AtomicU32::new(u32::MAX);
static RUNNING: AtomicBool = AtomicBool::new(false);

/// True once the hooks are installed.
pub fn is_running() -> bool {
    RUNNING.load(Relaxed)
}

struct Ctx {
    shared: Arc<Shared>,
    events: Mutex<mpsc::Sender<Event>>,
}
static CTX: OnceLock<Ctx> = OnceLock::new();

thread_local! {
    static DOWN: RefCell<[bool; 256]> = const { RefCell::new([false; 256]) };
}

pub fn is_mouse(b: Bind) -> bool {
    b & MOUSE != 0
}

pub fn set(slot: Slot, b: Bind) {
    match slot {
        Slot::Hear => HEAR.store(b, Relaxed),
        Slot::Mute => MUTE.store(b, Relaxed),
    }
}

/// Wait for the next key / mouse button press for `slot`.
pub fn begin_capture(slot: Slot) {
    CAPTURED.store(u32::MAX, Relaxed);
    CAPTURING.store(
        match slot {
            Slot::Hear => 1,
            Slot::Mute => 2,
        },
        Relaxed,
    );
}

pub fn cancel_capture() {
    CAPTURING.store(0, Relaxed);
    CAPTURED.store(u32::MAX, Relaxed);
}

/// `Some(NONE)` = cancelled with Esc, `Some(bind)` = captured, `None` = still waiting.
pub fn poll_capture() -> Option<Bind> {
    let v = CAPTURED.load(Relaxed);
    if v == u32::MAX {
        return None;
    }
    CAPTURED.store(u32::MAX, Relaxed);
    Some(v)
}

/// Human-readable name for a binding.
pub fn name(b: Bind) -> String {
    if b == NONE {
        return "Not set".into();
    }
    if is_mouse(b) {
        return match b & 0xFF {
            3 => "Mouse 3 (middle)".into(),
            4 => "Mouse 4 (back)".into(),
            5 => "Mouse 5 (forward)".into(),
            n => format!("Mouse {n}"),
        };
    }
    let vk = b & 0xFF;
    let fixed = match vk {
        0x21 => "Page Up",
        0x22 => "Page Down",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "Left",
        0x26 => "Up",
        0x27 => "Right",
        0x28 => "Down",
        0x2D => "Insert",
        0x2E => "Delete",
        0x13 => "Pause",
        0x91 => "Scroll Lock",
        0x2C => "Print Screen",
        0x6F => "Num /",
        0x90 => "Num Lock",
        0xAD => "Volume Mute",
        0xAE => "Volume Down",
        0xAF => "Volume Up",
        0xB0 => "Next Track",
        0xB1 => "Prev Track",
        0xB3 => "Play/Pause",
        0x5B => "Left Win",
        0x5C => "Right Win",
        0xA0 => "Left Shift",
        0xA1 => "Right Shift",
        0xA2 => "Left Ctrl",
        0xA3 => "Right Ctrl",
        0xA4 => "Left Alt",
        0xA5 => "Right Alt",
        _ => "",
    };
    if !fixed.is_empty() {
        return fixed.into();
    }
    if (0x70..=0x87).contains(&vk) {
        return format!("F{}", vk - 0x6F);
    }
    // SAFETY: plain lookups; the buffer outlives the call.
    let sc = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_VSC) };
    if sc != 0 {
        let mut buf = [0u16; 64];
        let n = unsafe { GetKeyNameTextW((sc << 16) as i32, &mut buf) };
        if n > 0 {
            return String::from_utf16_lossy(&buf[..n as usize]);
        }
    }
    format!("Key 0x{vk:02X}")
}

/// Returns true if the event should be swallowed.
fn pressed(b: Bind) -> bool {
    let cap = CAPTURING.load(Relaxed);
    if cap != 0 {
        CAPTURING.store(0, Relaxed);
        CAPTURED.store(if b == VK_ESCAPE { NONE } else { b }, Relaxed);
        crate::control::wake_ui();
        return true;
    }
    let action = if b == HEAR.load(Relaxed) {
        Action::Hear
    } else if b == MUTE.load(Relaxed) {
        Action::Mute
    } else {
        return false;
    };
    if let Some(ctx) = CTX.get() {
        crate::control::apply(action, &ctx.shared);
        if let Ok(tx) = ctx.events.lock() {
            let _ = tx.send(Event::Action(action));
        }
        crate::control::wake_ui();
    }
    false
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for WH_KEYBOARD_LL, lparam points at a KBDLLHOOKSTRUCT.
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let vk = info.vkCode & 0xFF;
        let msg = wparam.0 as u32;
        let swallow = DOWN.with_borrow_mut(|down| {
            if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                // Auto-repeat: only the first press of a held key counts.
                if std::mem::replace(&mut down[vk as usize], true) {
                    return false;
                }
                pressed(vk)
            } else {
                if msg == WM_KEYUP || msg == WM_SYSKEYUP {
                    down[vk as usize] = false;
                }
                false
            }
        });
        if swallow {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for WH_MOUSE_LL, lparam points at an MSLLHOOKSTRUCT.
        let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        let button = match wparam.0 as u32 {
            WM_MBUTTONDOWN => Some(3),
            WM_XBUTTONDOWN => match (info.mouseData >> 16) & 0xFFFF {
                1 => Some(4),
                2 => Some(5),
                _ => None,
            },
            _ => None,
        };
        if let Some(n) = button
            && pressed(MOUSE | n)
        {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Install the hooks on their own thread. Returns an error note on failure.
pub fn spawn(events: mpsc::Sender<Event>, shared: Arc<Shared>, hear: Bind, mute: Bind) -> Result<(), String> {
    set(Slot::Hear, hear);
    set(Slot::Mute, mute);
    let _ = CTX.set(Ctx {
        shared,
        events: Mutex::new(events),
    });
    let (ready_tx, ready_rx) = mpsc::channel();
    thread::Builder::new()
        .name("keybinds".into())
        .spawn(move || {
            // SAFETY: hook procs are 'static fns; hooks live as long as this thread.
            let kb = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), None, 0) };
            let ms = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0) };
            let result = match (&kb, &ms) {
                (Ok(_), Ok(_)) => Ok(()),
                (Err(e), _) | (_, Err(e)) => Err(format!("keybinds unavailable: {e}")),
            };
            let failed = result.is_err();
            RUNNING.store(!failed, Relaxed);
            let _ = ready_tx.send(result);
            if failed {
                return;
            }
            // Low-level hooks are called through this thread's message queue,
            // so it must pump messages promptly: block in GetMessage.
            let mut msg = MSG::default();
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        })
        .map_err(|e| e.to_string())?;
    ready_rx.recv().map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(name(DEFAULT_HEAR), "Not set");
        assert_eq!(name(DEFAULT_MUTE), "Not set");
        assert_eq!(name(0x21), "Page Up");
        assert_eq!(name(MOUSE | 4), "Mouse 4 (back)");
        assert_eq!(name(0x70), "F1");
        assert_eq!(name(NONE), "Not set");
        assert!(is_mouse(MOUSE | 4) && !is_mouse(0x21));
    }
}
