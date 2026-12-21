//! System tray icon and right-click menu for Ghost.
//!
//! Uses Win32 Shell_NotifyIcon via the `windows` crate.
//! Runs on the main thread – the tray HWND must receive WM_APP messages that we
//! translate into AppEvent for the tao event loop.

use anyhow::Result;
use std::sync::atomic::{AtomicIsize, Ordering};
use tao::event_loop::EventLoopProxy;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, GetCursorPos,
    LoadImageW, RegisterClassExW, SetForegroundWindow, TrackPopupMenu, CS_HREDRAW, CS_VREDRAW,
    HICON, HMENU, HWND_MESSAGE, IMAGE_ICON, LR_LOADFROMFILE, MF_ENABLED, MF_SEPARATOR, MF_STRING,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_APP, WM_COMMAND, WM_DESTROY, WM_LBUTTONUP, WM_RBUTTONUP,
    WNDCLASSEXW, WS_EX_NOACTIVATE, WS_OVERLAPPED,
};

use crate::AppEvent;

pub const MENU_SETTINGS: u32 = 101;
pub const MENU_PAUSE: u32 = 102;
pub const MENU_QUIT: u32 = 103;
pub const MENU_OPEN_APP: u32 = 104;

const WM_TRAY: u32 = WM_APP + 10;
const TRAY_ID: u32 = 1;

static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);

/// Spawn the tray background thread.
pub fn start(proxy: EventLoopProxy<AppEvent>) -> Result<()> {
    std::thread::Builder::new()
        .name("ghost-tray".into())
        .spawn(move || unsafe { tray_thread(proxy) })
        .map(|_| ())
        .map_err(Into::into)
}

/// Remove the tray icon (call on shutdown).
pub fn remove() {
    let hwnd = HWND(TRAY_HWND.load(Ordering::Relaxed));
    if hwnd.0 != 0 {
        unsafe {
            remove_icon(hwnd);
        }
    }
}

unsafe fn tray_thread(proxy: EventLoopProxy<AppEvent>) {
    let hinstance = GetModuleHandleW(PCWSTR::null()).unwrap_or_default();

    let class_name: Vec<u16> = "GhostTrayWnd\0".encode_utf16().collect();
    let wndclass = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(tray_wndproc),
        hInstance: hinstance.into(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    RegisterClassExW(&wndclass);

    let hwnd = CreateWindowExW(
        WS_EX_NOACTIVATE,
        PCWSTR(class_name.as_ptr()),
        PCWSTR::null(),
        WS_OVERLAPPED,
        0,
        0,
        0,
        0,
        HWND_MESSAGE,
        None,
        hinstance,
        None,
    );
    if hwnd.0 == 0 {
        tracing::error!("tray: CreateWindowExW failed");
        return;
    }
    TRAY_HWND.store(hwnd.0, Ordering::Relaxed);

    // Store proxy in thread-local
    TRAY_PROXY.with(|c| *c.borrow_mut() = Some(proxy));

    add_icon(hwnd);

    let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
    while windows::Win32::UI::WindowsAndMessaging::GetMessageW(&mut msg, hwnd, 0, 0).as_bool() {
        windows::Win32::UI::WindowsAndMessaging::TranslateMessage(&msg);
        windows::Win32::UI::WindowsAndMessaging::DispatchMessageW(&msg);
    }

    remove_icon(hwnd);
}

unsafe fn load_tray_icon() -> HICON {
    // The orb logo next to the exe (copied there by build.rs), else ghost.ico
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_default();
    let ico_path = [exe_dir.join("ghost-orb.ico"), exe_dir.join("ghost.ico")]
        .into_iter()
        .find(|p| p.exists())
        .unwrap_or_else(|| exe_dir.join("ghost.ico"));
    if ico_path.exists() {
        let path_w: Vec<u16> = ico_path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0u16))
            .collect();
        let handle = LoadImageW(
            None,
            windows::core::PCWSTR(path_w.as_ptr()),
            IMAGE_ICON,
            48,
            48,
            LR_LOADFROMFILE,
        );
        if let Ok(h) = handle {
            if h.0 != 0 {
                return HICON(h.0);
            }
        }
    }
    HICON::default()
}

unsafe fn add_icon(hwnd: HWND) {
    let mut tip = [0u16; 128];
    let label = "Ghost\0";
    for (i, c) in label.encode_utf16().enumerate() {
        if i < tip.len() {
            tip[i] = c;
        }
    }
    let hicon = load_tray_icon();
    let flags = if hicon.0 != 0 {
        NIF_MESSAGE | NIF_TIP | NIF_ICON
    } else {
        NIF_MESSAGE | NIF_TIP
    };
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        uFlags: flags,
        uCallbackMessage: WM_TRAY,
        hIcon: hicon,
        szTip: tip,
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_ADD, &mut nid);
}

unsafe fn remove_icon(hwnd: HWND) {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_DELETE, &mut nid);
}

unsafe fn show_menu(hwnd: HWND) {
    let menu: HMENU = CreatePopupMenu().unwrap_or_default();
    if menu.0 == 0 {
        return;
    }

    let open_app: Vec<u16> = "Open Ghost\0".encode_utf16().collect();
    let settings: Vec<u16> = "Settings\0".encode_utf16().collect();
    let pause: Vec<u16> = "Pause Ghost\0".encode_utf16().collect();
    let quit: Vec<u16> = "Quit Ghost\0".encode_utf16().collect();

    let _ = AppendMenuW(
        menu,
        MF_STRING | MF_ENABLED,
        MENU_OPEN_APP as usize,
        PCWSTR(open_app.as_ptr()),
    );
    let _ = AppendMenuW(
        menu,
        MF_STRING | MF_ENABLED,
        MENU_SETTINGS as usize,
        PCWSTR(settings.as_ptr()),
    );
    let _ = AppendMenuW(
        menu,
        MF_STRING | MF_ENABLED,
        MENU_PAUSE as usize,
        PCWSTR(pause.as_ptr()),
    );
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(
        menu,
        MF_STRING | MF_ENABLED,
        MENU_QUIT as usize,
        PCWSTR(quit.as_ptr()),
    );

    let mut pt = windows::Win32::Foundation::POINT::default();
    let _ = GetCursorPos(&mut pt);

    SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(
        menu,
        TPM_LEFTALIGN | TPM_BOTTOMALIGN,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    );
    let _ = DestroyMenu(menu);
}

unsafe extern "system" fn tray_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TRAY => {
            let event = lparam.0 as u32 & 0xFFFF;
            if event == WM_RBUTTONUP {
                show_menu(hwnd);
            } else if event == WM_LBUTTONUP {
                TRAY_PROXY.with(|c| {
                    if let Some(proxy) = c.borrow().as_ref() {
                        proxy.send_event(AppEvent::ShowApp).ok();
                    }
                });
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as u32;
            TRAY_PROXY.with(|c| {
                if let Some(proxy) = c.borrow().as_ref() {
                    proxy.send_event(AppEvent::TrayMenu(id)).ok();
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

thread_local! {
    static TRAY_PROXY: std::cell::RefCell<Option<EventLoopProxy<AppEvent>>> =
        std::cell::RefCell::new(None);
}
