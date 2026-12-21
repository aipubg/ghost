//! Global hotkeys through a low-level keyboard hook (WH_KEYBOARD_LL).
//!
//! RegisterHotKey fails when another app already owns a combination and never
//! reports the key going up, which hold-to-talk needs. The hook sees every key,
//! matches the configured combinations exactly, swallows them so they don't
//! type into the focused app, and reports both press and release.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use tao::event_loop::EventLoopProxy;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN,
    WM_SYSKEYUP,
};

use crate::AppEvent;

pub const HOTKEY_ID_TALK: i32 = 1;
pub const HOTKEY_ID_DICTATE: i32 = 2;

pub const MOD_ALT: u32 = 0x1;
pub const MOD_CONTROL: u32 = 0x2;
pub const MOD_SHIFT: u32 = 0x4;
pub const MOD_WIN: u32 = 0x8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Talk,
    Dictate,
    ToggleOverlay,
}

#[derive(Clone, Copy, Debug)]
pub struct Combo {
    pub mods: u32,
    pub vk: u32,
    pub action: Action,
}

struct State {
    proxy: EventLoopProxy<AppEvent>,
    combos: Vec<Combo>,
    toggle_talk: bool,
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();
/// Virtual key of the combination currently held (0: none).
static HELD_VK: AtomicU32 = AtomicU32::new(0);
/// Toggle talk mode: true while a recording started by a press is running.
static TALK_LATCHED: AtomicBool = AtomicBool::new(false);

/// Start the hook thread. `toggle_talk`: a press starts talking and the next press stops it.
pub fn start(proxy: EventLoopProxy<AppEvent>, combos: Vec<Combo>, toggle_talk: bool) {
    for c in &combos {
        tracing::info!("hotkey: {:?} = {}", c.action, label(c.mods, c.vk));
    }
    if STATE
        .set(Mutex::new(State {
            proxy,
            combos,
            toggle_talk,
        }))
        .is_err()
    {
        tracing::warn!("hotkey: already started");
        return;
    }
    std::thread::Builder::new()
        .name("ghost-hotkey".into())
        .spawn(|| unsafe { run() })
        .expect("hotkey thread spawn");
}

unsafe fn run() {
    let hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), None, 0) {
        Ok(h) => h,
        Err(e) => {
            tracing::error!("hotkey: keyboard hook failed: {e}");
            return;
        }
    };
    // A low-level hook is called on this thread, so it must keep pumping messages.
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    UnhookWindowsHookEx(hook).ok();
}

fn mods_now() -> u32 {
    let down = |vk: u16| unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000 != 0;
    let mut m = 0;
    if down(VK_MENU.0) {
        m |= MOD_ALT;
    }
    if down(VK_CONTROL.0) {
        m |= MOD_CONTROL;
    }
    if down(VK_SHIFT.0) {
        m |= MOD_SHIFT;
    }
    if down(VK_LWIN.0) || down(VK_RWIN.0) {
        m |= MOD_WIN;
    }
    m
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let msg = wparam.0 as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        if (is_down || is_up) && handle(kb.vkCode, is_down, mods_now()) {
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

/// Returns true when the key belongs to a Ghost combination (and is swallowed).
fn handle(vk: u32, is_down: bool, mods: u32) -> bool {
    let Some(state) = STATE.get() else {
        return false;
    };
    let state = state.lock().unwrap();
    let held = HELD_VK.load(Ordering::SeqCst);
    if state.combos.iter().any(|c| c.vk == vk) {
        tracing::debug!("hotkey: vk={vk:#x} down={is_down} mods={mods:#x} held={held:#x}");
    }

    if !is_down {
        if held != vk {
            return false;
        }
        HELD_VK.store(0, Ordering::SeqCst);
        if let Some(c) = state.combos.iter().find(|c| c.vk == vk) {
            let hold_release = match c.action {
                Action::Talk => !state.toggle_talk,
                Action::Dictate => true,
                Action::ToggleOverlay => false,
            };
            if hold_release {
                let _ = state.proxy.send_event(AppEvent::HotkeyUp(id_of(c.action)));
            }
        }
        return true;
    }

    if held == vk {
        return true; // auto-repeat while held
    }
    let Some(c) = state
        .combos
        .iter()
        .find(|c| c.vk == vk && c.mods == mods)
        .copied()
    else {
        return false;
    };
    HELD_VK.store(vk, Ordering::SeqCst);
    let event = match c.action {
        Action::ToggleOverlay => AppEvent::ToggleOverlay,
        Action::Talk
            if state.toggle_talk
                && (TALK_LATCHED.swap(false, Ordering::SeqCst) || crate::audio::is_capturing()) =>
        {
            AppEvent::HotkeyUp(id_of(Action::Talk))
        }
        Action::Talk => {
            if state.toggle_talk {
                TALK_LATCHED.store(true, Ordering::SeqCst);
            }
            AppEvent::HotkeyDown(id_of(Action::Talk))
        }
        Action::Dictate => AppEvent::HotkeyDown(id_of(Action::Dictate)),
    };
    let _ = state.proxy.send_event(event);
    true
}

/// The key of one of Ghost's own combinations (talk, dictate, the floating window): it must
/// reach Ghost even while Ghost holds the user's keyboard, so the user can still ask it.
pub fn is_ghost_key(vk: u32) -> bool {
    STATE.get().is_some_and(|s| {
        s.lock()
            .unwrap_or_else(|p| p.into_inner())
            .combos
            .iter()
            .any(|c| c.vk == vk)
    })
}

fn id_of(a: Action) -> u32 {
    match a {
        Action::Dictate => HOTKEY_ID_DICTATE as u32,
        _ => HOTKEY_ID_TALK as u32,
    }
}

/// Recording ended some other way (Stop button, error): forget a toggle latch.
pub fn reset_down(_id: u32) {
    TALK_LATCHED.store(false, Ordering::SeqCst);
}

/// "Ctrl+Shift+Space" style label for a combination.
pub fn label(mods: u32, vk: u32) -> String {
    let mut parts: Vec<String> = Vec::new();
    if mods & MOD_CONTROL != 0 {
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
    parts.push(match vk {
        0x20 => "Space".into(),
        0x0D => "Enter".into(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).map(String::from).unwrap_or_default(),
        _ => format!("Key{vk:#04x}"),
    });
    parts.join("+")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(label(MOD_CONTROL | MOD_ALT, 0x78), "Ctrl+Alt+F9");
        assert_eq!(label(MOD_CONTROL | MOD_SHIFT, 0x20), "Ctrl+Shift+Space");
        assert_eq!(label(MOD_WIN, 0x47), "Win+G");
    }
}
