//! OS-level Win32 hooks and active state verification for Ghost.
//!
//! Uses Win32 Event Hooks (`SetWinEventHook`) to eliminate background process ambiguity.
//! Verifies window validity, DWM cloaked state, responsiveness (`IsHungAppWindow`),
//! and foreground active state.

use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use windows::core::PWSTR;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::System::ProcessStatus::GetModuleBaseNameW;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetForegroundWindow, GetMessageW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsHungAppWindow, IsWindow, IsWindowVisible, TranslateMessage,
    EVENT_SYSTEM_FOREGROUND, MSG, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};

/// Validated window data eliminating background ambiguity.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidatedWindow {
    pub hwnd: isize,
    pub title: String,
    pub process_name: String,
    pub process_path: String,
    pub pid: u32,
    pub rect: [i32; 4], // [x, y, width, height]
    pub is_foreground: bool,
    pub is_visible: bool,
    pub is_cloaked: bool,
    pub is_hung: bool,
}

/// Cached foreground window tracked via SetWinEventHook.
static LAST_FOREGROUND_HWND: AtomicIsize = AtomicIsize::new(0);

/// Recent window event log for real-time OS state awareness.
static EVENT_LOG: Lazy<Arc<Mutex<Vec<String>>>> = Lazy::new(|| Arc::new(Mutex::new(Vec::new())));

fn log_event(msg: String) {
    let mut log = EVENT_LOG.lock().unwrap();
    if log.len() >= 100 {
        log.remove(0);
    }
    log.push(msg);
}

/// WinEvent callback for OS-level foreground changes.
unsafe extern "system" fn winevent_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _event_time_ms: u32,
) {
    if event == EVENT_SYSTEM_FOREGROUND && hwnd.0 != 0 {
        LAST_FOREGROUND_HWND.store(hwnd.0, Ordering::SeqCst);
        if let Some(win) = inspect_window(hwnd) {
            log_event(format!(
                "Foreground window changed: '{}' ({}) [PID: {}]",
                win.title, win.process_name, win.pid
            ));
        }
    }
}

/// Start the background thread running the Win32 OS-level event hook.
pub fn start_os_hooks() {
    std::thread::Builder::new()
        .name("ghost-win-hook".into())
        .spawn(|| unsafe {
            // Hook foreground window activation
            let hook = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(winevent_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );

            if hook.is_invalid() {
                tracing::warn!("Failed to install SetWinEventHook for foreground tracking");
                return;
            }

            tracing::info!("OS-level WinEvent hook installed successfully");

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let _ = UnhookWinEvent(hook);
        })
        .expect("win-hook thread spawn");
}

/// Retrieve the currently active foreground window with active state verification.
pub fn get_active_window() -> Option<ValidatedWindow> {
    unsafe {
        let fg_hwnd = GetForegroundWindow();
        if fg_hwnd.0 != 0 {
            return inspect_window(fg_hwnd);
        }
        let cached = LAST_FOREGROUND_HWND.load(Ordering::SeqCst);
        if cached != 0 {
            return inspect_window(HWND(cached));
        }
        None
    }
}

/// Validate a specific window handle to eliminate background ambiguity.
pub fn validate_window(hwnd_val: isize) -> Option<ValidatedWindow> {
    unsafe { inspect_window(HWND(hwnd_val)) }
}

/// Enumerate and validate all top-level windows, filtering out cloaked, dummy, or hidden background windows.
pub fn list_validated_windows(active_only: bool) -> Vec<ValidatedWindow> {
    crate::window_mgmt::list_windows()
        .into_iter()
        .filter_map(|w| validate_window(w.hwnd))
        .filter(|w| {
            if active_only {
                // Must be visible, non-cloaked, and have non-zero dimensions
                w.is_visible && !w.is_cloaked && !w.is_hung && w.rect[2] > 0 && w.rect[3] > 0
            } else {
                true
            }
        })
        .collect()
}

/// Inspect an HWND with deep Win32 and DWM verification.
unsafe fn inspect_window(hwnd: HWND) -> Option<ValidatedWindow> {
    if !IsWindow(hwnd).as_bool() {
        return None;
    }

    let is_visible = IsWindowVisible(hwnd).as_bool();
    let is_hung = IsHungAppWindow(hwnd).as_bool();

    let fg = GetForegroundWindow();
    let is_foreground = fg == hwnd;

    // Check DWM cloaked state (DWMWA_CLOAKED).
    // Cloaked windows are hidden by Windows (e.g. on virtual desktops or minimized Store apps),
    // even though IsWindowVisible returns true.
    let mut cloaked: u32 = 0;
    let _ = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut _ as *mut _,
        std::mem::size_of::<u32>() as u32,
    );
    let is_cloaked = cloaked != 0;

    // Read Title
    let mut title_buf = [0u16; 512];
    let len = GetWindowTextW(hwnd, &mut title_buf);
    let title = if len > 0 {
        String::from_utf16_lossy(&title_buf[..len as usize])
    } else {
        String::new()
    };

    // Read PID
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));

    // Read Process Name and Executable Path
    let (process_name, process_path) = get_process_info(pid);

    // Read Window Geometry
    let mut rect = RECT::default();
    let _ = GetWindowRect(hwnd, &mut rect);
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;

    Some(ValidatedWindow {
        hwnd: hwnd.0,
        title,
        process_name,
        process_path,
        pid,
        rect: [rect.left, rect.top, w, h],
        is_foreground,
        is_visible,
        is_cloaked,
        is_hung,
    })
}

/// Retrieve the process name and full executable path using Win32 QueryFullProcessImageNameW.
fn get_process_info(pid: u32) -> (String, String) {
    if pid == 0 {
        return ("System".into(), "".into());
    }
    unsafe {
        let handle = match OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
            false,
            pid,
        ) {
            Ok(h) => h,
            Err(_) => match OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid) {
                Ok(h) => h,
                Err(_) => return ("<unknown>".into(), "".into()),
            },
        };

        // Get module base name
        let mut name_buf = [0u16; 260];
        let name_len = GetModuleBaseNameW(handle, None, &mut name_buf);
        let process_name = if name_len > 0 {
            String::from_utf16_lossy(&name_buf[..name_len as usize])
        } else {
            "<unknown>".into()
        };

        // Get full executable path
        let mut path_buf = [0u16; 1024];
        let mut path_len = path_buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(path_buf.as_mut_ptr()),
            &mut path_len,
        );

        let process_path = if ok.is_ok() && path_len > 0 {
            String::from_utf16_lossy(&path_buf[..path_len as usize])
        } else {
            String::new()
        };

        (process_name, process_path)
    }
}

/// Retrieve the latest OS event log recorded by the WinEvent hook.
pub fn get_os_event_log() -> Vec<String> {
    EVENT_LOG.lock().unwrap().clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_window_null_or_invalid() {
        assert!(validate_window(0).is_none());
        assert!(validate_window(-1).is_none());
        assert!(validate_window(99_999_999).is_none());
    }

    #[test]
    fn test_event_log_capacity_and_retrieval() {
        log_event("test_event_1".into());
        let log = get_os_event_log();
        assert!(!log.is_empty());
        assert!(log.contains(&"test_event_1".to_string()));
    }

    #[test]
    fn test_active_window_inspection_safety() {
        // Safe to call even in headless/test environments
        let win = get_active_window();
        if let Some(w) = win {
            assert!(w.pid > 0 || w.process_name == "System");
            assert!(w.rect[2] >= 0 && w.rect[3] >= 0);
        }
    }
}
