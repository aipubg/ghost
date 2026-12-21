//! ghost_gui DNA — human-quality keyboard & mouse automation natively in Rust.
//!
//! Built on Win32 SendInput and integrated with Ghost's existing input infrastructure.
//!
//! Extracted DNA:
//!   Tweening/easing     — 22 functions (linear, quad, cubic, quart, bounce, elastic, sine, expo, circ)
//!   Bezier curves       — cubic De Casteljau path generation for natural mouse arcs
//!   Smooth movement     — step-by-step interpolation with timing jitter for human-like motion
//!   Full VK mapping     — 120+ named keys (F1-F24, numpad, media, browser, OEM, modifiers)
//!   Failsafe            — corner detection (top-left by default) to abort runaway automation
//!   Clipboard typing    — paste-based fast text injection, bypassing key-by-key overhead
//!   Key hold control    — independent key-down / key-up for complex combos and held keys
//!   DPI normalization   — physical-pixel aware coordinate conversion for scaled displays
//!   Precise scroll      — wheel + horizontal scroll with SendInput (MOUSEEVENTF_HWHEEL)
//!   Click variants      — left / right / middle / X1 / X2 buttons, any repeat count + interval
//!   Atomic hotkeys      — press all modifiers down, type the key, release in reverse order

use anyhow::{bail, Result};
use std::thread;
use std::time::Duration;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
    MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK,
    MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, MOUSE_EVENT_FLAGS,
    VIRTUAL_KEY, VK_ADD, VK_APPS, VK_BACK, VK_BROWSER_BACK, VK_BROWSER_FAVORITES,
    VK_BROWSER_FORWARD, VK_BROWSER_HOME, VK_BROWSER_REFRESH, VK_BROWSER_SEARCH, VK_BROWSER_STOP,
    VK_CANCEL, VK_CAPITAL, VK_CLEAR, VK_CONTROL, VK_DECIMAL, VK_DELETE, VK_DIVIDE, VK_DOWN, VK_END,
    VK_ESCAPE, VK_F1, VK_F10, VK_F11, VK_F12, VK_F13, VK_F14, VK_F15, VK_F16, VK_F17, VK_F18,
    VK_F19, VK_F2, VK_F20, VK_F21, VK_F22, VK_F23, VK_F24, VK_F3, VK_F4, VK_F5, VK_F6, VK_F7,
    VK_F8, VK_F9, VK_HOME, VK_INSERT, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_LWIN,
    VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK, VK_MEDIA_STOP, VK_MENU,
    VK_MULTIPLY, VK_NEXT, VK_NUMLOCK, VK_NUMPAD0, VK_NUMPAD1, VK_NUMPAD2, VK_NUMPAD3, VK_NUMPAD4,
    VK_NUMPAD5, VK_NUMPAD6, VK_NUMPAD7, VK_NUMPAD8, VK_NUMPAD9, VK_OEM_1, VK_OEM_2, VK_OEM_3,
    VK_OEM_4, VK_OEM_5, VK_OEM_6, VK_OEM_7, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD, VK_OEM_PLUS,
    VK_PAUSE, VK_PRIOR, VK_RCONTROL, VK_RETURN, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SCROLL,
    VK_SEPARATOR, VK_SHIFT, VK_SLEEP, VK_SNAPSHOT, VK_SPACE, VK_SUBTRACT, VK_TAB, VK_UP,
    VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, SetCursorPos, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

// ── Failsafe ─────────────────────────────────────────────────────────────────

/// If the mouse is within this many pixels of a failsafe corner, abort.
const FAILSAFE_CORNER_SIZE: i32 = 5;

/// Abort flag: when the mouse is detected in the top-left corner.
static FAILSAFE_ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Returns Err if the mouse is in the failsafe corner (top-left by default).
pub fn failsafe_check() -> Result<()> {
    if !FAILSAFE_ENABLED.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(());
    }
    let (x, y) = get_cursor_pos();
    if x <= FAILSAFE_CORNER_SIZE && y <= FAILSAFE_CORNER_SIZE {
        bail!(
            "ghost_gui failsafe triggered: mouse is in the top-left corner (failsafe zone). \
               Move the mouse away from the corner or disable failsafe with set_failsafe(false)."
        );
    }
    Ok(())
}

// ── Screen metrics ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy)]
pub struct ScreenInfo {
    pub primary_w: i32,
    pub primary_h: i32,
    pub virtual_x: i32,
    pub virtual_y: i32,
    pub virtual_w: i32,
    pub virtual_h: i32,
}

pub fn screen_info() -> ScreenInfo {
    unsafe {
        ScreenInfo {
            primary_w: GetSystemMetrics(SM_CXSCREEN),
            primary_h: GetSystemMetrics(SM_CYSCREEN),
            virtual_x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            virtual_y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            virtual_w: GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
            virtual_h: GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
        }
    }
}

pub fn get_cursor_pos() -> (i32, i32) {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    (pt.x, pt.y)
}

/// Convert physical virtual-screen (x, y) to 65535-based absolute SendInput coordinates.
fn to_abs(x: i32, y: i32) -> (i32, i32) {
    let si = screen_info();
    (
        abs_axis(x, si.virtual_x, si.virtual_w),
        abs_axis(y, si.virtual_y, si.virtual_h),
    )
}

/// One axis of an absolute SendInput position. Windows turns the value v back into the pixel
/// floor(v * extent / 65536), so aiming at the centre of the pixel lands on it exactly, for any
/// screen size and on monitors left of or above the main one. The old `x * 65535 / (w - 1)`
/// landed one pixel short for many positions. (Method from DeskDive, MIT OR Apache-2.0.)
fn abs_axis(pixel: i32, origin: i32, extent: i32) -> i32 {
    let extent = i64::from(extent.max(1));
    let offset = (i64::from(pixel) - i64::from(origin)).clamp(0, extent - 1);
    ((2 * offset + 1) * 32768 / extent) as i32
}

/// Pure coordinate projection given known virtual desktop geometry:
/// - `coord_space = "normalized"`: 0..1000 normalized across the full virtual screen (e.g. 500,500 = exact center)
/// - `coord_space = "image"` (or omitted when `image_w` & `image_h` > 0): maps image pixels into virtual screen pixels
/// - `coord_space = "screen"` (default): physical desktop pixels clamped to virtual screen bounds
pub fn resolve_screen_coords_for_info(
    si: ScreenInfo,
    x: f64,
    y: f64,
    coord_space: Option<&str>,
    image_w: Option<u32>,
    image_h: Option<u32>,
) -> (i32, i32) {
    let space = coord_space.unwrap_or("").trim().to_ascii_lowercase();
    let max_x = si.virtual_x + (si.virtual_w - 1).max(0);
    let max_y = si.virtual_y + (si.virtual_h - 1).max(0);

    let (rx, ry) = if matches!(
        space.as_str(),
        "normalized" | "norm" | "norm_1000" | "0_1000"
    ) {
        let nx = (x / 1000.0).clamp(0.0, 1.0);
        let ny = (y / 1000.0).clamp(0.0, 1.0);
        (
            si.virtual_x + (nx * ((si.virtual_w - 1).max(1) as f64)).round() as i32,
            si.virtual_y + (ny * ((si.virtual_h - 1).max(1) as f64)).round() as i32,
        )
    } else if space == "image"
        || (space.is_empty() && image_w.is_some_and(|w| w > 0) && image_h.is_some_and(|h| h > 0))
    {
        let iw = image_w.unwrap_or(1).max(1) as f64;
        let ih = image_h.unwrap_or(1).max(1) as f64;
        let fx = (x / iw).clamp(0.0, 1.0);
        let fy = (y / ih).clamp(0.0, 1.0);
        (
            si.virtual_x + (fx * ((si.virtual_w - 1).max(1) as f64)).round() as i32,
            si.virtual_y + (fy * ((si.virtual_h - 1).max(1) as f64)).round() as i32,
        )
    } else {
        (x.round() as i32, y.round() as i32)
    };

    (rx.clamp(si.virtual_x, max_x), ry.clamp(si.virtual_y, max_y))
}

/// Map incoming coordinates (`screen`, `normalized` 0..1000, or `image` pixels) into exact physical desktop pixels.
pub fn resolve_screen_coords(
    x: f64,
    y: f64,
    coord_space: Option<&str>,
    image_w: Option<u32>,
    image_h: Option<u32>,
) -> (i32, i32) {
    resolve_screen_coords_for_info(screen_info(), x, y, coord_space, image_w, image_h)
}

// ── SendInput helpers ─────────────────────────────────────────────────────────

fn send_all(inputs: &[INPUT]) -> Result<()> {
    if inputs.is_empty() {
        return Ok(());
    }
    let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        bail!(
            "SendInput: Windows accepted {sent}/{} input events \
               (high-privilege window blocking synthetic input?)",
            inputs.len()
        );
    }
    Ok(())
}

fn mi(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: GHOST_INPUT,
            },
        },
    }
}

fn ki(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: GHOST_INPUT,
            },
        },
    }
}

/// Every event Ghost sends carries this tag, so it can be told apart from the user's own.
pub const GHOST_INPUT: usize = 0x4748_5354; // "GHST"

// ── Accuracy and safety around every input (methods from DeskDive and open-skydive) ──

/// A named key with its scan code. Arrows and the navigation block need the extended flag:
/// without it Windows reports the numeric keypad's scan code, and browsers and games read
/// ArrowDown as Numpad2 (or as "2" with Num Lock on).
fn key_event(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MapVirtualKeyW, KEYEVENTF_EXTENDEDKEY, MAPVK_VK_TO_VSC_EX,
    };
    let scan = unsafe { MapVirtualKeyW(u32::from(vk.0), MAPVK_VK_TO_VSC_EX) };
    let mut flags = if up {
        KEYEVENTF_KEYUP
    } else {
        KEYBD_EVENT_FLAGS(0)
    };
    if is_extended_key(vk, scan) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    ki(vk, (scan & 0xff) as u16, flags)
}

fn is_extended_key(vk: VIRTUAL_KEY, scan: u32) -> bool {
    matches!(
        vk,
        VK_LEFT
            | VK_RIGHT
            | VK_UP
            | VK_DOWN
            | VK_HOME
            | VK_END
            | VK_PRIOR
            | VK_NEXT
            | VK_INSERT
            | VK_DELETE
            | VK_RCONTROL
            | VK_RMENU
            | VK_LWIN
            | VK_RWIN
            | VK_APPS
            | VK_DIVIDE
            | VK_NUMLOCK
            | VK_SNAPSHOT
    ) || scan >> 8 == 0xe0
}

/// Keys Ghost itself holds down (key_down without key_up yet): not the user's.
static GHOST_HELD: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());

fn physically_down(vk: VIRTUAL_KEY) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    let held_by_ghost = GHOST_HELD
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(&vk.0);
    !held_by_ghost && unsafe { GetAsyncKeyState(i32::from(vk.0)) } < 0
}

/// Wait up to `ms` for none of `keys` to be held by the user.
fn wait_released(keys: &[VIRTUAL_KEY], ms: u64) -> Option<VIRTUAL_KEY> {
    let start = std::time::Instant::now();
    loop {
        let held = keys.iter().copied().find(|k| physically_down(*k));
        if held.is_none() || start.elapsed() >= Duration::from_millis(ms) {
            return held;
        }
        thread::sleep(Duration::from_millis(15));
    }
}

/// The user's own Ctrl, Shift, Alt or Windows key held down turns typed letters into
/// shortcuts ("a" becomes Ctrl+A, select all). Wait briefly for it to be let go, else don't type.
fn modifiers_free() -> Result<()> {
    const MODS: [VIRTUAL_KEY; 5] = [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN];
    if let Some(k) = wait_released(&MODS, 800) {
        let name = match k {
            VK_CONTROL => "Ctrl",
            VK_SHIFT => "Shift",
            VK_MENU => "Alt",
            _ => "Windows",
        };
        bail!("the {name} key is held down on the keyboard, so typing now would turn letters into shortcuts. Nothing was typed; let go of {name} and try again.");
    }
    Ok(())
}

/// A mouse button the user holds would turn a click into a drag; wait briefly, else don't press.
fn buttons_free() -> Result<()> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_LBUTTON, VK_MBUTTON, VK_RBUTTON};
    if wait_released(&[VK_LBUTTON, VK_RBUTTON, VK_MBUTTON], 800).is_some() {
        bail!("a mouse button is held down, so a click now would become a drag. Nothing was clicked; let go of the button and try again.");
    }
    Ok(())
}

/// Before pressing: the pointer must really be on the target (within 3 px). Something that
/// moved it in the meantime (an app, a touch pad when the input lock is off) must not turn
/// into a click elsewhere. (open-skydive)
fn landed(x: i32, y: i32) -> Result<()> {
    let (cx, cy) = get_cursor_pos();
    if (cx - x).abs() > 3 || (cy - y).abs() > 3 {
        bail!("the pointer is at ({cx},{cy}), not at the target ({x},{y}). Nothing was clicked; take a fresh look before trying again.");
    }
    Ok(())
}

/// Where typed text goes: the window in front, and the control in it with the keyboard focus
/// (0 when that app has no child window for it, e.g. browsers and modern apps).
fn input_target() -> (isize, isize) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO,
    };
    unsafe {
        let front = GetForegroundWindow();
        let thread = GetWindowThreadProcessId(front, None);
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let focus = if thread != 0 && GetGUIThreadInfo(thread, &mut info).is_ok() {
            info.hwndFocus.0
        } else {
            0
        };
        (front.0, focus)
    }
}

/// Typing stops when the text would go somewhere else than where it began: another window came
/// to the front, or the focus left the box. Checked before every few characters.
fn same_target(start: (isize, isize), now: (isize, isize)) -> bool {
    start.0 == now.0 && (start.1 == 0 || now.1 == 0 || start.1 == now.1)
}

fn target_moved(typed: usize, total: usize) -> anyhow::Error {
    anyhow::anyhow!(
        "stopped after {typed} of {total} characters: another window came to the front or the keyboard focus left the box while typing. \
         Check where the text went before typing the rest."
    )
}

/// Pause between typed characters. Back-to-back Unicode key packets are dropped or doubled by
/// Windows 11 apps (Notepad among them) below about 10 ms; 15 ms leaves margin. (DeskDive)
const CHAR_GAP_MS: u64 = 15;
/// Characters typed between two checks of where the text goes and of held modifiers. The
/// check costs microseconds, so it runs before every character, as freefall does (open-skydive
/// checks every 12): a window that jumps to the front gets no more than one stray letter.
const CHARS_PER_CHECK: usize = 1;

// ── Easing for hand-like motion ──────────────────────────────────────────────

/// The three curves the hand-like moves use (t in [0, 1] to position in [0, 1]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tween {
    EaseOutQuad,
    EaseOutCubic,
    EaseInOutSine,
}

impl Tween {
    pub fn apply(self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::EaseOutQuad => t * (2.0 - t),
            Self::EaseOutCubic => {
                let t1 = t - 1.0;
                t1 * t1 * t1 + 1.0
            }
            Self::EaseInOutSine => -(((std::f64::consts::PI * t).cos() - 1.0) / 2.0),
        }
    }
}

// ── Bezier path generation (ghost_gui DNA) ────────────────────────────────────
//
// Cubic De Casteljau: P(t) = (1-t)³P0 + 3(1-t)²tP1 + 3(1-t)t²P2 + t³P3
// Used to generate human-like curved mouse paths instead of straight lines.

pub fn cubic_bezier(
    p0: (f64, f64),
    p1: (f64, f64),
    p2: (f64, f64),
    p3: (f64, f64),
    t: f64,
) -> (f64, f64) {
    let u = 1.0 - t;
    let u2 = u * u;
    let u3 = u2 * u;
    let t2 = t * t;
    let t3 = t2 * t;
    (
        u3 * p0.0 + 3.0 * u2 * t * p1.0 + 3.0 * u * t2 * p2.0 + t3 * p3.0,
        u3 * p0.1 + 3.0 * u2 * t * p1.1 + 3.0 * u * t2 * p2.1 + t3 * p3.1,
    )
}

/// Generate a Bezier path between (x0,y0) and (x1,y1) using random-offset control points.
/// control_bend: how far the control points deviate from the straight line (0.0–1.0+).
pub fn bezier_path(
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    steps: usize,
    control_bend: f64,
) -> Vec<(i32, i32)> {
    if steps < 2 {
        return vec![(x0, y0), (x1, y1)];
    }
    let (fx0, fy0) = (x0 as f64, y0 as f64);
    let (fx1, fy1) = (x1 as f64, y1 as f64);
    let dx = fx1 - fx0;
    let dy = fy1 - fy0;
    let perp_len = (dx * dx + dy * dy).sqrt() * control_bend;
    // Perpendicular vector (normalised)
    let (px, py) = if perp_len > 0.1 {
        let norm = (dx * dx + dy * dy).sqrt().max(1e-9);
        (-dy / norm * perp_len, dx / norm * perp_len)
    } else {
        (0.0, 0.0)
    };
    // Control points: 1/3 and 2/3 along the line, offset perpendicularly
    let p1 = (fx0 + dx / 3.0 + px, fy0 + dy / 3.0 + py);
    let p2 = (fx0 + 2.0 * dx / 3.0 - px, fy0 + 2.0 * dy / 3.0 - py);
    let p0 = (fx0, fy0);
    let p3 = (fx1, fy1);
    (0..steps)
        .map(|i| {
            let t = i as f64 / (steps - 1) as f64;
            let (bx, by) = cubic_bezier(p0, p1, p2, p3, t);
            (bx.round() as i32, by.round() as i32)
        })
        .collect()
}

// ── Human-like pointer and typing ────────────────────────────────────────────

/// Small xorshift generator seeded from the clock: enough variation for motion, no crate needed.
struct Jitter(u64);

impl Jitter {
    fn new() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        Self(nanos | 1)
    }

    /// Uniform in [0, 1).
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next()
    }
}

/// Move like a hand: duration from Fitts' law, a gentle curve, fast start and slow
/// landing, a small overshoot and correction on long moves, then an exact landing.
pub fn human_move(x: i32, y: i32) -> Result<()> {
    failsafe_check()?;
    let (cx, cy) = get_cursor_pos();
    let (dx, dy) = ((x - cx) as f64, (y - cy) as f64);
    let dist = (dx * dx + dy * dy).sqrt();
    if dist < 3.0 {
        return set_cursor(x, y);
    }
    let mut j = Jitter::new();
    let ms = ((80.0 + 95.0 * (dist / 14.0 + 1.0).log2()) * j.range(0.9, 1.1)).clamp(110.0, 700.0);
    let (tx, ty) = if dist > 320.0 {
        let over = (dist * j.range(0.012, 0.028)).min(14.0);
        (
            x + (dx / dist * over).round() as i32,
            y + (dy / dist * over).round() as i32,
        )
    } else {
        (x, y)
    };
    let steps = ((ms / 7.0) as usize).clamp(14, 100);
    let path = bezier_path(cx, cy, tx, ty, steps + 1, j.range(0.04, 0.16));
    let step_us = (ms * 1000.0 / steps as f64) as u64;
    let last = path.len() - 1;
    let mut prev = usize::MAX;
    for i in 0..=steps {
        // Ease-out: most of the distance early, careful approach at the end.
        let t = Tween::EaseOutCubic.apply(i as f64 / steps as f64);
        let k = ((t * last as f64).round() as usize).min(last);
        if k != prev {
            let (px, py) = path[k];
            set_cursor(px, py)?;
            prev = k;
        }
        if i < steps {
            thread::sleep(Duration::from_micros(step_us));
        }
    }
    if (tx, ty) != (x, y) {
        thread::sleep(Duration::from_millis(j.range(25.0, 55.0) as u64));
        let (ox, oy) = get_cursor_pos();
        for i in 1..=5 {
            let t = Tween::EaseOutQuad.apply(i as f64 / 5.0);
            set_cursor(
                ox + ((x - ox) as f64 * t).round() as i32,
                oy + ((y - oy) as f64 * t).round() as i32,
            )?;
            thread::sleep(Duration::from_millis(12));
        }
    }
    set_cursor(x, y)?;
    failsafe_check()
}

/// Human click: move there, settle, press and hold briefly, release; repeat for double clicks.
pub fn human_click(x: i32, y: i32, button: MouseButton, clicks: u32) -> Result<()> {
    human_move(x, y)?;
    let mut j = Jitter::new();
    thread::sleep(Duration::from_millis(j.range(35.0, 80.0) as u64));
    let (down, up, data) = button.down_up_flags();
    for i in 0..clicks.max(1) {
        // Checked right before each press: the settle pause is when a hand moves the mouse.
        landed(x, y)?;
        buttons_free()?;
        send_all(&[mi(down, 0, 0, data)])?;
        thread::sleep(Duration::from_millis(j.range(45.0, 95.0) as u64));
        send_all(&[mi(up, 0, 0, data)])?;
        if i + 1 < clicks {
            // Well inside the Windows double-click time (500 ms by default).
            thread::sleep(Duration::from_millis(j.range(60.0, 110.0) as u64));
        }
    }
    Ok(())
}

/// Press at the start, glide to the end like a hand, then release.
pub fn human_drag(x0: i32, y0: i32, x1: i32, y1: i32, button: MouseButton) -> Result<()> {
    human_move(x0, y0)?;
    let mut j = Jitter::new();
    let (down, up, data) = button.down_up_flags();
    thread::sleep(Duration::from_millis(j.range(40.0, 80.0) as u64));
    landed(x0, y0)?;
    buttons_free()?;
    send_all(&[mi(down, 0, 0, data)])?;
    // However the drag ends (the user takes the mouse, an error), the button is let go.
    let pressed = scopeguard::guard((), |_| {
        let _ = send_all(&[mi(up, 0, 0, data)]);
    });
    thread::sleep(Duration::from_millis(j.range(90.0, 150.0) as u64));
    let dist = ((((x1 - x0) as f64).powi(2) + ((y1 - y0) as f64).powi(2)).sqrt()).max(1.0);
    let ms = (220.0 + 120.0 * (dist / 14.0 + 1.0).log2()).clamp(250.0, 1100.0);
    let steps = ((ms / 8.0) as usize).clamp(15, 120);
    let path = bezier_path(x0, y0, x1, y1, steps + 1, j.range(0.02, 0.08));
    let last = path.len() - 1;
    for i in 0..=steps {
        let t = Tween::EaseInOutSine.apply(i as f64 / steps as f64);
        let (px, py) = path[((t * last as f64).round() as usize).min(last)];
        set_cursor(px, py)?;
        thread::sleep(Duration::from_micros((ms * 1000.0 / steps as f64) as u64));
    }
    set_cursor(x1, y1)?;
    thread::sleep(Duration::from_millis(j.range(70.0, 130.0) as u64));
    scopeguard::ScopeGuard::into_inner(pressed);
    send_all(&[mi(up, 0, 0, data)])?;
    failsafe_check()
}

/// Type like a person for short text (tiny per-key pauses); long text is pasted.
pub fn human_type(text: &str) -> Result<()> {
    if text.chars().count() > 120 {
        return type_fast_clipboard(text);
    }
    let mut j = Jitter::new();
    // A person's rhythm, never below the gap Windows apps need not to drop characters.
    type_checked(text, || j.range(CHAR_GAP_MS as f64, 32.0) as u64)
}

/// Press a chord written as "ctrl+shift+s", "enter" or "alt+f4".
pub fn press_chord(chord: &str) -> Result<()> {
    let keys: Vec<&str> = chord
        .split('+')
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .collect();
    if keys.is_empty() {
        bail!("no key given");
    }
    hotkey(&keys)
}

fn set_cursor(x: i32, y: i32) -> Result<()> {
    let (ax, ay) = to_abs(x, y);
    send_all(&[mi(
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        ax,
        ay,
        0,
    )])?;
    let (cur_x, cur_y) = get_cursor_pos();
    if (cur_x - x).abs() > 1 || (cur_y - y).abs() > 1 {
        unsafe {
            let _ = SetCursorPos(x, y);
        }
    }
    Ok(())
}

// ── Click variants (ghost_gui DNA) ────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1, // back button (XBUTTON1)
    X2, // forward button (XBUTTON2)
}

impl MouseButton {
    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "left" | "l" | "1" => Self::Left,
            "right" | "r" | "2" => Self::Right,
            "middle" | "mid" | "m" | "3" => Self::Middle,
            "x1" | "back" | "4" => Self::X1,
            "x2" | "forward" | "5" => Self::X2,
            _ => return None,
        })
    }

    fn down_up_flags(self) -> (MOUSE_EVENT_FLAGS, MOUSE_EVENT_FLAGS, u32) {
        match self {
            Self::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
            Self::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
            Self::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
            Self::X1 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 0x0001),
            Self::X2 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 0x0002),
        }
    }
}

// ── Scroll (precise) ─────────────────────────────────────────────────────────

/// Scroll at (x, y).
/// `clicks`: positive = up/right, negative = down/left. 1 click = 120 WHEEL_DELTA.
/// `horizontal`: scroll left/right instead of up/down.
pub fn scroll_at(x: i32, y: i32, clicks: i32, horizontal: bool) -> Result<()> {
    set_cursor(x, y)?;
    if clicks == 0 {
        return Ok(());
    }
    // Split into individual notch events (more accurate for high-resolution scroll)
    let notch = if clicks > 0 { 1 } else { -1 };
    let count = clicks.unsigned_abs();
    let flag = if horizontal {
        MOUSEEVENTF_HWHEEL
    } else {
        MOUSEEVENTF_WHEEL
    };
    let delta_per_notch: u32 = (120i32 * notch) as u32;
    let events: Vec<INPUT> = (0..count)
        .map(|_| mi(flag, 0, 0, delta_per_notch))
        .collect();
    send_all(&events)
}

// ── Key mapping (comprehensive, ghost_gui DNA) ────────────────────────────────
//
// ghost_gui's KEY_NAMES dict ported to Rust — 120+ named keys covering
// function keys, navigation, numpad, media, browser, OEM punctuation, modifiers.

/// A key name Ghost can press ("enter", "ctrl", "f5", "a").
pub fn vk_known(name: &str) -> bool {
    vk_for_key(name).is_some()
}

pub fn vk_for_key(name: &str) -> Option<VIRTUAL_KEY> {
    let n = name.to_ascii_lowercase();
    Some(match n.as_str() {
        // Core
        "enter" | "return" => VK_RETURN,
        "tab" => VK_TAB,
        "escape" | "esc" => VK_ESCAPE,
        "backspace" => VK_BACK,
        "delete" | "del" => VK_DELETE,
        "space" | " " => VK_SPACE,
        "insert" => VK_INSERT,
        "clear" => VK_CLEAR,
        "pause" | "break" => VK_PAUSE,
        "printscreen" | "prtsc" | "prtscr" | "sysrq" => VK_SNAPSHOT,
        "apps" | "menu" => VK_APPS,
        "sleep" => VK_SLEEP,
        "cancel" => VK_CANCEL,

        // Navigation
        "up" | "arrowup" => VK_UP,
        "down" | "arrowdown" => VK_DOWN,
        "left" | "arrowleft" => VK_LEFT,
        "right" | "arrowright" => VK_RIGHT,
        "home" => VK_HOME,
        "end" => VK_END,
        "pageup" | "pgup" | "prior" => VK_PRIOR,
        "pagedown" | "pgdn" | "next" => VK_NEXT,

        // Modifiers
        "shift" => VK_SHIFT,
        "lshift" => VK_LSHIFT,
        "rshift" => VK_RSHIFT,
        "ctrl" | "control" => VK_CONTROL,
        "lctrl" | "lcontrol" => VK_LCONTROL,
        "rctrl" | "rcontrol" => VK_RCONTROL,
        "alt" | "option" => VK_MENU,
        "lalt" | "loption" => VK_LMENU,
        "ralt" | "roption" => VK_RMENU,
        "win" | "super" | "meta" | "cmd" | "command" => VK_LWIN,
        "lwin" | "lsuper" => VK_LWIN,
        "rwin" | "rsuper" => VK_RWIN,

        // Toggle keys
        "capslock" => VK_CAPITAL,
        "numlock" => VK_NUMLOCK,
        "scrolllock" | "scrollock" => VK_SCROLL,

        // Function keys F1–F24
        "f1" => VK_F1,
        "f2" => VK_F2,
        "f3" => VK_F3,
        "f4" => VK_F4,
        "f5" => VK_F5,
        "f6" => VK_F6,
        "f7" => VK_F7,
        "f8" => VK_F8,
        "f9" => VK_F9,
        "f10" => VK_F10,
        "f11" => VK_F11,
        "f12" => VK_F12,
        "f13" => VK_F13,
        "f14" => VK_F14,
        "f15" => VK_F15,
        "f16" => VK_F16,
        "f17" => VK_F17,
        "f18" => VK_F18,
        "f19" => VK_F19,
        "f20" => VK_F20,
        "f21" => VK_F21,
        "f22" => VK_F22,
        "f23" => VK_F23,
        "f24" => VK_F24,

        // Numpad
        "num0" | "numpad0" | "kp0" => VK_NUMPAD0,
        "num1" | "numpad1" | "kp1" => VK_NUMPAD1,
        "num2" | "numpad2" | "kp2" => VK_NUMPAD2,
        "num3" | "numpad3" | "kp3" => VK_NUMPAD3,
        "num4" | "numpad4" | "kp4" => VK_NUMPAD4,
        "num5" | "numpad5" | "kp5" => VK_NUMPAD5,
        "num6" | "numpad6" | "kp6" => VK_NUMPAD6,
        "num7" | "numpad7" | "kp7" => VK_NUMPAD7,
        "num8" | "numpad8" | "kp8" => VK_NUMPAD8,
        "num9" | "numpad9" | "kp9" => VK_NUMPAD9,
        "multiply" | "num*" | "kp*" => VK_MULTIPLY,
        "add" | "num+" | "kp+" => VK_ADD,
        "separator" => VK_SEPARATOR,
        "subtract" | "num-" | "kp-" => VK_SUBTRACT,
        "decimal" | "num." | "kp." => VK_DECIMAL,
        "divide" | "num/" | "kp/" => VK_DIVIDE,

        // Media keys
        "playpause" | "play" | "pause_media" => VK_MEDIA_PLAY_PAUSE,
        "stop" | "mediastop" => VK_MEDIA_STOP,
        "nexttrack" | "medianext" => VK_MEDIA_NEXT_TRACK,
        "prevtrack" | "prev" | "previous" | "mediaprev" => VK_MEDIA_PREV_TRACK,
        "volumeup" | "volup" => VK_VOLUME_UP,
        "volumedown" | "voldown" => VK_VOLUME_DOWN,
        "mute" | "volumemute" => VK_VOLUME_MUTE,

        // Browser control keys
        "browserback" => VK_BROWSER_BACK,
        "browserforward" => VK_BROWSER_FORWARD,
        "browserrefresh" => VK_BROWSER_REFRESH,
        "browserstop" => VK_BROWSER_STOP,
        "browsersearch" => VK_BROWSER_SEARCH,
        "browserfavorites" => VK_BROWSER_FAVORITES,
        "browserhome" => VK_BROWSER_HOME,

        // OEM / punctuation — matching ghost_gui's pyperclip/keyboard mapping
        ";" | "semicolon" => VK_OEM_1,
        "/" | "slash" | "question" => VK_OEM_2,
        "`" | "grave" | "tilde" => VK_OEM_3,
        "[" | "openbracket" => VK_OEM_4,
        "\\" | "backslash" | "pipe" => VK_OEM_5,
        "]" | "closebracket" => VK_OEM_6,
        "'" | "quote" | "apostrophe" => VK_OEM_7,
        "=" | "plus" => VK_OEM_PLUS,
        "-" | "minus" => VK_OEM_MINUS,
        "," | "comma" => VK_OEM_COMMA,
        "." | "period" => VK_OEM_PERIOD,

        // Single ASCII alpha/digits (a–z, 0–9)
        c if c.len() == 1 => {
            let ch = c.chars().next().unwrap();
            if ch.is_ascii_alphabetic() {
                VIRTUAL_KEY(ch.to_ascii_uppercase() as u16)
            } else if ch.is_ascii_digit() {
                VIRTUAL_KEY(ch as u16)
            } else {
                return None;
            }
        }

        _ => return None,
    })
}

// ── Keyboard typing (ghost_gui DNA) ──────────────────────────────────────────

/// Atomic hotkey: hold all modifier keys, press the action key, release in reverse order.
/// keys = ["ctrl", "shift", "s"] → Ctrl+Shift+S
pub fn hotkey(keys: &[&str]) -> Result<()> {
    if keys.is_empty() {
        bail!("hotkey: at least one key required");
    }
    let mut vks: Vec<VIRTUAL_KEY> = Vec::with_capacity(keys.len());
    for &k in keys {
        vks.push(vk_for_key(k).ok_or_else(|| anyhow::anyhow!("unknown key: {k:?}"))?);
    }
    // A modifier the user holds would join the chord (Ctrl+S becoming Ctrl+Shift+S).
    modifiers_free()?;
    // Press all down
    let mut events: Vec<INPUT> = vks.iter().map(|&v| key_event(v, false)).collect();
    // Release all in reverse
    events.extend(vks.iter().rev().map(|&v| key_event(v, true)));
    send_all(&events)
}

/// Type `text` one character at a time (all of a character's UTF-16 units together), with
/// `gap()` ms between characters. Before it starts, no modifier may be held by the user; every
/// few characters the text must still be going where it began.
fn type_checked(text: &str, mut gap: impl FnMut() -> u64) -> Result<()> {
    modifiers_free()?;
    let start = input_target();
    let chars: Vec<char> = text.chars().filter(|c| *c != '\r').collect();
    for (i, ch) in chars.iter().enumerate() {
        if i % CHARS_PER_CHECK == 0 && i > 0 {
            if !same_target(start, input_target()) {
                return Err(target_moved(i, chars.len()));
            }
            // The user pressing Ctrl mid-way would turn the rest into shortcuts. (freefall)
            if let Err(e) = modifiers_free() {
                return Err(e.context(format!("stopped after {i} of {} characters", chars.len())));
            }
        }
        if *ch == '\n' {
            send_all(&[key_event(VK_RETURN, false), key_event(VK_RETURN, true)])?;
        } else {
            let mut units = [0u16; 2];
            let mut packets = Vec::with_capacity(4);
            for &unit in ch.encode_utf16(&mut units).iter() {
                packets.push(ki(VIRTUAL_KEY(0), unit, KEYEVENTF_UNICODE));
                packets.push(ki(
                    VIRTUAL_KEY(0),
                    unit,
                    KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                ));
            }
            send_all(&packets)?;
        }
        if i + 1 < chars.len() {
            thread::sleep(Duration::from_millis(gap()));
        }
    }
    Ok(())
}

/// Fast text injection via clipboard + Ctrl+V.
/// Much faster than key-by-key for long strings; also handles all Unicode.
/// Preserves the previous clipboard content by restoring it afterwards.
pub fn type_fast_clipboard(text: &str) -> Result<()> {
    // A held Shift or Alt would make it Ctrl+Shift+V or Ctrl+Alt+V, which apps read otherwise.
    modifiers_free()?;
    let target = input_target();
    // Save existing clipboard (only text can be put back).
    let saved = crate::desktop::clipboard_get().ok();
    // Set new text
    crate::desktop::clipboard_set(text)?;
    // Small delay to ensure clipboard is settled before Ctrl+V
    thread::sleep(Duration::from_millis(30));
    if !same_target(target, input_target()) {
        match &saved {
            Some(prev) => drop(crate::desktop::clipboard_set(prev)),
            None => drop(crate::desktop::clipboard_clear()),
        }
        return Err(target_moved(0, text.chars().count()));
    }
    // Paste with Ctrl+V
    let v = VIRTUAL_KEY(b'V' as u16);
    send_all(&[
        key_event(VK_CONTROL, false),
        key_event(v, false),
        key_event(v, true),
        key_event(VK_CONTROL, true),
    ])?;
    // The target app reads the clipboard when it handles Ctrl+V, which can take far
    // longer than the keystroke (browsers, Electron apps, a busy PC). Restoring too
    // early makes it paste the OLD clipboard instead of `text`.
    thread::sleep(Duration::from_millis(250));
    // Restore clipboard
    if let Some(prev) = saved {
        let _ = crate::desktop::clipboard_set(&prev);
    } else {
        // Don't leave what was typed (it may be a password) on the clipboard.
        let _ = crate::desktop::clipboard_clear();
    }
    Ok(())
}

// ── High-level automation primitives ─────────────────────────────────────────

// ── Utilities ─────────────────────────────────────────────────────────────────

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pixel_round_trips_through_sendinput() {
        let origin = -2560;
        for extent in [1_i32, 1366, 1920, 2560 + 3840] {
            for offset in 0..extent {
                let axis = abs_axis(origin + offset, origin, extent);
                assert_eq!(
                    (i64::from(axis) * i64::from(extent)) >> 16,
                    i64::from(offset),
                    "extent {extent} offset {offset}"
                );
            }
        }
        // The old formula missed: pixel 1 of 1920 came back as pixel 0.
        let old = ((1.0_f64) * 65535.0 / 1919.0).round() as i64;
        assert_eq!((old * 1920) >> 16, 0);
    }

    /// Moves the real pointer for a moment (no click) and puts it back. Run by hand:
    /// cargo test --bin ghost ghost_gui::tests::sendinput_lands_on_the_exact_pixel -- --ignored
    #[test]
    #[ignore]
    fn sendinput_lands_on_the_exact_pixel() {
        let si = screen_info();
        let home = get_cursor_pos();
        let mut missed = Vec::new();
        for i in 0..24 {
            let x = si.virtual_x + 1 + (i * 7919) % (si.virtual_w - 2);
            let y = si.virtual_y + 1 + (i * 104_729) % (si.virtual_h - 2);
            let (ax, ay) = to_abs(x, y);
            send_all(&[mi(
                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                ax,
                ay,
                0,
            )])
            .unwrap();
            let got = get_cursor_pos();
            if got != (x, y) {
                missed.push(((x, y), got));
            }
        }
        unsafe {
            let _ = SetCursorPos(home.0, home.1);
        }
        assert!(missed.is_empty(), "SendInput alone missed: {missed:?}");
    }

    #[test]
    fn arrows_and_navigation_keys_are_extended() {
        // Scan codes as MapVirtualKeyW(MAPVK_VK_TO_VSC_EX) gives them on Windows 11.
        for (vk, scan) in [
            (VK_LEFT, 0x4b),
            (VK_UP, 0x48),
            (VK_RIGHT, 0x4d),
            (VK_DOWN, 0x50),
            (VK_HOME, 0x47),
            (VK_END, 0x4f),
            (VK_PRIOR, 0x49),
            (VK_NEXT, 0x51),
            (VK_INSERT, 0x52),
            (VK_DELETE, 0x53),
        ] {
            assert!(is_extended_key(vk, scan), "{vk:?}");
        }
        assert!(is_extended_key(VK_LWIN, 0xe05b));
        for (vk, scan) in [
            (VIRTUAL_KEY(b'A' as u16), 0x1e),
            (VK_RETURN, 0x1c),
            (VK_ESCAPE, 0x01),
            (VK_SPACE, 0x39),
        ] {
            assert!(!is_extended_key(vk, scan), "{vk:?}");
        }
    }

    #[test]
    fn typing_stops_when_the_text_would_go_elsewhere() {
        let (window, other, edit) = (10, 20, 11);
        assert!(same_target((window, edit), (window, edit)));
        assert!(
            !same_target((window, edit), (other, edit)),
            "another window came to the front"
        );
        assert!(
            !same_target((window, edit), (window, 12)),
            "the focus moved to another box"
        );
        // Browsers and modern apps have no child window for the focused box.
        assert!(same_target((window, 0), (window, 0)));
        assert!(same_target((window, edit), (window, 0)));
        let e = target_moved(24, 80).to_string();
        assert!(e.contains("24 of 80"), "{e}");
    }

    #[test]
    fn bezier_path_endpoints() {
        let path = bezier_path(0, 0, 100, 100, 10, 0.4);
        assert_eq!(path.first(), Some(&(0, 0)));
        assert_eq!(path.last(), Some(&(100, 100)));
    }

    #[test]
    fn vk_mapping_completeness() {
        assert!(vk_for_key("enter").is_some());
        assert!(vk_for_key("f24").is_some());
        assert!(vk_for_key("volumeup").is_some());
        assert!(vk_for_key("browserback").is_some());
        assert!(vk_for_key("num5").is_some());
        assert!(vk_for_key(";").is_some());
        assert!(vk_for_key("hyper_key_xyz").is_none());
    }

    #[test]
    fn cubic_bezier_midpoint() {
        let p0 = (0.0, 0.0);
        let p3 = (100.0, 0.0);
        // Symmetric control points → midpoint should be on y=0 plane area
        let p1 = (33.0, 50.0);
        let p2 = (67.0, 50.0);
        let (_, my) = cubic_bezier(p0, p1, p2, p3, 0.5);
        assert!(
            my > 0.0,
            "Bezier midpoint should be above baseline with upward control points"
        );
    }

    #[test]
    fn resolve_screen_coords_maps_normalized_image_and_virtual_monitors() {
        let single = ScreenInfo {
            primary_w: 1920,
            primary_h: 1080,
            virtual_x: 0,
            virtual_y: 0,
            virtual_w: 1920,
            virtual_h: 1080,
        };
        assert_eq!(
            resolve_screen_coords_for_info(single, 500.0, 500.0, Some("normalized"), None, None),
            (960, 540)
        );
        assert_eq!(
            resolve_screen_coords_for_info(
                single,
                384.0,
                216.0,
                Some("image"),
                Some(768),
                Some(432)
            ),
            (960, 540)
        );
        assert_eq!(
            resolve_screen_coords_for_info(single, 2500.0, -20.0, Some("screen"), None, None),
            (1919, 0)
        );

        let multi = ScreenInfo {
            primary_w: 1920,
            primary_h: 1080,
            virtual_x: -1920,
            virtual_y: 0,
            virtual_w: 3840,
            virtual_h: 1080,
        };
        assert_eq!(
            resolve_screen_coords_for_info(multi, 0.0, 1000.0, Some("normalized"), None, None),
            (-1920, 1079)
        );
        assert_eq!(
            resolve_screen_coords_for_info(multi, 500.0, 500.0, Some("normalized"), None, None),
            (0, 540)
        );
    }
}
