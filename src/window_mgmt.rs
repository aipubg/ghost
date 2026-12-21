//! Window management for Ghost.
//!
//! Implements the equivalent of `Ghost.py --place <proc> <left|right|full|...>`.
//! Uses Win32 EnumWindows + SetWindowPos to move and resize application windows.

use anyhow::{bail, Result};
use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, POINT, RECT};
use windows::Win32::System::ProcessStatus::GetModuleBaseNameW;
use windows::Win32::System::Threading::{
    GetCurrentThreadId, OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
};
use windows::Win32::UI::Input::KeyboardAndMouse::SetActiveWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetCursorPos, GetForegroundWindow, GetSystemMetrics,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
    IsZoomed, PostMessageW, SetForegroundWindow, SetWindowPos, ShowWindow, SystemParametersInfoW,
    SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SW_HIDE, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WM_CLOSE,
};

#[link(name = "user32")]
extern "system" {
    fn AttachThreadInput(idattach: u32, idattachto: u32, fattach: BOOL) -> BOOL;
}

#[derive(Debug, Clone)]
pub struct WindowInfo {
    pub hwnd: isize,
    pub title: String,
    pub process_name: String,
    pub pid: u32,
    #[allow(dead_code)]
    pub rect: [i32; 4], // x, y, w, h
}

/// List all visible top-level windows.
pub fn list_windows() -> Vec<WindowInfo> {
    let mut windows: Vec<WindowInfo> = Vec::new();
    unsafe {
        EnumWindows(
            Some(enum_windows_callback),
            LPARAM(&mut windows as *mut _ as isize),
        )
        .ok();
    }
    windows
}

unsafe extern "system" fn enum_windows_callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1); // continue
    }

    let mut title_buf = [0u16; 256];
    let len = GetWindowTextW(hwnd, &mut title_buf);
    if len == 0 {
        return BOOL(1);
    }
    let title = String::from_utf16_lossy(&title_buf[..len as usize]);

    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));

    let process_name = get_process_name(pid).unwrap_or_default();

    let mut rect = RECT::default();
    if GetWindowRect(hwnd, &mut rect).is_err() {
        return BOOL(1);
    }
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    if w <= 0 || h <= 0 {
        return BOOL(1);
    }

    let list = &mut *(lparam.0 as *mut Vec<WindowInfo>);
    list.push(WindowInfo {
        hwnd: hwnd.0,
        title,
        process_name,
        pid,
        rect: [rect.left, rect.top, w, h],
    });

    BOOL(1) // continue enumeration
}

fn get_process_name(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid).ok()?;
        let mut name = [0u16; 260];
        let len = GetModuleBaseNameW(handle, None, &mut name);
        let _ = CloseHandle(handle);
        if len == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&name[..len as usize]))
    }
}

/// Work area of the primary display (excludes taskbar).
pub fn work_area() -> [i32; 4] {
    unsafe {
        let mut rect = RECT::default();
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut rect as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok();
        [
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
        ]
    }
}

/// Place a window at a named position on a named display.
/// `placement`: "left" | "right" | "full" | "fullscreen" | "center" |
///              "top" | "bottom" | "topleft" | "topright" | "bottomleft" | "bottomright"
/// `display`:   "primary" | "secondary" | "current"
pub fn place_window(hwnd_val: isize, placement: &str, _display: &str) -> Result<()> {
    let hwnd = HWND(hwnd_val);
    let [ax, ay, aw, ah] = work_area();

    // TODO: multi-monitor support using EnumDisplayMonitors
    let (wx, wy, ww, wh) = (ax, ay, aw, ah);

    let (x, y, w, h) = match placement {
        "left" => (wx, wy, ww / 2, wh),
        "right" => (wx + ww / 2, wy, ww - ww / 2, wh),
        "top" => (wx, wy, ww, wh / 2),
        "bottom" => (wx, wy + wh / 2, ww, wh - wh / 2),
        "topleft" => (wx, wy, ww / 2, wh / 2),
        "topright" => (wx + ww / 2, wy, ww - ww / 2, wh / 2),
        "bottomleft" => (wx, wy + wh / 2, ww / 2, wh - wh / 2),
        "bottomright" => (wx + ww / 2, wy + wh / 2, ww - ww / 2, wh - wh / 2),
        "center" => {
            let (pw, ph) = (ww * 3 / 4, wh * 3 / 4);
            (wx + (ww - pw) / 2, wy + (wh - ph) / 2, pw, ph)
        }
        "full" | "fullscreen" | "maximize" => (wx, wy, ww, wh),
        _ => bail!("unknown placement: {placement}"),
    };

    unsafe {
        ShowWindow(hwnd, SW_RESTORE);
        SetWindowPos(hwnd, HWND(0), x, y, w, h, SWP_NOACTIVATE | SWP_NOZORDER)?;
    }
    Ok(())
}

/// Find the best matching window for a process name or title substring.
/// What people call an app, and what its program file is called.
const APP_NAMES: &[(&str, &str)] = &[
    ("google chrome", "chrome"),
    ("microsoft edge", "msedge"),
    ("edge", "msedge"),
    ("mozilla firefox", "firefox"),
    ("visual studio code", "code"),
    ("vs code", "code"),
    ("vscode", "code"),
    ("file explorer", "explorer"),
    ("word", "winword"),
    ("microsoft word", "winword"),
    ("microsoft excel", "excel"),
    ("powerpoint", "powerpnt"),
    ("outlook", "olk"),
    ("whatsapp", "whatsapp"),
    ("task manager", "taskmgr"),
    ("command prompt", "cmd"),
    ("terminal", "windowsterminal"),
    ("windows terminal", "windowsterminal"),
    ("settings", "systemsettings"),
];

/// The program file (without .exe) people mean by an app's name.
pub fn program_of(name: &str) -> String {
    let n = name.trim().trim_matches(['"', '\'']).to_lowercase();
    let base = n.strip_suffix(".exe").unwrap_or(&n).trim();
    APP_NAMES
        .iter()
        .find(|(a, _)| *a == base)
        .map_or(base, |(_, p)| *p)
        .to_owned()
}

/// Is this one of File Explorer's folder windows (and not the desktop or the taskbar)?
pub fn is_folder_window(hwnd: isize) -> bool {
    let mut name = [0u16; 64];
    let n =
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetClassNameW(HWND(hwnd), &mut name) };
    matches!(
        String::from_utf16_lossy(&name[..n.max(0) as usize]).as_str(),
        "CabinetWClass" | "ExploreWClass"
    )
}

/// Is the window still there for the user?
pub fn is_open(hwnd: isize) -> bool {
    unsafe { IsWindow(HWND(hwnd)).as_bool() && IsWindowVisible(HWND(hwnd)).as_bool() }
}

/// Which of the windows (title, program), front one first, is meant by `query`. Titles
/// change while one works, so a title read a minute ago still finds its window.
fn pick_window(query: &str, windows: &[(String, String)]) -> Option<usize> {
    let q = query.trim().trim_matches(['"', '\'']).to_lowercase();
    if q.is_empty() {
        return None;
    }
    let base = q.strip_suffix(".exe").unwrap_or(&q).to_owned();
    let program = APP_NAMES
        .iter()
        .find(|(n, _)| *n == base)
        .map_or(base.as_str(), |(_, p)| *p);
    let words = |s: &str| -> Vec<String> {
        s.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.chars().count() > 1)
            .map(str::to_owned)
            .collect()
    };
    // "Inbox (17) - Gmail - Google Chrome": the last part names the app.
    let (head, app) = match q.rsplit_once(" - ").or_else(|| q.rsplit_once(" — ")) {
        Some((h, a)) => (
            h,
            APP_NAMES
                .iter()
                .find(|(n, _)| *n == a.trim())
                .map(|(_, p)| *p),
        ),
        None => (q.as_str(), None),
    };
    let wanted = words(head);
    let score = |title: &str, process: &str| -> u32 {
        let t = title.to_lowercase();
        let p = process.to_lowercase();
        let p = p.strip_suffix(".exe").unwrap_or(&p);
        if p == program || p == base {
            return 100;
        }
        if t == q {
            return 95;
        }
        if t.contains(&q) {
            return 85;
        }
        if base.chars().count() >= 3 && p.starts_with(program) {
            return 80;
        }
        let have = words(&format!("{title} {process}"));
        let shared = wanted.iter().filter(|w| have.contains(w)).count();
        if !wanted.is_empty() && shared == wanted.len() {
            return 70;
        }
        let right_app = app.is_some_and(|a| p == a);
        if right_app && shared > 0 {
            return 60 + shared.min(9) as u32;
        }
        if wanted.len() >= 3 && shared * 2 > wanted.len() {
            return 50;
        }
        if right_app {
            return 40;
        }
        if base.chars().count() >= 3 && p.contains(program) {
            return 30;
        }
        0
    };
    let mut best: Option<(u32, usize)> = None;
    for (i, (title, process)) in windows.iter().enumerate() {
        let s = score(title, process);
        if s > 0 && best.is_none_or(|(b, _)| s > b) {
            best = Some((s, i));
        }
    }
    best.map(|(_, i)| i)
}

pub fn find_window(query: &str) -> Option<WindowInfo> {
    let self_pid = std::process::id();
    let allow_self = query.to_lowercase().contains("ghost");
    let windows: Vec<WindowInfo> = list_windows()
        .into_iter()
        .filter(|w| allow_self || w.pid != self_pid)
        .collect();
    let names: Vec<(String, String)> = windows
        .iter()
        .map(|w| (w.title.clone(), w.process_name.clone()))
        .collect();
    pick_window(query, &names).map(|i| windows[i].clone())
}

/// The window that keys go to right now.
pub fn front_title() -> String {
    let front = unsafe { GetForegroundWindow().0 };
    list_windows()
        .into_iter()
        .find(|w| w.hwnd == front)
        .map(|w| {
            format!(
                "\"{}\" ({})",
                w.title.chars().take(60).collect::<String>(),
                w.process_name
            )
        })
        .unwrap_or_else(|| "none that has a title".into())
}

/// The open windows in one line, for an error that has to say what there is instead.
pub fn open_titles() -> String {
    let self_pid = std::process::id();
    let mut seen: Vec<String> = Vec::new();
    for w in list_windows().into_iter().filter(|w| w.pid != self_pid) {
        let title: String = w.title.chars().take(60).collect();
        let name = format!("\"{title}\" ({})", w.process_name);
        if !title.trim().is_empty()
            && w.title != "Program Manager"
            && !seen.contains(&name)
            && seen.len() < 12
        {
            seen.push(name);
        }
    }
    seen.join(", ")
}

/// Bring a window to the foreground with robust foreground lock bypass.
pub fn focus_window(hwnd_val: isize) {
    let hwnd = HWND(hwnd_val);
    unsafe {
        let fg_hwnd = GetForegroundWindow();
        let cur_thread = GetCurrentThreadId();
        let fg_thread = GetWindowThreadProcessId(fg_hwnd, None);
        let target_thread = GetWindowThreadProcessId(hwnd, None);

        if fg_thread != 0 && fg_thread != cur_thread {
            let _ = AttachThreadInput(cur_thread, fg_thread, true.into());
        }
        if target_thread != 0 && target_thread != cur_thread {
            let _ = AttachThreadInput(cur_thread, target_thread, true.into());
        }

        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetActiveWindow(hwnd);

        if fg_thread != 0 && fg_thread != cur_thread {
            let _ = AttachThreadInput(cur_thread, fg_thread, false.into());
        }
        if target_thread != 0 && target_thread != cur_thread {
            let _ = AttachThreadInput(cur_thread, target_thread, false.into());
        }
    }
}

// ── PyGetWindow capabilities (ported to native Win32 Rust) ───────────────────

/// Minimize a window (SW_MINIMIZE).
pub fn minimize_window(hwnd_val: isize) {
    unsafe {
        ShowWindow(HWND(hwnd_val), SW_MINIMIZE);
    }
}

/// Maximize a window (SW_MAXIMIZE).
pub fn maximize_window(hwnd_val: isize) {
    unsafe {
        ShowWindow(HWND(hwnd_val), SW_MAXIMIZE);
    }
}

/// Restore a minimized/maximized window to normal size (SW_RESTORE).
pub fn restore_window(hwnd_val: isize) {
    unsafe {
        ShowWindow(HWND(hwnd_val), SW_RESTORE);
    }
}

/// Hide a window from the screen and taskbar (SW_HIDE).
pub fn hide_window(hwnd_val: isize) {
    unsafe {
        ShowWindow(HWND(hwnd_val), SW_HIDE);
    }
}

/// Make a hidden window visible (SW_SHOW).
pub fn show_window_cmd(hwnd_val: isize) {
    unsafe {
        ShowWindow(HWND(hwnd_val), SW_SHOW);
    }
}

/// Send WM_CLOSE to a window (graceful close, may show save dialogs).
pub fn close_window(hwnd_val: isize) -> Result<()> {
    let hwnd = HWND(hwnd_val);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            bail!("window is no longer valid");
        }
        PostMessageW(
            hwnd,
            WM_CLOSE,
            windows::Win32::Foundation::WPARAM(0),
            windows::Win32::Foundation::LPARAM(0),
        )?;
    }
    Ok(())
}

/// Send WM_CLOSE and poll up to `wait_ms` to verify whether the window closed or hid.
/// Returns `Ok(true)` if closed, `Ok(false)` if still open (e.g. save prompt).
pub fn close_window_verified(hwnd_val: isize, wait_ms: u64) -> Result<bool> {
    close_window(hwnd_val)?;
    let hwnd = HWND(hwnd_val);
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(wait_ms);
    loop {
        let gone = unsafe { !IsWindow(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() };
        if gone {
            return Ok(true);
        }
        if std::time::Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Move a window to (x, y), keeping its current size.
pub fn move_window_to(hwnd_val: isize, x: i32, y: i32) -> Result<()> {
    unsafe {
        SetWindowPos(
            HWND(hwnd_val),
            None,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        )?;
    }
    Ok(())
}

/// Resize a window to (width, height), keeping its current position.
pub fn resize_window_to(hwnd_val: isize, width: i32, height: i32) -> Result<()> {
    unsafe {
        SetWindowPos(
            HWND(hwnd_val),
            None,
            0,
            0,
            width,
            height,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        )?;
    }
    Ok(())
}

/// True when the window is minimized (IsIconic).
pub fn is_minimized(hwnd_val: isize) -> bool {
    unsafe { IsIconic(HWND(hwnd_val)).as_bool() }
}

/// True when the window is maximized (IsZoomed).
pub fn is_maximized(hwnd_val: isize) -> bool {
    unsafe { IsZoomed(HWND(hwnd_val)).as_bool() }
}

/// True when the window is the current foreground window.
pub fn is_active_window(hwnd_val: isize) -> bool {
    unsafe { GetForegroundWindow() == HWND(hwnd_val) }
}

/// Current mouse cursor position in screen coordinates.
pub fn cursor_pos() -> (i32, i32) {
    let mut pt = POINT { x: 0, y: 0 };
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    (pt.x, pt.y)
}

/// Screen resolution (width, height) in pixels.
pub fn screen_size() -> (i32, i32) {
    unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
}

/// Return all visible windows whose bounding rect contains the point (x, y).
pub fn windows_at(x: i32, y: i32) -> Vec<WindowInfo> {
    list_windows()
        .into_iter()
        .filter(|w| {
            let [wx, wy, ww, wh] = w.rect;
            x >= wx && x < wx + ww && y >= wy && y < wy + wh
        })
        .collect()
}

/// Return windows whose title contains `substr` (case-insensitive).
pub fn windows_with_title(substr: &str) -> Vec<WindowInfo> {
    let lc = substr.to_lowercase();
    list_windows()
        .into_iter()
        .filter(|w| w.title.to_lowercase().contains(&lc))
        .collect()
}

/// Window state summary for the agent.
pub fn window_state(hwnd_val: isize) -> String {
    let minimized = is_minimized(hwnd_val);
    let maximized = is_maximized(hwnd_val);
    let active = is_active_window(hwnd_val);
    let visible = unsafe { IsWindowVisible(HWND(hwnd_val)).as_bool() };
    format!("minimized={minimized} maximized={maximized} active={active} visible={visible}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_found_by_what_people_call_it() {
        let w: Vec<(String, String)> = [
            ("Program Manager", "explorer.exe"),
            ("Opportunities | HackerOne - Google Chrome", "chrome.exe"),
            (
                "Inbox (17) - someone@gmail.com - Gmail - Google Chrome",
                "chrome.exe",
            ),
            ("notes.txt - Notepad", "Notepad.exe"),
            ("main.rs - ghost - Visual Studio Code", "Code.exe"),
            ("Spotify Premium", "Spotify.exe"),
        ]
        .iter()
        .map(|(t, p)| (t.to_string(), p.to_string()))
        .collect();
        let f = |q: &str| pick_window(q, &w);
        assert_eq!(f("chrome"), Some(1));
        assert_eq!(f("Google Chrome"), Some(1));
        assert_eq!(f("Gmail"), Some(2));
        assert_eq!(
            f("Inbox (3) - someone@gmail.com - Gmail - Google Chrome"),
            Some(2),
            "the count in the title has changed"
        );
        assert_eq!(
            f("Salesforce | Response Policy | HackerOne - Google Chrome"),
            Some(1)
        );
        assert_eq!(f("VS Code"), Some(4));
        assert_eq!(f("notepad.exe"), Some(3));
        assert_eq!(f("spotify"), Some(5));
        assert_eq!(f("Lock Screen"), None);
        assert_eq!(f(""), None);
    }
}
