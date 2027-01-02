//! Low-level keyboard hook for:
//! 1. "Windows key opens Spotlight" (lone Win tap).
//! 2. Native user-defined shortcut & key remapping (AutoHotKey-lite), active only while Golden Glass runs.
//! 3. Live key/shortcut capture for the Settings UI.
//!
//! Because the hook runs inside this process and sends no persistent OS changes, every rule stops the instant
//! Golden Glass exits. Actions are posted to the main thread via `WM_HOTKEY` so the hook never blocks.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::config::KeyRemap;

pub const HOTKEY_SPOTLIGHT: usize = 2;
pub const HOTKEY_CAPTURE_DONE: usize = 3;
pub const HOTKEY_REMAP_FIRE: usize = 4;
pub const HOTKEY_FINDER_WIN: usize = 5;
pub const HOTKEY_SCREENSHOT: usize = 6;

pub const MOD_CTRL: u8 = 1;
pub const MOD_ALT: u8 = 2;
pub const MOD_SHIFT: u8 = 4;
pub const MOD_WIN: u8 = 8;

static ON: AtomicBool = AtomicBool::new(false);
static HAS_REMAPS: AtomicBool = AtomicBool::new(false);
static CAPTURING: AtomicBool = AtomicBool::new(false);
static INSTALLED: AtomicBool = AtomicBool::new(false);
/// the thread whose message loop receives WM_HOTKEY
static MAIN_THREAD: AtomicU32 = AtomicU32::new(0);
/// a Win key is down (for lone Win-tap detection)
static HELD: AtomicBool = AtomicBool::new(false);
/// another key went down while Win was down
static COMBO: AtomicBool = AtomicBool::new(false);
/// bitmask of currently held modifiers (legacy fallback; real hardware state is read via GetAsyncKeyState)
static MOD_BITS: AtomicU8 = AtomicU8::new(0);

#[derive(Clone)]
struct CompiledRemap {
    vk: u16,
    mods: u8,
    action: String,
    target: String,
}

static REMAPS: OnceLock<Mutex<Vec<CompiledRemap>>> = OnceLock::new();
static PENDING_ACTIONS: OnceLock<Mutex<Vec<(String, String)>>> = OnceLock::new();
static CAPTURED: OnceLock<Mutex<Option<(u16, u8, String)>>> = OnceLock::new();
static SWALLOWED: OnceLock<Mutex<Vec<(u16, std::time::Instant)>>> = OnceLock::new();

fn remaps_cell() -> &'static Mutex<Vec<CompiledRemap>> {
    REMAPS.get_or_init(|| Mutex::new(Vec::new()))
}

fn pending_cell() -> &'static Mutex<Vec<(String, String)>> {
    PENDING_ACTIONS.get_or_init(|| Mutex::new(Vec::new()))
}

fn captured_cell() -> &'static Mutex<Option<(u16, u8, String)>> {
    CAPTURED.get_or_init(|| Mutex::new(None))
}

fn swallowed_cell() -> &'static Mutex<Vec<(u16, std::time::Instant)>> {
    SWALLOWED.get_or_init(|| Mutex::new(Vec::new()))
}

unsafe fn key_down_now(vk: VIRTUAL_KEY) -> bool {
    (GetAsyncKeyState(vk.0 as i32) as u16) & 0x8000 != 0
}

/// Read the real hardware modifier state directly from Windows so a dropped key-up
/// (UAC, Win+L, RDP, sleep, Bluetooth glitch) can NEVER leave a modifier stuck.
unsafe fn real_mods(current_vk: u16, current_down: bool) -> (u8, bool) {
    let lctrl = if current_vk == VK_LCONTROL.0 { current_down } else { key_down_now(VK_LCONTROL) };
    let rctrl = if current_vk == VK_RCONTROL.0 { current_down } else { key_down_now(VK_RCONTROL) };
    let lalt = if current_vk == VK_LMENU.0 { current_down } else { key_down_now(VK_LMENU) };
    let ralt = if current_vk == VK_RMENU.0 { current_down } else { key_down_now(VK_RMENU) };
    let lshift = if current_vk == VK_LSHIFT.0 { current_down } else { key_down_now(VK_LSHIFT) };
    let rshift = if current_vk == VK_RSHIFT.0 { current_down } else { key_down_now(VK_RSHIFT) };
    let lwin = if current_vk == VK_LWIN.0 { current_down } else { key_down_now(VK_LWIN) };
    let rwin = if current_vk == VK_RWIN.0 { current_down } else { key_down_now(VK_RWIN) };
    let mut m = 0u8;
    if lctrl || rctrl { m |= MOD_CTRL; }
    if lalt || ralt { m |= MOD_ALT; }
    if lshift || rshift { m |= MOD_SHIFT; }
    if lwin || rwin { m |= MOD_WIN; }
    // AltGr on ABNT2/international keyboards reports LCtrl + RAlt simultaneously without Win.
    let is_altgr = lctrl && ralt && !lwin && !rwin;
    (m, is_altgr)
}

fn ensure_installed() {
    if INSTALLED.swap(true, Ordering::Relaxed) {
        return;
    }
    let tid = unsafe { GetCurrentThreadId() };
    MAIN_THREAD.store(tid, Ordering::Relaxed);
    std::thread::spawn(|| unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else {
            INSTALLED.store(false, Ordering::Relaxed);
            return;
        };
        let Ok(hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), hinst, 0) else {
            INSTALLED.store(false, Ordering::Relaxed);
            return;
        };
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = UnhookWindowsHookEx(hook);
    });
}

/// Call on the main thread, at start and whenever `win_spotlight` changes.
pub fn set(on: bool) {
    ON.store(on, Ordering::Relaxed);
    ensure_installed();
}

/// Update active keyboard remaps (safe to call from main thread at start or on config change).
pub fn set_remaps(list: &[KeyRemap]) {
    let compiled: Vec<CompiledRemap> = list
        .iter()
        .filter(|r| r.enabled && r.vk != 0)
        .map(|r| CompiledRemap {
            vk: r.vk,
            mods: r.mods & 0x0F,
            action: r.action.clone(),
            target: r.target.clone(),
        })
        .collect();
    let any = !compiled.is_empty();
    if let Ok(mut g) = remaps_cell().lock() {
        *g = compiled;
    }
    HAS_REMAPS.store(any, Ordering::Relaxed);
    if any {
        ensure_installed();
    }
}

/// Start listening for the next key press/combo in the Settings UI.
pub fn start_capture() {
    if let Ok(mut g) = captured_cell().lock() {
        *g = None;
    }
    CAPTURING.store(true, Ordering::Relaxed);
    ensure_installed();
}

/// Stop capture mode without consuming a result.
pub fn stop_capture() {
    CAPTURING.store(false, Ordering::Relaxed);
}

#[allow(dead_code)]
pub fn is_capturing() -> bool {
    CAPTURING.load(Ordering::Relaxed)
}

/// Retrieve and clear the last captured `(vk, mods, label)` if available.
pub fn take_captured() -> Option<(u16, u8, String)> {
    captured_cell().lock().ok().and_then(|mut g| g.take())
}

/// Suggest the corresponding native Windows action when a user captures a well-known Windows shortcut.
pub fn suggest_native_action(vk: u16, mods: u8) -> Option<(&'static str, &'static str)> {
    match (vk, mods) {
        (0x45, MOD_WIN) => Some(("explorer", "")),                   // Win+E
        (0x1B, m) if m == (MOD_CTRL | MOD_SHIFT) => Some(("taskmgr", "")), // Ctrl+Shift+Esc
        (0x53, m) if m == (MOD_WIN | MOD_SHIFT) => Some(("screenshot", "")), // Win+Shift+S
        (0x2C, 0) | (0x2C, MOD_WIN) => Some(("screenshot", "")),     // PrtSc / Win+PrtSc
        (0x49, MOD_WIN) => Some(("settings", "")),                   // Win+I
        (0x53, MOD_WIN) | (0x51, MOD_WIN) => Some(("spotlight", "")), // Win+S / Win+Q
        (0x4C, MOD_WIN) => Some(("lock", "")),                       // Win+L
        (0x58, MOD_WIN) => Some(("settings", "")),                   // Win+X
        (0xB7, 0) => Some(("calc", "")),                             // LaunchApp2 (Calc key)
        _ => None,
    }
}

/// Drain queued `(action, target)` pairs fired by the hook.
pub fn drain_actions() -> Vec<(String, String)> {
    pending_cell()
        .lock()
        .map(|mut g| std::mem::take(&mut *g))
        .unwrap_or_default()
}

fn mod_bit(vk: u16) -> u8 {
    match vk {
        x if x == VK_LCONTROL.0 => 1 << 0,
        x if x == VK_RCONTROL.0 => 1 << 1,
        x if x == VK_CONTROL.0 => 1 << 0,
        x if x == VK_LMENU.0 => 1 << 2,
        x if x == VK_RMENU.0 => 1 << 3,
        x if x == VK_MENU.0 => 1 << 2,
        x if x == VK_LSHIFT.0 => 1 << 4,
        x if x == VK_RSHIFT.0 => 1 << 5,
        x if x == VK_SHIFT.0 => 1 << 4,
        x if x == VK_LWIN.0 => 1 << 6,
        x if x == VK_RWIN.0 => 1 << 7,
        _ => 0,
    }
}

fn collapse_mods(bits: u8) -> u8 {
    let mut m = 0u8;
    if bits & 0b0000_0011 != 0 {
        m |= MOD_CTRL;
    }
    if bits & 0b0000_1100 != 0 {
        m |= MOD_ALT;
    }
    if bits & 0b0011_0000 != 0 {
        m |= MOD_SHIFT;
    }
    if bits & 0b1100_0000 != 0 {
        m |= MOD_WIN;
    }
    m
}

pub fn format_combo(vk: u16, mods: u8) -> String {
    let mut parts: Vec<String> = Vec::new();
    if mods & MOD_CTRL != 0 {
        parts.push("Ctrl".into());
    }
    if mods & MOD_ALT != 0 {
        parts.push("Alt".into());
    }
    if mods & MOD_SHIFT != 0 {
        parts.push("Shift".into());
    }
    if mods & MOD_WIN != 0 {
        parts.push("Win".into());
    }
    parts.push(vk_name(vk));
    parts.join("+")
}

pub fn vk_name(vk: u16) -> String {
    match vk {
        0x30..=0x39 => ((b'0' + (vk - 0x30) as u8) as char).to_string(),
        0x41..=0x5A => ((b'A' + (vk - 0x41) as u8) as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F), // F1..F24
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0x08 => "Backspace".into(),
        0x09 => "Tab".into(),
        0x0D => "Enter".into(),
        0x13 => "Pause".into(),
        0x14 => "CapsLock".into(),
        0x1B => "Esc".into(),
        0x20 => "Space".into(),
        0x21 => "PgUp".into(),
        0x22 => "PgDn".into(),
        0x23 => "End".into(),
        0x24 => "Home".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x2C => "PrtSc".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x5D => "Menu".into(),
        0x90 => "NumLock".into(),
        0x91 => "ScrollLock".into(),
        0xA6 => "BrowserBack".into(),
        0xA7 => "BrowserFwd".into(),
        0xA8 => "BrowserRefresh".into(),
        0xA9 => "BrowserStop".into(),
        0xAA => "BrowserSearch".into(),
        0xAB => "BrowserFav".into(),
        0xAC => "BrowserHome".into(),
        0xAD => "VolMute".into(),
        0xAE => "VolDown".into(),
        0xAF => "VolUp".into(),
        0xB0 => "MediaNext".into(),
        0xB1 => "MediaPrev".into(),
        0xB2 => "MediaStop".into(),
        0xB3 => "MediaPlay".into(),
        0xB4 => "LaunchMail".into(),
        0xB5 => "LaunchMedia".into(),
        0xB6 => "LaunchApp1".into(),
        0xB7 => "LaunchApp2".into(),
        0xBA => ";".into(),
        0xBB => "=".into(),
        0xBC => ",".into(),
        0xBD => "-".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        0xC0 => "`".into(),
        0xDB => "[".into(),
        0xDC => "\\".into(),
        0xDD => "]".into(),
        0xDE => "'".into(),
        _ => format!("VK 0x{vk:02X}"),
    }
}

/// What a key event means for the Win tap. `win`: the key is a Win key; `down`: pressed (not released).
/// Returns true when this event ends a lone tap of Win.
fn step(win: bool, down: bool) -> bool {
    match (win, down) {
        (true, true) => {
            if !HELD.swap(true, Ordering::Relaxed) {
                COMBO.store(false, Ordering::Relaxed); // a fresh press (auto-repeat keeps HELD)
            }
            false
        }
        (true, false) => HELD.swap(false, Ordering::Relaxed) && !COMBO.load(Ordering::Relaxed),
        (false, true) => {
            if HELD.load(Ordering::Relaxed) {
                COMBO.store(true, Ordering::Relaxed);
            }
            false
        }
        (false, false) => false,
    }
}

fn key_input(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, ..Default::default() },
        },
    }
}

unsafe fn cancel_win_menu() {
    let inputs = [
        key_input(0xE8, 0, KEYBD_EVENT_FLAGS(0)),
        key_input(0xE8, 0, KEYEVENTF_KEYUP),
    ];
    SendInput(&inputs, size_of::<INPUT>() as i32);
    COMBO.store(true, Ordering::Relaxed);
}

unsafe extern "system" fn kb_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code < 0 {
        return CallNextHookEx(HHOOK::default(), code, wp, lp);
    }
    let want_win = ON.load(Ordering::Relaxed);
    let want_remaps = HAS_REMAPS.load(Ordering::Relaxed);
    let capturing = CAPTURING.load(Ordering::Relaxed);
    // Always inspect key events so the default Win+E -> Finder shortcut stays active.
    let _ = (want_win, want_remaps, capturing);
    let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
    if k.flags.0 & LLKHF_INJECTED.0 != 0 {
        return CallNextHookEx(HHOOK::default(), code, wp, lp);
    }
    let msg = wp.0 as u32;
    let down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
    let up = matches!(msg, WM_KEYUP | WM_SYSKEYUP);
    if !down && !up {
        return CallNextHookEx(HHOOK::default(), code, wp, lp);
    }

    let vk = k.vkCode as u16;
    let mb = mod_bit(vk);
    if mb != 0 {
        if down {
            MOD_BITS.fetch_or(mb, Ordering::Relaxed);
        } else {
            MOD_BITS.fetch_and(!mb, Ordering::Relaxed);
        }
    }
    let (mods, is_altgr) = real_mods(vk, down);
    let now = std::time::Instant::now();

    // Swallow matching key-up for any key whose key-down we intercepted (expire stale entries after 500 ms).
    if up {
        if let Ok(mut sw) = swallowed_cell().try_lock() {
            sw.retain(|&(_, ts)| now.duration_since(ts).as_millis() <= 500);
            if let Some(pos) = sw.iter().position(|&(x, _)| x == vk) {
                sw.swap_remove(pos);
                return LRESULT(1);
            }
        }
    }

    // 1. Live capture mode for Settings UI (captures the next non-modifier key down).
    if capturing && down && mb == 0 {
        CAPTURING.store(false, Ordering::Relaxed);
        if mods & MOD_WIN != 0 {
            cancel_win_menu();
        }
        // Standalone Esc cancels capture cleanly without recording Esc.
        if vk != VK_ESCAPE.0 || mods != 0 {
            let label = format_combo(vk, mods);
            if let Ok(mut g) = captured_cell().try_lock() {
                *g = Some((vk, mods, label));
            }
        }
        if let Ok(mut sw) = swallowed_cell().try_lock() {
            sw.push((vk, now));
        }
        let _ = PostThreadMessageW(MAIN_THREAD.load(Ordering::Relaxed), WM_HOTKEY, WPARAM(HOTKEY_CAPTURE_DONE), LPARAM(0));
        return LRESULT(1);
    }

    // Never interfere with AltGr combinations (ABNT2/international keyboards).
    if is_altgr {
        return CallNextHookEx(HHOOK::default(), code, wp, lp);
    }

    // 2. User-defined remaps (only on non-modifier key down).
    if want_remaps && down && mb == 0 {
        let mut matched: Option<(String, String)> = None;
        if let Ok(list) = remaps_cell().try_lock() {
            if let Some(r) = list.iter().find(|r| r.vk == vk && r.mods == mods) {
                matched = Some((r.action.clone(), r.target.clone()));
            }
        }
        if let Some((action, target)) = matched {
            if mods & MOD_WIN != 0 {
                cancel_win_menu();
            }
            if let Ok(mut q) = pending_cell().try_lock() {
                q.push((action, target));
            }
            if let Ok(mut sw) = swallowed_cell().try_lock() {
                sw.push((vk, now));
            }
            let _ = PostThreadMessageW(MAIN_THREAD.load(Ordering::Relaxed), WM_HOTKEY, WPARAM(HOTKEY_REMAP_FIRE), LPARAM(0));
            return LRESULT(1);
        }
    }

    // 2b. Default Win+E -> Golden Glass Finder (unless overridden by a user remap above).
    if down && mb == 0 && vk == 0x45 && mods == MOD_WIN {
        cancel_win_menu();
        if let Ok(mut sw) = swallowed_cell().try_lock() {
            sw.push((vk, now));
        }
        let _ = PostThreadMessageW(MAIN_THREAD.load(Ordering::Relaxed), WM_HOTKEY, WPARAM(HOTKEY_FINDER_WIN), LPARAM(0));
        return LRESULT(1);
    }

    // 2c. Default PrtSc -> Golden Glass Screenshot (unless overridden by a user remap above).
    if down && mb == 0 && vk == VK_SNAPSHOT.0 && mods == 0 {
        if let Ok(mut sw) = swallowed_cell().try_lock() {
            sw.push((vk, now));
        }
        let _ = PostThreadMessageW(MAIN_THREAD.load(Ordering::Relaxed), WM_HOTKEY, WPARAM(HOTKEY_SCREENSHOT), LPARAM(0));
        return LRESULT(1);
    }

    // 3. Lone Win-tap -> Spotlight.
    let win = vk == VK_LWIN.0 || vk == VK_RWIN.0;
    if want_win && step(win, down) && (mods & !MOD_WIN == 0) {
        let ext = if (k.flags.0 & LLKHF_EXTENDED.0) != 0 { KEYEVENTF_EXTENDEDKEY } else { KEYBD_EVENT_FLAGS(0) };
        let inputs = [
            key_input(0xE8, 0, KEYBD_EVENT_FLAGS(0)),
            key_input(0xE8, 0, KEYEVENTF_KEYUP),
            key_input(vk, k.scanCode as u16, KEYEVENTF_KEYUP | ext),
        ];
        let sent = SendInput(&inputs, size_of::<INPUT>() as i32);
        let _ = PostThreadMessageW(MAIN_THREAD.load(Ordering::Relaxed), WM_HOTKEY, WPARAM(HOTKEY_SPOTLIGHT), LPARAM(0));
        if sent == inputs.len() as u32 {
            return LRESULT(1);
        }
    }

    CallNextHookEx(HHOOK::default(), code, wp, lp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_lone_tap_counts() {
        assert!(!step(true, true));
        assert!(!step(true, true));
        assert!(step(true, false));
        assert!(!step(true, true));
        assert!(!step(false, true));
        assert!(!step(false, false));
        assert!(!step(true, false));
        assert!(!step(true, false));
        assert!(!step(true, true));
        assert!(step(true, false));
    }

    #[test]
    fn formats_combos_nicely() {
        assert_eq!(format_combo(0x45, MOD_WIN), "Win+E");
        assert_eq!(format_combo(0x4E, MOD_CTRL | MOD_SHIFT), "Ctrl+Shift+N");
        assert_eq!(format_combo(0xB7, 0), "LaunchApp2");
    }
}
