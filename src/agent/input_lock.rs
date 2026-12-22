//! While Ghost works the mouse and keyboard, the user's own mouse and keyboard are held back,
//! so a nudge of the mouse or a stray key cannot send a click or a letter somewhere else.
//!
//! - The user takes control at any moment with Esc twice (within 0.6 s), or by asking Ghost
//!   (`input_control` action='give_to_user'). Ghost's talk and dictate hotkeys always get
//!   through, so the user can still speak to it.
//! - A touch while locked is not lost silently: the user is told once how to take control.
//! - For work that must not be disturbed (a long form, a drag across apps) Ghost can ask the
//!   user not to touch for a while (`input_control` action='hold', at most two minutes).
//! - It cannot trap anyone: the lock runs out by itself seconds after Ghost's last action,
//!   Ctrl+Alt+Del always works, key and button releases are never held back (no key sticks),
//!   and the lock ends with Ghost's process.
//!
//! Ghost's own input passes: it is injected (and tagged ghost_gui::GHOST_INPUT).

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Once};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage,
    KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLKHF_UP, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_LBUTTONUP, WM_MBUTTONUP, WM_RBUTTONUP, WM_XBUTTONUP,
};

use super::text::unix_ms;

/// How long the lock outlives Ghost's last action: the next step of the same job follows.
const GRACE_MS: u64 = 1_500;
/// The longest one action keeps the lock (a hung tool gives the user back their PC).
const ACTION_MAX_MS: u64 = 20_000;
/// The longest Ghost may ask the user not to touch.
pub const HOLD_MAX_SECS: u64 = 120;
/// Two Esc presses this close together hand control to the user.
const DOUBLE_ESC_MS: u64 = 600;

const VK_ESCAPE: u32 = 0x1B;
const MODIFIERS: [u32; 8] = [0x10, 0x11, 0x12, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4]; // shift, ctrl, alt and their sides
const VK_LWIN: u32 = 0x5B;
const VK_RWIN: u32 = 0x5C;

static ENABLED: AtomicBool = AtomicBool::new(true);
static ACTIONS: AtomicUsize = AtomicUsize::new(0);
static ACTION_UNTIL: AtomicU64 = AtomicU64::new(0);
static HOLD_UNTIL: AtomicU64 = AtomicU64::new(0);
static HOLD_REASON: Mutex<String> = Mutex::new(String::new());
static LAST_ESC: AtomicU64 = AtomicU64::new(0);
static ESC_DOWN: AtomicBool = AtomicBool::new(false);
/// Lock periods, and the last one the user was told about a touch in.
static PERIOD: AtomicU64 = AtomicU64::new(0);
static TOLD_IN: AtomicU64 = AtomicU64::new(0);
static WAS_LOCKED: AtomicBool = AtomicBool::new(false);

/// What the rest of Ghost hears from here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    /// The user touched mouse or keyboard while locked (once per lock period).
    Touched,
    /// The user pressed Esc twice: control is theirs now.
    TookControl,
}

type Listener = Arc<dyn Fn(Event) + Send + Sync>;
static LISTENER: Mutex<Option<Listener>> = Mutex::new(None);

pub fn set_listener(f: Listener) {
    *LISTENER.lock().unwrap_or_else(|p| p.into_inner()) = Some(f);
}

/// Whether physical input is held back right now.
pub fn locked() -> bool {
    locked_at(unix_ms() as u64)
}

fn locked_at(now: u64) -> bool {
    ENABLED.load(Ordering::SeqCst)
        && !super::takeover::held()
        && (now < ACTION_UNTIL.load(Ordering::SeqCst) || now < HOLD_UNTIL.load(Ordering::SeqCst))
}

/// Held while one desktop action runs; the lock then lasts GRACE_MS more.
pub struct ActionLock(());

/// Lock for one desktop action.
pub fn action() -> ActionLock {
    ensure_hooks();
    ACTIONS.fetch_add(1, Ordering::SeqCst);
    ACTION_UNTIL.store(unix_ms() as u64 + ACTION_MAX_MS, Ordering::SeqCst);
    ActionLock(())
}

impl Drop for ActionLock {
    fn drop(&mut self) {
        if ACTIONS.fetch_sub(1, Ordering::SeqCst) == 1 {
            ACTION_UNTIL.store(unix_ms() as u64 + GRACE_MS, Ordering::SeqCst);
        }
    }
}

/// Ask the user not to touch for `secs` (important work); returns the seconds granted.
pub fn hold(secs: u64, reason: &str) -> u64 {
    ensure_hooks();
    let secs = secs.clamp(1, HOLD_MAX_SECS);
    HOLD_UNTIL.store(unix_ms() as u64 + secs * 1000, Ordering::SeqCst);
    *HOLD_REASON.lock().unwrap_or_else(|p| p.into_inner()) = reason.trim().to_owned();
    secs
}

/// End a hold and the grace after the last action: the user has their input back at once.
pub fn release() {
    HOLD_UNTIL.store(0, Ordering::SeqCst);
    if ACTIONS.load(Ordering::SeqCst) == 0 {
        ACTION_UNTIL.store(0, Ordering::SeqCst);
    }
}

fn notify(e: Event) {
    let listener = LISTENER.lock().unwrap_or_else(|p| p.into_inner()).clone();
    if let Some(f) = listener {
        // Never from inside the hook: Windows drops a hook that takes too long.
        std::thread::spawn(move || f(e));
    }
}

/// A new lock period starts when input goes from free to held.
fn period(now: u64) -> Option<u64> {
    let locked = locked_at(now);
    if locked && !WAS_LOCKED.swap(true, Ordering::SeqCst) {
        PERIOD.fetch_add(1, Ordering::SeqCst);
    } else if !locked {
        WAS_LOCKED.store(false, Ordering::SeqCst);
    }
    locked.then(|| PERIOD.load(Ordering::SeqCst))
}

fn touched(period: u64) {
    if TOLD_IN.swap(period, Ordering::SeqCst) != period {
        notify(Event::Touched);
    }
}

/// What to do with one physical key event: true = hold it back.
fn on_key(vk: u32, up: bool, now: u64) -> bool {
    if vk == VK_ESCAPE {
        if up {
            ESC_DOWN.store(false, Ordering::SeqCst);
        } else if !ESC_DOWN.swap(true, Ordering::SeqCst) {
            // A held Esc repeats; only a fresh press counts.
            let last = LAST_ESC.swap(now, Ordering::SeqCst);
            if now.saturating_sub(last) <= DOUBLE_ESC_MS && period(now).is_some() {
                LAST_ESC.store(0, Ordering::SeqCst);
                release();
                super::takeover::start("user", "pressed Esc twice");
                notify(Event::TookControl);
                return true;
            }
        }
    }
    let Some(p) = period(now) else { return false };
    // Releases always pass (nothing sticks); Ghost's own hotkeys and the modifiers they need pass.
    if up
        || MODIFIERS.contains(&vk)
        || vk == VK_LWIN
        || vk == VK_RWIN
        || crate::hotkey::is_ghost_key(vk)
    {
        return false;
    }
    touched(p);
    true
}

/// What to do with one physical mouse event: true = hold it back.
fn on_mouse(msg: u32, now: u64) -> bool {
    let Some(p) = period(now) else { return false };
    if matches!(
        msg,
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP
    ) {
        return false;
    }
    touched(p);
    true
}

unsafe extern "system" fn key_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let injected =
            kb.flags.0 & LLKHF_INJECTED.0 != 0 || kb.dwExtraInfo == super::ghost_gui::GHOST_INPUT;
        if !injected && on_key(kb.vkCode, kb.flags.0 & LLKHF_UP.0 != 0, unix_ms() as u64) {
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let m = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let injected =
            m.flags & LLMHF_INJECTED != 0 || m.dwExtraInfo == super::ghost_gui::GHOST_INPUT;
        if !injected && on_mouse(wparam.0 as u32, unix_ms() as u64) {
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

/// The hooks live on a thread of their own that only pumps messages, so they answer at once.
fn ensure_hooks() {
    static START: Once = Once::new();
    START.call_once(|| {
        let started = std::thread::Builder::new()
            .name("ghost-input-lock".into())
            .spawn(|| unsafe {
                let keys = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook), None, 0);
                let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), None, 0);
                if keys.is_err() || mouse.is_err() {
                    tracing::warn!(
                        "input lock: hooks could not be set; the user's input stays free"
                    );
                    ENABLED.store(false, Ordering::SeqCst);
                    return;
                }
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            });
        if started.is_err() {
            ENABLED.store(false, Ordering::SeqCst);
        }
    });
}

/// For the model: what the lock is doing.
pub fn status() -> String {
    let now = unix_ms() as u64;
    let hold = HOLD_UNTIL.load(Ordering::SeqCst);
    if super::takeover::held() {
        "The user has the mouse and keyboard; desktop actions wait until they give it back.".into()
    } else if now < hold {
        format!(
            "The user was asked not to touch for {} s more ({}).",
            (hold - now).div_ceil(1000),
            HOLD_REASON.lock().unwrap_or_else(|p| p.into_inner())
        )
    } else if locked() {
        "Held back while Ghost's current action runs.".into()
    } else {
        "Free: the user's input is held back only while an action runs.".into()
    }
}

#[cfg(test)]
fn reset() {
    ACTIONS.store(0, Ordering::SeqCst);
    ACTION_UNTIL.store(0, Ordering::SeqCst);
    HOLD_UNTIL.store(0, Ordering::SeqCst);
    LAST_ESC.store(0, Ordering::SeqCst);
    ESC_DOWN.store(false, Ordering::SeqCst);
    WAS_LOCKED.store(false, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test: the lock is process-wide state, shared with takeover's test.
    #[test]
    fn the_lock_holds_back_touches_lets_releases_through_and_esc_twice_hands_over() {
        let _one_at_a_time = super::super::takeover::TEST_SERIAL
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        reset();
        super::super::takeover::end();
        let t0 = 1_000_000u64;
        // Free: nothing is held back.
        assert!(!on_key(0x41, false, t0));
        assert!(!on_mouse(0x0200, t0));

        // While Ghost acts: moves, clicks and keys are held back; releases pass.
        ACTION_UNTIL.store(t0 + 5_000, Ordering::SeqCst);
        assert!(on_mouse(0x0200, t0 + 10), "a mouse move is held back");
        assert!(
            on_mouse(0x0201, t0 + 10),
            "a left button press is held back"
        );
        assert!(!on_mouse(WM_LBUTTONUP, t0 + 10), "its release passes");
        assert!(on_key(0x41, false, t0 + 10), "a letter is held back");
        assert!(!on_key(0x41, true, t0 + 10), "a key release passes");
        assert!(
            !on_key(0x11, false, t0 + 10),
            "Ctrl passes, for Ghost's own hotkeys"
        );

        // The lock runs out by itself.
        assert!(!on_key(0x41, false, t0 + 6_000));

        // Esc twice hands control to the user, and the lock lets go.
        ACTION_UNTIL.store(t0 + 20_000, Ordering::SeqCst);
        assert!(on_key(VK_ESCAPE, false, t0 + 7_000));
        assert!(!on_key(VK_ESCAPE, true, t0 + 7_050));
        assert!(on_key(VK_ESCAPE, false, t0 + 7_300));
        assert!(super::super::takeover::held(), "the user has control");
        assert!(
            !on_key(0x41, false, t0 + 7_400),
            "and their keys go through"
        );
        super::super::takeover::end();
        reset();

        // A hold keeps it for the asked time, capped at two minutes.
        assert_eq!(hold(999, "filling the form"), HOLD_MAX_SECS);
        assert!(locked());
        release();
        assert!(!locked());
        reset();
    }
}
