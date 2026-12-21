#![allow(dead_code)]
//! Win32 window-style helpers for Ghost windows.
//!
//! tao creates the window; we post-apply extra Win32 extended styles so the
//! overlay is always-on-top, never activates, and stays off the taskbar.

use crate::winrt_interop::{self, BackdropType};
use tao::window::Window;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, HWND_TOPMOST,
    SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_SHOWWINDOW, WS_EX_APPWINDOW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};

/// Apply the overlay Win32 and modern WinRT / DWM extended styles to a tao window.
/// Must be called after the window is created (before showing it).
#[allow(dead_code)]
pub fn apply_win32_styles(window: &Window) {
    #[cfg(target_os = "windows")]
    unsafe {
        use tao::platform::windows::WindowExtWindows;
        let hwnd = HWND(window.hwnd() as isize);

        // The frame is left to tao (with_decorations(false)). Rewriting GWL_STYLE here made
        // Windows paint a white caption bar, title included, behind the transparent card.

        // Add overlay extended styles
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let new_ex = (ex_style
            | WS_EX_NOACTIVATE.0 as isize
            | WS_EX_TOPMOST.0 as isize
            | WS_EX_TOOLWINDOW.0 as isize)  // hide from taskbar Alt+Tab
            & !(WS_EX_APPWINDOW.0 as isize); // ensure no taskbar button
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex);

        // Apply the style change
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
        )
        .ok();
        // No DWM backdrop here: the window is transparent and the page draws the
        // card. A system backdrop with the frame extended into the client area
        // paints a tinted rectangle and ghost caption buttons behind the card.
    }
}

/// Fit the floating window to its card. `w`/`h` are CSS pixels from the page.
/// A window anchored to a bottom corner keeps its bottom edge where it is.
pub fn fit(window: &Window, w: f64, h: f64, bottom_anchored: bool) {
    use tao::dpi::{LogicalSize, PhysicalPosition};
    let scale = window.scale_factor();
    let old = window.outer_size();
    let pos = window.outer_position().ok();
    window.set_inner_size(LogicalSize::new(w, h));
    if bottom_anchored {
        if let Some(p) = pos {
            let new_h = (h * scale).round() as i32;
            let bottom = p.y + old.height as i32;
            window.set_outer_position(PhysicalPosition::new(p.x, bottom - new_h));
        }
    }
}

/// Change the modern system backdrop (e.g. Acrylic, Mica, MicaAlt).
#[allow(dead_code)]
pub fn set_backdrop(window: &Window, backdrop: BackdropType) {
    #[cfg(target_os = "windows")]
    {
        use tao::platform::windows::WindowExtWindows;
        winrt_interop::apply_modern_window_styles(window.hwnd() as isize, backdrop, true);
    }
}

/// Set the overlay to be click-through (useful when idle / minimised).
#[allow(dead_code)]
pub fn set_click_through(window: &Window, through: bool) {
    #[cfg(target_os = "windows")]
    unsafe {
        use tao::platform::windows::WindowExtWindows;
        let hwnd = HWND(window.hwnd() as isize);
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let new_ex = if through {
            ex_style | WS_EX_TRANSPARENT.0 as isize
        } else {
            ex_style & !(WS_EX_TRANSPARENT.0 as isize)
        };
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex);
    }
}

/// Put the window back at the top of the topmost band without activating it.
/// Called on a short timer while the floating window is visible, so other
/// always-on-top windows can't keep it covered.
pub fn keep_topmost(window: &Window) {
    #[cfg(target_os = "windows")]
    unsafe {
        use tao::platform::windows::WindowExtWindows;
        use windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE;
        let hwnd = HWND(window.hwnd() as isize);
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER | SWP_NOACTIVATE,
        )
        .ok();
    }
}

/// Re-assert HWND_TOPMOST (called after every ShowWindow).
pub fn assert_topmost(window: &Window) {
    #[cfg(target_os = "windows")]
    unsafe {
        use tao::platform::windows::WindowExtWindows;
        let hwnd = HWND(window.hwnd() as isize);
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
        )
        .ok();
    }
}

/// Bring a window to the front without tao's `set_focus`, which injects an Alt key
/// press and makes Windows drop Ghost's low-level keyboard hook.
pub fn bring_to_front(window: &Window) {
    #[cfg(target_os = "windows")]
    unsafe {
        use tao::platform::windows::WindowExtWindows;
        let hwnd = HWND(window.hwnd() as isize);
        let _ = windows::Win32::UI::WindowsAndMessaging::BringWindowToTop(hwnd);
        let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd);
    }
}

/// Position the overlay at the preferred corner of the primary monitor.
pub fn position_at_corner(window: &Window, corner: &str) {
    #[cfg(target_os = "windows")]
    {
        use tao::dpi::PhysicalPosition;
        let monitor = window
            .primary_monitor()
            .unwrap_or_else(|| window.current_monitor().unwrap());
        let screen_size = monitor.size();
        let win_size = window.outer_size();
        let margin = 16i32;

        let (x, y): (i32, i32) = match corner {
            "top-right" => (
                screen_size.width as i32 - win_size.width as i32 - margin,
                margin,
            ),
            "bottom-left" => (
                margin,
                screen_size.height as i32 - win_size.height as i32 - margin,
            ),
            "bottom-right" => (
                screen_size.width as i32 - win_size.width as i32 - margin,
                screen_size.height as i32 - win_size.height as i32 - margin,
            ),
            _ /* "top-left" */ => (margin, margin),
        };

        window.set_outer_position(PhysicalPosition::new(x, y));
    }
}
