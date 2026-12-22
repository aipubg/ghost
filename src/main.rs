//! Ghost – AI assistant for Windows
//! Rust port of Ghost (macOS), rebuilt for Windows from scratch.
//!
//! Architecture:
//!   • tao event loop + wry WebView2 overlay window
//!   • Win32 RegisterHotKey on a background thread  (hotkey.rs)
//!   • WASAPI audio capture (audio.rs)
//!   • Gemini speech to text and Gemini voice for spoken answers (speech.rs)
//!   • The agent: the brain that answers, and the workers for big jobs  (agent/)
//!   • Win32 Shell_NotifyIcon system tray  (tray.rs)
//!   • Win32 EnumWindows window management (window_mgmt.rs)

// A window app: Windows opens no terminal for it. (Tests keep theirs.)
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod agent;
mod audio;
mod cli;
mod config;
pub mod desktop;
mod devserve;
mod ghost_ecc;
pub mod ghost_probe;
mod ghosttab;
mod hotkey;
pub mod input_monitor;
mod ipc;
mod overlay;
pub mod pty;
mod python_bridge;
mod screen;
mod speech;
mod tray;
pub mod win_hook;
mod window_mgmt;
pub mod winrt_interop;

use anyhow::{Context, Result};
use once_cell::sync::OnceCell;
use serde_json::json;
use std::sync::{Arc, Mutex};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop, EventLoopProxy},
    window::WindowBuilder,
};
use wry::webview::{WebContext, WebViewBuilder};

use agent::{exchange::Said, AgentRuntime};
use config::Config;
use hotkey::HOTKEY_ID_TALK;

/// windows-gnu link fix. The windows-targets 0.52 import library also lists WaitOnAddress
/// and WakeByAddressAll under vertdll.dll (the VBS enclave runtime), and GNU ld binds std's
/// futex calls to the first archive that defines them, which is that one. Loading vertdll
/// into a normal process crashes on the first contended lock. Referencing both functions
/// here, through MinGW's libsynchronization, resolves them to
/// api-ms-win-core-synch-l1-2-0.dll before std's objects are linked.
#[cfg(all(windows, target_env = "gnu"))]
mod futex_imports {
    use std::ffi::c_void;

    #[link(name = "synchronization")]
    extern "system" {
        fn WaitOnAddress(
            address: *const c_void,
            compare: *const c_void,
            size: usize,
            millis: u32,
        ) -> i32;
        fn WakeByAddressAll(address: *const c_void);
    }

    #[used]
    static PIN: (
        unsafe extern "system" fn(*const c_void, *const c_void, usize, u32) -> i32,
        unsafe extern "system" fn(*const c_void),
    ) = (WaitOnAddress, WakeByAddressAll);
}

/// Events that flow through the tao event loop.
#[derive(Debug, Clone)]
pub enum AppEvent {
    // ── Hotkey ────────────────────────────────────────────────────────────────
    HotkeyDown(u32),
    HotkeyUp(u32),
    /// The brain forgets the conversation so far (a new session, or chats were deleted).
    VoiceReset,
    /// Toggle Gemini Live session (true = start, false = stop).
    LiveToggle(bool),
    /// Mute/unmute the live microphone.
    LiveMute(bool),
    /// Toggle live screen share frames.
    LiveScreen(bool),
    /// Launch or stop GhostTab browser automation from UI control bar.
    GhostTabToggle(bool),
    /// Event from the Live session for the UI: (user_transcript, model_transcript, status)
    LiveUpdate {
        user: Option<String>,
        model: Option<String>,
        status: Option<String>,
    },
    /// Active Gemini Live key slot changed (1..=5) during runtime auto-rotation.
    LiveActiveKey(usize),
    LiveSessionEvent(u64, agent::live::LiveEvent),
    /// Bring back the voice of this generation, which ended by itself.
    LiveRevive(u64),
    /// Add/clear/select a Gemini Live Online Brain API slot (1..=5) from Models UI.
    LiveApiSlotOp {
        op: String,
        slot: usize,
        value: String,
    },
    /// Run one operator now.
    OperatorRun(String),
    /// Composer dictation toggle (true = start mic, false = stop & transcribe into input box).
    DictateToggle(bool),
    /// Composer dictation finished (off the UI thread; inserts text into input box only).
    Dictated(Result<speech::Heard, String>),
    ToggleOverlay,
    /// Timer tick: keep the floating window above other topmost windows.
    KeepOnTop,

    // ── Audio ─────────────────────────────────────────────────────────────────
    AudioData(Vec<f32>),

    // ── UI ────────────────────────────────────────────────────────────────────
    ShowOverlay,
    HideOverlay,
    ShowApp,

    // ── IPC from WebView ──────────────────────────────────────────────────────
    /// true: from the main window, false: from the floating window
    IpcReady(bool),
    /// None: read the gateway; Some: switch provider and model
    IpcGateway(Option<agent::gateway::Op>),
    /// What the user typed, and the id under which the window shows what becomes of it.
    IpcSubmit {
        id: String,
        text: String,
    },
    IpcCancel,
    IpcSetConfig(String, serde_json::Value),
    IpcScreenshot,
    IpcResize(u32, u32),
    /// The floating window's card changed size (CSS pixels).
    IpcFit(f64, f64),
    IpcSpeak(String),
    IpcChoose {
        panel_id: String,
        option_id: String,
    },
    IpcAnswer {
        id: String,
        text: String,
    },
    /// The user skips a question or a choice.
    IpcDismiss(String),
    IpcDragStart,
    IpcOpenUrl(String),

    // ── Agent runtime ─────────────────────────────────────────────────────────
    /// A JavaScript call to run in the overlay (choice panels, questions).
    AgentJs(String),
    /// Script for the main app window only.
    AppJs(String),
    AgentNotify(String, String),

    // ── Tray ──────────────────────────────────────────────────────────────────
    TrayMenu(u32),
    Quit,
}

/// App state shared across events.
struct AppState {
    live_generation: u64,
    live_error: Option<String>,
    listening: bool,
    /// Goes with the next request, and only with that one.
    screenshot_path: Option<String>,
    /// Why there is no agent to answer, if there is none.
    no_agent: String,
    /// The current voice session reached "ready" at least once.
    live_connected: bool,
    /// When the voice was brought back after it ended by itself (newest last).
    live_revivals: Vec<std::time::Instant>,
}

/// A voice that ended by itself after it was working comes back, at most this
/// many times in REVIVE_WINDOW, so a broken setup never loops.
const REVIVE_MAX: usize = 3;
const REVIVE_WINDOW: std::time::Duration = std::time::Duration::from_secs(600);

impl AppState {
    fn begin_live_transition(&mut self) -> u64 {
        self.live_generation = self.live_generation.wrapping_add(1);
        self.live_error = None;
        self.live_connected = false;
        self.live_generation
    }

    /// Seconds to wait before bringing back a voice that ended by itself, or
    /// None when it should stay off (it never worked, or it keeps ending).
    fn revive_after(&mut self, now: std::time::Instant) -> Option<u64> {
        if !self.live_connected {
            return None;
        }
        self.live_revivals
            .retain(|t| now.duration_since(*t) < REVIVE_WINDOW);
        if self.live_revivals.len() >= REVIVE_MAX {
            return None;
        }
        self.live_revivals.push(now);
        Some(2u64 << (self.live_revivals.len() - 1)) // 2 s, 4 s, 8 s
    }

    fn live_update(&mut self, generation: u64, event: agent::live::LiveEvent) -> Option<AppEvent> {
        use agent::live::LiveEvent;
        if generation != self.live_generation {
            return None;
        }
        let status = match event {
            LiveEvent::ActiveKey(slot) => return Some(AppEvent::LiveActiveKey(slot)),
            LiveEvent::UserTranscript(t) => {
                self.live_error = None;
                return Some(AppEvent::LiveUpdate {
                    user: Some(t),
                    model: None,
                    status: None,
                });
            }
            LiveEvent::ModelTranscript(t) => {
                self.live_error = None;
                return Some(AppEvent::LiveUpdate {
                    user: None,
                    model: Some(t),
                    status: None,
                });
            }
            LiveEvent::Connected => {
                self.live_connected = true;
                "Listening…".to_owned()
            }
            LiveEvent::Status(status) => status,
            LiveEvent::Error(e) => {
                let status = format!("✗ {e}");
                self.live_error = Some(status.clone());
                return Some(AppEvent::LiveUpdate {
                    user: None,
                    model: None,
                    status: Some(status),
                });
            }
            LiveEvent::Stopped => self.live_error.take().unwrap_or_else(|| "idle".to_owned()),
        };
        self.live_error = None;
        Some(AppEvent::LiveUpdate {
            user: None,
            model: None,
            status: Some(status),
        })
    }

    fn new() -> Self {
        Self {
            live_generation: 0,
            live_error: None,
            no_agent: String::new(),
            listening: false,
            screenshot_path: None,
            live_connected: false,
            live_revivals: Vec::new(),
        }
    }
}

/// Shows what the agent reports in the window, through the event loop.
struct WindowSink(EventLoopProxy<AppEvent>);

impl WindowSink {
    fn call(&self, function: &str, args: &[serde_json::Value]) {
        self.0
            .send_event(AppEvent::AppJs(ipc::js_call(function, args)))
            .ok();
    }
}

impl agent::Sink for WindowSink {
    fn line(&self, line: &str) {
        self.0.send_event(AppEvent::AppJs(ipc::js_line(line))).ok();
    }
    fn step(&self, id: &str, line: &str) {
        self.call("ghostStep", &[json!(id), json!(line)]);
    }
    fn piece(&self, id: &str, text: &str) {
        self.call("ghostPiece", &[json!(id), json!(text)]);
    }
    fn ended(&self, id: &str, ok: bool, text: &str) {
        self.0
            .send_event(AppEvent::AppJs(ipc::js_answer(id, ok, text)))
            .ok();
        // The list of chats has it too now, if chats are kept.
        self.0.send_event(AppEvent::AppJs(ipc::history_js())).ok();
    }
    fn job_started(&self, id: &str, title: &str) {
        self.call("ghostJob", &[json!({ "id": id, "title": title })]);
    }
    fn speak(&self, text: &str) {
        self.0.send_event(AppEvent::IpcSpeak(text.to_owned())).ok();
    }
    fn artifact(&self, a: &serde_json::Value) {
        self.call("ghostArtifact", &[a.clone()]);
    }
    fn choice(&self, p: &agent::choice::Panel) {
        self.call("ghostChoice", &[json!(p)]);
    }
    fn ask(&self, a: &agent::choice::Ask) {
        self.call("ghostAsk", &[json!(a)]);
    }
    fn ask_over(&self, id: &str) {
        self.call("ghostAskOver", &[json!(id)]);
    }
    fn notify(&self, title: &str, body: &str) {
        self.0
            .send_event(AppEvent::AgentNotify(title.to_owned(), body.to_owned()))
            .ok();
    }
    fn takeover(&self, s: &serde_json::Value) {
        self.call("ghostTakeover", &[s.clone()]);
    }
    fn skills_updated(&self) {
        self.0.send_event(AppEvent::AgentJs(ipc::mcp_js(None))).ok();
    }
}

fn enable_per_monitor_dpi() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::HiDpi::{
            SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        };
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_err() {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetProcessDPIAware();
        }
    }
}

/// Check whether the current process is running with Windows Administrator privileges.
pub fn is_process_elevated() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::Security::{
            GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
        };
        use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elev as *mut _ as *mut std::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elev.TokenIsElevated != 0
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// True when this is the only Ghost. Otherwise the open Ghost's window is brought forward and
/// false is returned. The mutex is held until this process ends (Windows frees it then, also
/// after a crash).
fn one_ghost_only() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::core::HSTRING;
        use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS};
        use windows::Win32::System::Threading::CreateMutexW;
        let made = CreateMutexW(
            None,
            true,
            &HSTRING::from("Local\\Ghost.DesktopAssistant.OneInstance"),
        );
        let last = windows::core::Error::from_win32().code();
        // An elevated Ghost's mutex cannot even be opened by a normal one: that is "running" too.
        let other = match made {
            Ok(_) => last == ERROR_ALREADY_EXISTS.to_hresult(),
            Err(e) => e.code() == ERROR_ACCESS_DENIED.to_hresult(),
        };
        if other {
            let me = std::process::id();
            if let Some(w) = window_mgmt::list_windows().into_iter().find(|w| {
                w.pid != me
                    && w.title == "Ghost"
                    && w.process_name.eq_ignore_ascii_case("ghost.exe")
            }) {
                window_mgmt::focus_window(w.hwnd);
            }
            return false;
        }
    }
    true
}

/// Relaunch Ghost elevated as Administrator via UAC `runas` if not already elevated.
fn ensure_admin_elevation(admin_mode: bool) {
    if !admin_mode
        || is_process_elevated()
        || std::env::args().any(|a| a == "--no-elevate")
        || std::env::var("GHOST_NO_ELEVATE")
            .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        return;
    }
    #[cfg(windows)]
    unsafe {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let args: Vec<String> = std::env::args()
            .skip(1)
            .map(|a| {
                if a.contains(' ') || a.contains('"') {
                    format!("\"{}\"", a.replace('"', "\\\""))
                } else {
                    a
                }
            })
            .collect();
        let params_str = args.join(" ");
        let verb: Vec<u16> = "runas\0".encode_utf16().collect();
        let file: Vec<u16> = exe
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let params: Vec<u16> = params_str
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let res = ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            if params_str.is_empty() {
                PCWSTR::null()
            } else {
                PCWSTR(params.as_ptr())
            },
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        if (res.0 as isize) > 32 {
            std::process::exit(0);
        }
    }
}

/// Started from a terminal with options, Ghost writes to that terminal. Output that
/// goes to a pipe or file is left alone.
#[cfg(windows)]
fn use_parent_console() {
    use windows::core::w;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::Console::{
        AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE,
        STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    const READ_WRITE: u32 = 0xC000_0000;
    unsafe {
        let missing: Vec<_> = [
            (STD_OUTPUT_HANDLE, w!("CONOUT$")),
            (STD_ERROR_HANDLE, w!("CONOUT$")),
            (STD_INPUT_HANDLE, w!("CONIN$")),
        ]
        .into_iter()
        .filter(|(id, _)| GetStdHandle(*id).map(|h| h.0 == 0).unwrap_or(true))
        .collect();
        if missing.is_empty() || AttachConsole(ATTACH_PARENT_PROCESS).is_err() {
            return;
        }
        for (id, name) in missing {
            let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
            if let Ok(h) = CreateFileW(
                name,
                READ_WRITE,
                share,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                HANDLE::default(),
            ) {
                let _ = SetStdHandle(id, h);
            }
        }
    }
}

/// Whether anyone can see what is printed.
fn has_output() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Console::{GetStdHandle, STD_OUTPUT_HANDLE};
        return GetStdHandle(STD_OUTPUT_HANDLE)
            .map(|h| h.0 != 0)
            .unwrap_or(false);
    }
    #[cfg(not(windows))]
    true
}

/// Without a terminal, problems go to ghost.log (started afresh when it gets big).
fn start_logging() {
    let filter = |default: &str| std::env::var("GHOST_LOG").unwrap_or_else(|_| default.to_owned());
    if !has_output() {
        let path = Config::dir().join("ghost.log");
        let _ = std::fs::create_dir_all(Config::dir());
        let big = std::fs::metadata(&path)
            .map(|m| m.len() > 2_000_000)
            .unwrap_or(false);
        let file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(!big)
            .truncate(big)
            .open(&path);
        if let Ok(file) = file {
            tracing_subscriber::fmt()
                .with_ansi(false)
                .with_writer(Mutex::new(file))
                .with_env_filter(filter("ghost=warn"))
                .init();
            return;
        }
    }
    tracing_subscriber::fmt()
        .with_env_filter(filter("ghost=info"))
        .init();
}

/// A window app that cannot start must say so in a window.
fn show_fatal(msg: &str) {
    eprintln!("{msg}");
    #[cfg(windows)]
    if !has_output() {
        use windows::core::HSTRING;
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        unsafe {
            MessageBoxW(
                None,
                &HSTRING::from(msg),
                &HSTRING::from("Ghost could not start"),
                MB_OK | MB_ICONERROR,
            );
        }
    }
}

fn main() {
    #[cfg(windows)]
    if std::env::args().len() > 1 {
        use_parent_console();
    }
    enable_per_monitor_dpi();
    std::panic::set_hook(Box::new(|info| {
        let msg = format!("Ghost panic: {info}\n");
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(Config::dir().join("ghost_crash.log"))
            .and_then(|mut f| std::io::Write::write_all(&mut f, msg.as_bytes()));
        eprintln!("{msg}");
    }));
    if let Some(code) = cli::try_run() {
        std::process::exit(code);
    }
    if let Err(e) = run_app() {
        show_fatal(&format!("Ghost: fatal error: {e:#}"));
        std::process::exit(1);
    }
}

fn run_app() -> Result<()> {
    // ── Logging ───────────────────────────────────────────────────────────────
    start_logging();

    tracing::info!("Ghost starting…");

    // ── Config ────────────────────────────────────────────────────────────────
    let cfg_loaded = Config::load().unwrap_or_default();
    ensure_admin_elevation(cfg_loaded.admin_mode);
    // One Ghost at a time: a second one ran every reminder, every scheduled job and every
    // voice twice. Starting it again brings the open one forward instead.
    if !one_ghost_only() {
        tracing::info!("Ghost is already running; brought it forward and left.");
        return Ok(());
    }
    let config = Arc::new(Mutex::new(cfg_loaded));

    // Ensure config dir exists
    let _ = std::fs::create_dir_all(Config::dir());

    // ── Event loop ────────────────────────────────────────────────────────────
    let event_loop: EventLoop<AppEvent> = EventLoop::with_user_event();
    let proxy = event_loop.create_proxy();
    GLOBAL_PROXY.set(proxy.clone()).ok();

    // ── Main window (full desktop app — floating overlay popup removed) ───────
    let wv_root = Config::dir().join("webview2");
    let _ = std::fs::create_dir_all(&wv_root);
    // Prune stale per-PID fallback WebView2 folders older than 1 hour.
    if let Ok(entries) = std::fs::read_dir(&wv_root) {
        let cutoff = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with("p-") {
                if let Ok(meta) = entry.metadata() {
                    if meta.modified().map(|m| m < cutoff).unwrap_or(false) {
                        let _ = std::fs::remove_dir_all(entry.path());
                    }
                }
            }
        }
    }
    let html_main = app_html();
    let make_window = || {
        WindowBuilder::new()
            .with_title("Ghost")
            .with_window_icon(window_icon())
            .with_inner_size(LogicalSize::new(1280.0, 820.0))
            .with_min_inner_size(LogicalSize::new(720.0, 520.0))
            .with_visible(true)
            .build(&event_loop)
    };
    let build_wv = |ctx: &mut WebContext| -> Result<wry::webview::WebView> {
        let win = make_window()?;
        let proxy_app = proxy.clone();
        let wv = WebViewBuilder::new(win)?
            .with_web_context(ctx)
            .with_html(&html_main)?
            .with_initialization_script(INIT_SCRIPT)
            .with_ipc_handler(move |_win, msg: String| {
                ipc::handle_message(&proxy_app, msg, true);
            })
            .build()?;
        Ok(wv)
    };
    let mut primary_ctx = WebContext::new(Some(wv_root.join("main")));
    let app_view = match build_wv(&mut primary_ctx) {
        Ok(wv) => wv,
        Err(e) => {
            tracing::warn!(
                "Primary WebView2 profile busy ({e:#}), retrying with isolated WebContext"
            );
            let mut fallback_ctx =
                WebContext::new(Some(wv_root.join(format!("p-{}", std::process::id()))));
            build_wv(&mut fallback_ctx)
                .context("Ghost's window could not open. It needs the Microsoft Edge WebView2 Runtime, which Windows 11 has and some Windows 10 PCs lack: install it from https://go.microsoft.com/fwlink/p/?LinkId=2124703 and start Ghost again")?
        }
    };
    overlay::bring_to_front(app_view.window());
    let app_id = app_view.window().id();
    audio::set_microphone(&config.lock().unwrap().microphone);
    // Dev mode: the same UI, wired to this backend, in a normal browser on localhost.
    if let Some(i) = std::env::args().position(|x| x == "--serve") {
        let port = std::env::args()
            .nth(i + 1)
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(8780);
        let html = app_html();
        match devserve::start(port, proxy.clone(), html.clone(), html, INIT_SCRIPT) {
            Ok(url) => {
                tracing::info!("dev server: open {url}");
                println!("Ghost dev server: {url}");
                let _ = winrt_interop::launch_uri(&url);
            }
            Err(e) => tracing::error!("dev server: {e:#}"),
        }
    }

    tracing::info!("WebView2 created");

    // ── Hotkeys ───────────────────────────────────────────────────────────────
    {
        let c = config.lock().unwrap();
        let mut combos = vec![
            hotkey::Combo {
                mods: c.hotkey_mods,
                vk: c.hotkey_code,
                action: hotkey::Action::Talk,
            },
            hotkey::Combo {
                mods: c.overlay_hotkey_mods,
                vk: c.overlay_hotkey_code,
                action: hotkey::Action::ToggleOverlay,
            },
        ];
        if c.dictate_hotkey_code >= 0 {
            combos.push(hotkey::Combo {
                mods: c.dictate_hotkey_mods,
                vk: c.dictate_hotkey_code as u32,
                action: hotkey::Action::Dictate,
            });
        }
        hotkey::start(proxy.clone(), combos, c.talk_mode == "toggle");
    }

    // ── Tray ──────────────────────────────────────────────────────────────────
    tray::start(proxy.clone())?;

    // ── OS-level WinEvent Hooks & Asynchronous Input Monitoring ───────────────
    win_hook::start_os_hooks();
    input_monitor::start_input_monitor();
    let initial_cfg = config.lock().unwrap().clone();

    // ── Agent runtime ─────────────────────────────────────────────────────────
    let mut no_agent = String::new();
    let agent_rt = match AgentRuntime::new(Arc::new(WindowSink(proxy.clone())), initial_cfg.clone())
    {
        Ok(rt) => {
            match rt.provider_ready(&initial_cfg) {
                Ok(()) => tracing::info!("agent runtime ready"),
                Err(e) => tracing::warn!("the agent has no model to work with yet: {e:#}"),
            }
            rt.start_background();
            // MCP servers from %APPDATA%\Ghost\mcp.json connect in the background.
            agent::mcp::manager().sync();
            Some(Arc::new(rt))
        }
        Err(e) => {
            tracing::error!("the agent could not start: {e:#}");
            no_agent = format!("Ghost's agent could not start: {e:#}");
            None
        }
    };

    // ── App state ─────────────────────────────────────────────────────────────
    let state = Arc::new(Mutex::new(AppState {
        no_agent,
        ..AppState::new()
    }));

    // ── Run event loop ────────────────────────────────────────────────────────
    let agent_rt_ev = agent_rt.clone();
    let config_ev = config.clone();
    let state_ev = state.clone();

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            // ── Window close: hide to the tray; Quit is in the tray menu ───────
            Event::WindowEvent {
                window_id,
                event: WindowEvent::CloseRequested,
                ..
            } if window_id == app_id => {
                app_view.window().set_visible(false);
            }

            // ── User events ───────────────────────────────────────────────────
            Event::UserEvent(app_event) => {
                handle_app_event(
                    app_event,
                    &app_view,
                    agent_rt_ev.as_deref(),
                    &config_ev,
                    &state_ev,
                    control_flow,
                );
            }

            _ => {}
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn handle_app_event(
    event: AppEvent,
    app: &wry::webview::WebView,
    agent_rt: Option<&AgentRuntime>,
    config: &Arc<Mutex<Config>>,
    state: &Arc<Mutex<AppState>>,
    control_flow: &mut ControlFlow,
) {
    match event {
        // ── Hotkey pressed ────────────────────────────────────────────────────
        AppEvent::HotkeyDown(id) => {
            if id == HOTKEY_ID_TALK as u32 {
                let is_live = agent_rt.map(|rt| rt.live_active()).unwrap_or(false);
                proxy_clone(config)
                    .send_event(AppEvent::LiveToggle(!is_live))
                    .ok();
            }
        }

        AppEvent::KeepOnTop | AppEvent::HideOverlay => {}

        AppEvent::ToggleOverlay => {
            if app.window().is_visible() && !app.window().is_minimized() {
                app.window().set_visible(false);
            } else {
                app.window().set_visible(true);
                app.window().set_minimized(false);
                overlay::bring_to_front(app.window());
            }
        }

        // ── Hotkey released – no-op for Talk (Live mode uses toggle on Down) ─
        AppEvent::HotkeyUp(id) => {
            hotkey::reset_down(id);
        }

        AppEvent::LiveToggle(start) => {
            let generation = state.lock().unwrap().begin_live_transition();
            if start {
                if let Some(rt) = agent_rt {
                    let proxy = proxy_clone(config);
                    let cfg = config.lock().unwrap().clone();
                    rt.live_start(cfg, move |ev| {
                        proxy
                            .send_event(AppEvent::LiveSessionEvent(generation, ev))
                            .ok();
                    });
                    let _ = eval_app(
                        app,
                        "ghostLiveStatus({\"status\":\"Starting Pipecat…\",\"active\":true})",
                    );
                } else {
                    let _ = eval_app(app, "ghostLiveStatus({\"status\":\"✗ Agent runtime unavailable\",\"active\":false})");
                }
            } else {
                if let Some(rt) = agent_rt {
                    rt.live_stop();
                }
                let bg = agent_rt.map(|rt| rt.active_bg_count()).unwrap_or(0);
                let msg = if bg > 0 {
                    format!("Frontier stopped — {bg} background agent(s) still running")
                } else {
                    "idle".to_owned()
                };
                let _ = eval_app(
                    app,
                    &format!(
                        "ghostLiveStatus({{\"status\":{},\"active\":false,\"bg_running\":{}}})",
                        serde_json::json!(msg),
                        bg
                    ),
                );
            }
        }

        AppEvent::LiveMute(muted) => {
            if let Some(rt) = agent_rt {
                rt.live_mute(muted);
            }
        }

        AppEvent::LiveScreen(enabled) => {
            if let Some(rt) = agent_rt {
                rt.live_screen(enabled);
            }
        }

        AppEvent::GhostTabToggle(active) => {
            if let Some(rt) = agent_rt {
                let status = match rt.ghosttab_toggle(active) {
                    Ok(msg) => {
                        if active {
                            format!("GhostTab ready ({})", agent::text::preview(&msg, 48))
                        } else {
                            "GhostTab stopped".to_owned()
                        }
                    }
                    Err(e) => format!("✗ GhostTab error: {e:#}"),
                };
                let js = format!(
                    "ghostLiveStatus({{\"status\":{}}})",
                    serde_json::json!(status),
                );
                let _ = eval_app(app, &js);
            }
        }

        AppEvent::LiveSessionEvent(generation, event) => {
            let ended = matches!(event, agent::live::LiveEvent::Stopped);
            let (update, revive) = {
                let mut st = state.lock().unwrap();
                // Stopped for the current session means it ended by itself: a
                // user stop or a restart starts a new generation first.
                let revive = (ended && generation == st.live_generation)
                    .then(|| st.revive_after(std::time::Instant::now()))
                    .flatten();
                (st.live_update(generation, event), revive)
            };
            if let Some(update) = update {
                handle_app_event(update, app, agent_rt, config, state, control_flow);
            }
            if let Some(secs) = revive {
                tracing::warn!("voice ended by itself; bringing it back in {secs} s");
                let _ = eval_app(
                    app,
                    &format!(
                        "ghostLiveStatus({{\"status\":{},\"active\":false}})",
                        serde_json::json!(format!("Voice dropped — reconnecting in {secs} s…"))
                    ),
                );
                let proxy = proxy_clone(config);
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(secs));
                    proxy.send_event(AppEvent::LiveRevive(generation)).ok();
                });
            }
        }

        AppEvent::LiveRevive(generation) => {
            // Only if nothing happened meanwhile: the user did not turn the
            // voice on or off, and no other session started.
            let same = state.lock().unwrap().live_generation == generation;
            let idle = agent_rt.map(|rt| !rt.live_active()).unwrap_or(false);
            if same && idle {
                handle_app_event(
                    AppEvent::LiveToggle(true),
                    app,
                    agent_rt,
                    config,
                    state,
                    control_flow,
                );
            }
        }
        AppEvent::LiveUpdate {
            user,
            model,
            status,
        } => {
            if let Some(t) = user {
                let js = format!(
                    "ghostLiveTranscript({{\"role\":\"user\",\"text\":{}}})",
                    serde_json::json!(t)
                );
                let _ = eval_app(app, &js);
            }
            if let Some(t) = model {
                let js = format!(
                    "ghostLiveTranscript({{\"role\":\"model\",\"text\":{}}})",
                    serde_json::json!(t)
                );
                let _ = eval_app(app, &js);
            }
            if let Some(s) = status {
                let is_live = agent_rt.map(|rt| rt.live_active()).unwrap_or(false);
                let is_screen = agent_rt.map(|rt| rt.live_screen_active()).unwrap_or(false);
                let bg = agent_rt.map(|rt| rt.active_bg_count()).unwrap_or(0);
                let js = format!(
                    "ghostLiveStatus({{\"status\":{},\"active\":{},\"screen_sharing\":{},\"bg_running\":{}}})",
                    serde_json::json!(s),
                    is_live,
                    is_screen,
                    bg
                );
                let _ = eval_app(app, &js);
                if s == "Listening…" || s == "idle" {
                    let _ = eval_app(app, &ipc::history_js());
                }
            }
        }
        AppEvent::LiveActiveKey(slot) => {
            if (1..=agent::gateway::LIVE_API_SLOTS).contains(&slot) {
                let dir = Config::dir();
                let _ = agent::gateway::rotate_live_api_slot(&dir, Some(slot - 1));
                if let Ok(gw) = agent::gateway::Gateway::load(&dir) {
                    let _ = eval_app(
                        app,
                        &format!("ghostGateway({})", agent::gateway::status_json(&gw, &dir)),
                    );
                }
                let _ = eval_app(
                    app,
                    &format!("ghostLiveStatus({{\"active_slot\":{}}})", slot),
                );
            }
        }
        AppEvent::LiveApiSlotOp { op, slot, value } => {
            let dir = Config::dir();
            if !(1..=agent::gateway::LIVE_API_SLOTS).contains(&slot) {
                let _ = eval_app(app, &ipc::js_line("✗ Invalid API key slot (must be 1..5)."));
                return;
            }
            let slot_0 = slot - 1;
            let vault_name = agent::gateway::live_slot_vault_name(slot_0);
            let mut note: Option<String> = None;
            match op.as_str() {
                "set" => {
                    let trimmed = value.trim();
                    if trimmed.is_empty() {
                        note = Some("Paste an API key first".into());
                    } else if let Err(e) = agent::vault::set(&dir, vault_name, trimmed) {
                        note = Some(format!("Key save failed: {e:#}"));
                    } else {
                        if let Ok(mut gw) = agent::gateway::Gateway::load(&dir) {
                            let cur_has = agent::gateway::live_slot_key(
                                &dir,
                                gw.live_api_slot % agent::gateway::LIVE_API_SLOTS,
                            )
                            .is_some();
                            if !cur_has || slot_0 == 0 && gw.live_api_slot == 0 {
                                gw.live_api_slot = slot_0;
                                let _ = gw.save(&dir);
                            }
                        }
                        note = Some(format!("Saved Live API Slot {slot} to Windows DPAPI vault"));
                    }
                }
                "clear" => {
                    let _ = agent::vault::remove(&dir, vault_name);
                    if let Ok(mut gw) = agent::gateway::Gateway::load(&dir) {
                        if gw.live_api_slot == slot_0 {
                            gw.live_api_slot = agent::gateway::live_api_keys(&dir)
                                .first()
                                .map(|(i, _)| *i)
                                .unwrap_or(0);
                            let _ = gw.save(&dir);
                        }
                    }
                    note = Some(format!("Cleared Live API Slot {slot}"));
                }
                "select" => {
                    if agent::gateway::live_slot_key(&dir, slot_0).is_some() {
                        if let Ok(()) =
                            agent::gateway::rotate_live_api_slot(&dir, Some(slot_0)).map(|_| ())
                        {
                            if let Some(rt) = agent_rt {
                                rt.live_switch_key(slot);
                            }
                            note = Some(format!(
                                "Switched active Live Online Brain API to Slot {slot}"
                            ));
                        }
                    } else {
                        note = Some(format!("Slot {slot} has no API key saved yet"));
                    }
                }
                _ => {}
            }
            if let Ok(gw) = agent::gateway::Gateway::load(&dir) {
                let mut v = agent::gateway::status_json(&gw, &dir);
                if let Some(n) = &note {
                    v["note"] = serde_json::json!(n);
                }
                let _ = eval_app(app, &format!("ghostGateway({v})"));
                let voice_v = serde_json::json!({
                    "ready": !agent::gateway::live_api_keys(&dir).is_empty() || agent::voice::enabled_in(&dir, &config.lock().unwrap()),
                    "gemini_ready": !agent::gateway::live_api_keys(&dir).is_empty(),
                    "note": note,
                });
                let _ = eval_app(app, &format!("ghostVoice({voice_v})"));
            }
        }
        AppEvent::OperatorRun(id) => {
            match agent_rt {
                Some(rt) => rt.operator_run(&id),
                None => {
                    let _ = eval_app(app, &ipc::js_line("✗ Operators need a model provider (add a key on the Model gateway page)."));
                }
            }
        }
        AppEvent::VoiceReset => {
            if let Some(rt) = agent_rt {
                rt.voice_reset();
            }
        }

        AppEvent::DictateToggle(on) => {
            let proxy = proxy_clone(config);
            if on {
                // Nothing is read aloud while the user is dictating.
                speech::stop();
                state.lock().unwrap().listening = true;
                audio::start_capture(proxy.clone());
                let _ = eval_app(app, &ipc::js_listening(true));
            } else {
                state.lock().unwrap().listening = false;
                let _ = eval_app(app, &ipc::js_listening(false));
                let (samples, cap_err) = audio::stop_capture();
                if let Some(err) = cap_err.filter(|_| samples.is_empty()) {
                    proxy.send_event(AppEvent::Dictated(Err(err))).ok();
                } else {
                    // The whole clip goes to Gemini once: one request, the full sentence
                    // in context, Hindi written the way Hinglish is typed.
                    let cfg_clone = config.lock().unwrap().clone();
                    std::thread::Builder::new()
                        .name("ghost-dictate".into())
                        .spawn(move || {
                            let res = speech::transcribe(&samples, &cfg_clone, true)
                                .map_err(|e| format!("{e:#}"));
                            proxy.send_event(AppEvent::Dictated(res)).ok();
                        })
                        .ok();
                }
            }
        }

        AppEvent::Dictated(heard) => {
            use speech::Heard;
            match heard {
                Ok(Heard::Text(text)) => {
                    let _ = eval_app(app, &ipc::js_transcript(&text));
                }
                Ok(Heard::TooShort) => {
                    let _ = eval_app(
                        app,
                        &ipc::js_listen_cancel("Speak a bit longer while recording"),
                    );
                }
                Ok(Heard::Silent) => {
                    let _ = eval_app(
                        app,
                        &ipc::js_listen_cancel("Microphone is silent — check it isn't muted"),
                    );
                }
                Ok(Heard::NoWords) => {
                    let _ = eval_app(
                        app,
                        &ipc::js_listen_cancel(
                            "No words detected — try speaking closer to the mic",
                        ),
                    );
                }
                Err(e) => {
                    tracing::error!("dictation error: {e}");
                    let _ = eval_app(
                        app,
                        &ipc::js_listen_cancel(&format!("Speech recognition failed: {e}")),
                    );
                }
            }
        }

        // ── Show main window (no floating overlay popup) ──────────────────────
        AppEvent::ShowOverlay | AppEvent::ShowApp => {
            app.window().set_visible(true);
            app.window().set_minimized(false);
            overlay::bring_to_front(app.window());
        }

        AppEvent::IpcGateway(change) => {
            let dir = Config::dir();
            let result = agent::gateway::Gateway::load(&dir).and_then(|mut gw| {
                if let Some(op) = &change {
                    gw.apply(op)?;
                    gw.save(&dir)?;
                }
                Ok(gw)
            });
            match result {
                Ok(gw) => {
                    let _ = eval_app(
                        app,
                        &format!("ghostGateway({})", agent::gateway::status_json(&gw, &dir)),
                    );
                }
                Err(e) => {
                    if let Ok(gw) = agent::gateway::Gateway::load(&dir) {
                        let _ = eval_app(
                            app,
                            &format!("ghostGateway({})", agent::gateway::status_json(&gw, &dir)),
                        );
                    }
                    let _ = eval_app(app, &ipc::js_line(&format!("· Gateway: {e}")));
                }
            }
        }

        // ── IPC from WebView ──────────────────────────────────────────────────
        AppEvent::IpcReady(from_app) => {
            if !from_app {
                return;
            }
            tracing::info!("main window ready");
            let cfg = config.lock().unwrap();
            let init = json!({
                "hotkey_label": cfg.hotkey_label,
                "box_w": cfg.box_w,
                "box_h": cfg.box_h,
                "dictate_hotkey_label": cfg.dictate_hotkey_label,
                "overlay_hotkey_label": cfg.overlay_hotkey_label,
                "theme": cfg.theme,
                "accent": cfg.accent,
                "talk_mode": cfg.talk_mode,
                "answer_style": cfg.answer_style,
                "voice_brain": cfg.voice_brain,
                "voice_model": cfg.voice_model,
                "voice_name": cfg.voice_name,
                "voice_ready": agent::voice::ready(&Config::dir()),
                "corner": cfg.corner,
                "ui_prefs": cfg.ui_prefs,
                "overlay_prefs": cfg.overlay_prefs,
                "tiny_fold": cfg.tiny_fold,
                "auto_minimize": cfg.auto_minimize,
                "speak": cfg.speak,
                "live_active": agent_rt.map(|rt| rt.live_active()).unwrap_or(false),
                "live_screen": agent_rt.map(|rt| rt.live_screen_active()).unwrap_or(false),
                "bg_running": agent_rt.map(|rt| rt.active_bg_count()).unwrap_or(0),
                "quick_tools": cfg.quick_tools,
                "paused": cfg.paused,
                "save_chats": cfg.save_chats,
                "memory_dir": cfg.memory_vault_dir().display().to_string(),
                "ui_language": cfg.ui_language,
                "version": env!("CARGO_PKG_VERSION"),
            });
            let _ = eval_app(app, &format!("ghostInit({})", init));
            let _ = eval_app(app, &ipc::history_js());
        }

        AppEvent::IpcSubmit { id, text } => {
            // Only its size: the log is no place for what the user writes.
            tracing::info!("request {id}: {} characters", text.chars().count());
            let Some(rt) = agent_rt else {
                let _ = eval_app(
                    app,
                    &ipc::js_answer(&id, false, &state.lock().unwrap().no_agent),
                );
                return;
            };
            let shot = state.lock().unwrap().screenshot_path.take();
            let plain = shot.is_none() && !text.trim_start().starts_with('/');
            let cfg = config.lock().unwrap().clone();
            if plain && rt.live_active() {
                // The Live session answers it, and shows both in its own transcript.
                rt.live_text(text);
                let _ = eval_app(
                    app,
                    &ipc::js_call("ghostAnswer", &[json!({ "id": id, "live": true })]),
                );
            } else if plain && agent::voice::enabled(&cfg) {
                // The brain answers, and hands big work on to the main agent.
                rt.exchange(&id, Said::Text(text), cfg);
            } else {
                rt.run(&id, &text, shot.as_deref(), cfg);
            }
        }

        AppEvent::IpcChoose {
            panel_id,
            option_id,
        } => {
            if let Some(rt) = agent_rt {
                if let Err(e) = rt.choose(&panel_id, &option_id) {
                    let _ = eval_app(app, &notice_js("Ghost", &e.to_string()));
                }
            }
        }

        AppEvent::IpcAnswer { id, text } => {
            if let Some(rt) = agent_rt {
                if let Err(e) = rt.answer(&id, &text) {
                    let _ = eval_app(app, &notice_js("Ghost", &e.to_string()));
                }
            }
        }

        AppEvent::IpcDismiss(id) => {
            if let Some(rt) = agent_rt {
                rt.dismiss(&id);
            }
        }

        AppEvent::AppJs(js) | AppEvent::AgentJs(js) => {
            let _ = eval_app(app, &js);
        }

        AppEvent::AgentNotify(title, body) => {
            if let Err(e) = winrt_interop::show_toast_notification(&title, &body) {
                tracing::debug!("WinRT toast notification skipped/fallback: {e:#}");
            }
            let bg = agent_rt.map(|rt| rt.active_bg_count()).unwrap_or(0);
            let _ = eval_app(
                app,
                &format!(
                    "ghostLiveStatus({{\"bg_running\":{}}});{}",
                    bg,
                    ipc::history_js()
                ),
            );
            let _ = eval_app(app, &notice_js(&title, &body));
        }

        AppEvent::IpcCancel => {
            // Stop ONLY the foreground/frontier run; background agent tasks keep executing.
            if let Some(rt) = agent_rt {
                rt.stop();
            }
            audio::stop_capture();
            speech::stop();
            state.lock().unwrap().listening = false;
            hotkey::reset_down(HOTKEY_ID_TALK as u32);
            let _ = eval_app(app, &ipc::js_listening(false));
            let bg = agent_rt.map(|rt| rt.active_bg_count()).unwrap_or(0);
            if bg > 0 {
                let _ = eval_app(app, &format!("ghostLiveStatus({{\"bg_running\":{}}})", bg));
            }
        }

        AppEvent::IpcSetConfig(key, value) => {
            let mut cfg = config.lock().unwrap();
            if let Some(b) = value.as_bool() {
                cfg.set_bool(&key, b);
                cfg.save().ok();
                if key == "speak" && !b {
                    speech::stop();
                }
            } else if let Some(s) = value.as_str() {
                if cfg.set_str(&key, s) {
                    cfg.save().ok();
                    if key == "microphone" {
                        audio::set_microphone(&cfg.microphone);
                    }
                    if key == "theme" || key == "accent" {
                        let _ = eval_app(
                            app,
                            &format!("ghostTheme({}, {})", json!(cfg.theme), json!(cfg.accent)),
                        );
                    }
                }
            } else if key == "quick_tools" {
                if let Some(arr) = value.as_array() {
                    let list: Vec<String> = arr
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect();
                    cfg.set_quick_tools(list);
                    cfg.save().ok();
                    if let Some(rt) = agent_rt {
                        rt.set_config(cfg.clone());
                        if rt.live_active() {
                            proxy_clone(config)
                                .send_event(AppEvent::LiveToggle(true))
                                .ok();
                        }
                    }
                    return;
                }
            }
            if let Some(rt) = agent_rt {
                rt.set_config(cfg.clone());
            }
        }

        AppEvent::IpcScreenshot => match screen::capture_screen() {
            Ok(path) => {
                let path_str = path.to_string_lossy().to_string();
                state.lock().unwrap().screenshot_path = Some(path_str.clone());
                let js = format!("ghostScreenshot(\"{}\")", path_str.replace('\\', "\\\\"));
                let _ = eval_app(app, &js);
            }
            Err(e) => {
                tracing::error!("screenshot: {e:#}");
            }
        },

        AppEvent::IpcResize(_, _) | AppEvent::IpcFit(_, _) | AppEvent::IpcDragStart => {}

        AppEvent::IpcOpenUrl(url) => {
            if is_openable_link(&url) {
                if let Err(e) = winrt_interop::launch_uri(&url) {
                    tracing::warn!("open link: {e:#}");
                }
            }
        }

        AppEvent::IpcSpeak(text) => {
            let cfg = config.lock().unwrap();
            speech::speak(&text, &cfg.voice_name, cfg.voice_rate);
        }

        // ── Tray menu ─────────────────────────────────────────────────────────
        AppEvent::TrayMenu(id) => match id {
            tray::MENU_OPEN_APP => {
                app.window().set_visible(true);
                app.window().set_minimized(false);
                overlay::bring_to_front(app.window());
            }
            tray::MENU_SETTINGS => {
                app.window().set_visible(true);
                app.window().set_minimized(false);
                overlay::bring_to_front(app.window());
                let _ = eval_app(app, "go('settings')");
            }
            tray::MENU_PAUSE => {
                let mut cfg = config.lock().unwrap();
                cfg.paused = !cfg.paused;
                cfg.save().ok();
                if let Some(rt) = agent_rt {
                    rt.set_config(cfg.clone());
                }
            }
            tray::MENU_QUIT => {
                state.lock().unwrap().begin_live_transition(); // the voice ending now is no crash
                if let Some(rt) = agent_rt {
                    rt.shutdown();
                }
                tray::remove();
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        },

        AppEvent::Quit => {
            state.lock().unwrap().begin_live_transition(); // the voice ending now is no crash
            if let Some(rt) = agent_rt {
                rt.shutdown();
            }
            tray::remove();
            *control_flow = ControlFlow::Exit;
        }

        _ => {}
    }
}

/// Global proxy store so background threads can send events without borrow issues.
static GLOBAL_PROXY: OnceCell<EventLoopProxy<AppEvent>> = OnceCell::new();

fn proxy_clone(_config: &Arc<Mutex<Config>>) -> EventLoopProxy<AppEvent> {
    GLOBAL_PROXY.get().expect("proxy not set").clone()
}

/// Run a script in the main window (and in browser pages of dev mode).
fn eval_app(w: &wry::webview::WebView, js: &str) -> wry::Result<()> {
    devserve::push(devserve::Target::App, js);
    w.evaluate_script(js)
}

/// A short notice in the window (a toast), shown on whichever page is open.
fn notice_js(title: &str, body: &str) -> String {
    format!(
        "ghostNotice({}, {})",
        serde_json::to_string(title).unwrap_or_default(),
        serde_json::to_string(body).unwrap_or_default()
    )
}

/// Ghost's orb logo as the window and taskbar icon.
fn window_icon() -> Option<tao::window::Icon> {
    let decoder = png::Decoder::new(&include_bytes!("../ui/logo-64.png")[..]);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    buf.truncate(info.buffer_size());
    tao::window::Icon::from_rgba(buf, info.width, info.height).ok()
}

/// The full desktop app page, with the engine inlined.
fn app_html() -> String {
    include_str!("../ui/app.html")
        .replace("<!--ENGINE-->", &engine_script())
        // The Home room (ui/room.js): its own file, so the classic Home stays untouched.
        .replace(
            "<!--ROOM-->",
            &format!("<script>\n{}\n</script>", include_str!("../ui/room.js")),
        )
}

fn engine_script() -> String {
    let engine: String = include_str!("../ui/orbs.js")
        .lines()
        .filter(|l| !l.trim_start().starts_with("export {"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "<script>(function(){{\n{engine}\nwindow.GhostEngine = {{ resolvePreset, paintFrame, MODE_FRAMES, STATE_TO_MODE, markdown, shut }};\n}})();</script>"
    )
}

fn is_openable_link(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:"))
        && !url.chars().any(char::is_control)
}

#[cfg(test)]
mod page_tests {
    use super::*;

    #[test]
    fn live_status_ignores_previous_sessions_and_retains_terminal_error() {
        use agent::live::LiveEvent;
        let mut state = AppState::new();
        let previous = state.begin_live_transition();
        let current = state.begin_live_transition();
        for event in [
            LiveEvent::ActiveKey(2),
            LiveEvent::Stopped,
            LiveEvent::ModelTranscript("late".into()),
        ] {
            assert!(state.live_update(previous, event).is_none());
        }
        state.live_update(current, LiveEvent::Error("device unavailable".into()));
        assert!(matches!(state.live_update(current, LiveEvent::Stopped),
            Some(AppEvent::LiveUpdate { status: Some(s), .. }) if s.contains("device unavailable")));
        let restarted = state.begin_live_transition();
        state.live_update(restarted, LiveEvent::Error("temporary".into()));
        state.live_update(restarted, LiveEvent::Connected);
        assert!(matches!(state.live_update(restarted, LiveEvent::Stopped),
            Some(AppEvent::LiveUpdate { status: Some(s), .. }) if s == "idle"));
    }

    #[test]
    fn a_dropped_voice_comes_back_a_few_times() {
        use agent::live::LiveEvent;
        let mut state = AppState::new();
        let now = std::time::Instant::now();
        let g = state.begin_live_transition();
        assert_eq!(
            state.revive_after(now),
            None,
            "a voice that never connected stays off"
        );
        state.live_update(g, LiveEvent::Connected);
        assert_eq!(state.revive_after(now), Some(2));
        state.begin_live_transition();
        state.live_connected = true;
        assert_eq!(state.revive_after(now), Some(4));
        assert_eq!(state.revive_after(now), Some(8));
        assert_eq!(state.revive_after(now), None, "it keeps dropping: stay off");
        let later = now + REVIVE_WINDOW + std::time::Duration::from_secs(1);
        assert_eq!(
            state.revive_after(later),
            Some(2),
            "old drops stop counting"
        );
    }

    #[test]
    fn app_page_and_icon() {
        let html = app_html();
        assert!(html.contains("window.GhostEngine") && !html.contains("<!--ENGINE-->"));
        assert!(!html.contains("__INVENTORY__"));
        assert!(window_icon().is_some(), "logo-64.png must decode to RGBA");
    }

    #[test]
    fn only_web_links_open() {
        assert!(is_openable_link("https://example.com/a?b=1"));
        assert!(is_openable_link("mailto:someone@example.com"));
        assert!(!is_openable_link("javascript:alert(1)"));
        assert!(!is_openable_link("file:///C:/Windows/system32/calc.exe"));
        assert!(!is_openable_link("ms-settings:privacy"));
        assert!(!is_openable_link("https://example.com/\n"));
    }
}

const INIT_SCRIPT: &str = r#"
// Ghost IPC bridge
window.ghostIpc = {
    postMessage: function(msg) {
        window.ipc.postMessage(typeof msg === 'string' ? msg : JSON.stringify(msg));
    }
};

// Called by Rust with a line that belongs to no request of the user's
window.ghostLine = function(line) {
    if (window.ui && window.ui.line) window.ui.line(line);
};

// What becomes of a request (or a job it handed on), by its id: a step, the next piece of the
// answer, its end. And when a question is not open any more.
window.ghostStep    = function(id, line) { if (window.ui && window.ui.step) window.ui.step(id, line); };
window.ghostPiece   = function(id, text) { if (window.ui && window.ui.piece) window.ui.piece(id, text); };
window.ghostAnswer  = function(a) { if (window.ui && window.ui.answer) window.ui.answer(a); };
window.ghostJob     = function(j) { if (window.ui && window.ui.job) window.ui.job(j); };
window.ghostAskOver = function(id) { if (window.ui && window.ui.askOver) window.ui.askOver(id); };

// Called by Rust when listening starts/stops
window.ghostListeningStart  = function() { if (window.ui && window.ui.listenStart) window.ui.listenStart(); };
window.ghostListeningStop   = function() { if (window.ui && window.ui.listenStop)  window.ui.listenStop(); };
window.ghostListenCancel    = function(m) { if (window.ui && window.ui.listenCancel) window.ui.listenCancel(m); };

// Called by Rust with live transcript
window.ghostTranscript = function(text) { if (window.ui && window.ui.transcript) window.ui.transcript(text); };

// Called by Rust with screenshot path
window.ghostScreenshot = function(path) { if (window.ui && window.ui.screenshot) window.ui.screenshot(path); };

// Called by Rust when WebView is ready to receive init data
window.ghostInit = function(cfg) { if (window.ui && window.ui.init) window.ui.init(cfg); };

// Theme and gateway updates pushed to both windows
window.ghostTheme   = function(t, a) { if (window.ui && window.ui.theme) window.ui.theme(t, a); };
window.ghostGateway = function(g) { if (window.ui && window.ui.gateway) window.ui.gateway(g); };
window.ghostTools   = function(t) { if (window.ui && window.ui.tools) window.ui.tools(t); };
window.ghostToolTest = function(r) { if (window.ui && window.ui.toolTest) window.ui.toolTest(r); };
window.ghostMcp     = function(m) { if (window.ui && window.ui.mcp) window.ui.mcp(m); };
window.ghostInbound = function(d) { if (window.ui && window.ui.inbound) window.ui.inbound(d); };
window.ghostMemory  = function(d) { if (window.ui && window.ui.memory) window.ui.memory(d); };
window.ghostTasks   = function(d) { if (window.ui && window.ui.tasks) window.ui.tasks(d); };
window.ghostTakeover = function(d) { if (window.ui && window.ui.takeover) window.ui.takeover(d); };
window.ghostGridPreview = function(d) { if (window.ui && window.ui.gridPreview) window.ui.gridPreview(d); };
window.ghostVault   = function(d) { if (window.ui && window.ui.vault) window.ui.vault(d); };
window.ghostModels = function(m) { if (window.ui && window.ui.models) window.ui.models(m); };
window.ghostHome = function(d) { if (window.ui && window.ui.home) window.ui.home(d); };
window.ghostMics = function(m) { if (window.ui && window.ui.mics) window.ui.mics(m); };
window.ghostOperators = function(o) { if (window.ui && window.ui.operators) window.ui.operators(o); };
window.ghostTraces = function(t) { if (window.ui && window.ui.traces) window.ui.traces(t); };
window.ghostVoice = function(v) { if (window.ui && window.ui.voiceInfo) window.ui.voiceInfo(v); };
window.ghostCommands = function(c) { if (window.ui && window.ui.commands) window.ui.commands(c); };
window.ghostArtifact = function(a) { if (window.ui && window.ui.artifact) window.ui.artifact(a); };
window.ghostArtifactView = function(v) { if (window.ui && window.ui.artifactView) window.ui.artifactView(v); };
window.ghostArtifacts = function(l) { if (window.ui && window.ui.artifacts) window.ui.artifacts(l); };
window.ghostProjects = function(p) { if (window.ui && window.ui.projects) window.ui.projects(p); };
window.ghostHistory = function(h) { if (window.ui && window.ui.history) window.ui.history(h); };
window.ghostPersona = function(p) { if (window.ui && window.ui.persona) window.ui.persona(p); };
window.ghostDoctor  = function(d) { if (window.ui && window.ui.doctor) window.ui.doctor(d); };
window.ghostChanges = function(c) { if (window.ui && window.ui.changes) window.ui.changes(c); };
window.ghostMcpTry  = function(r) { if (window.ui && window.ui.mcpTry) window.ui.mcpTry(r); };
window.ghostMcpProbe = function(r) { if (window.ui && window.ui.mcpProbe) window.ui.mcpProbe(r); };
window.ghostGithubInstall = function(r) { if (window.ui && window.ui.githubInstall) window.ui.githubInstall(r); };

// Choice panels, questions and notices from the agent runtime
window.ghostChoice = function(p) { if (window.ui && window.ui.choice) window.ui.choice(p); };
window.ghostAsk    = function(a) { if (window.ui && window.ui.ask) window.ui.ask(a); };
window.ghostNotice = function(t, b) { if (window.ui && window.ui.notice) window.ui.notice(t, b); };
"#;
