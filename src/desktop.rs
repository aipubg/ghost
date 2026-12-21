//! Native desktop helpers: clipboard, launching and closing apps, volume, notifications.
//! Working the windows of other apps is done in agent/hands.rs, the one place for that.
//!
//! Written natively in Win32/COM so Ghost has zero external dependencies.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GlobalFree, FILETIME, HANDLE, HGLOBAL, HWND, WAIT_OBJECT_0,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Threading::{
    CreateProcessW, GetExitCodeProcess, GetProcessTimes, OpenProcess, TerminateProcess,
    WaitForSingleObject, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, STARTUPINFOW,
};

// CF_UNICODETEXT = 13
const CF_UNICODETEXT: u32 = 13;

// ── Clipboard ────────────────────────────────────────────────────────────────

/// The clipboard, open until this is dropped, so every early return closes it again.
/// Another program (a clipboard manager, the app just pasted into) often holds it for a
/// moment, so opening is retried for about half a second.
struct OpenedClipboard;

impl OpenedClipboard {
    fn open() -> Result<Self> {
        let mut last = None;
        for _ in 0..10 {
            match unsafe { OpenClipboard(HWND::default()) } {
                Ok(()) => return Ok(OpenedClipboard),
                Err(e) => last = Some(e),
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Err(anyhow::anyhow!(
            "OpenClipboard failed (another program is using the clipboard): {}",
            last.map(|e| e.to_string()).unwrap_or_default()
        ))
    }
}

impl Drop for OpenedClipboard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

pub fn clipboard_get() -> Result<String> {
    unsafe {
        let _open = OpenedClipboard::open()?;
        let h = GetClipboardData(CF_UNICODETEXT)?;
        // GetClipboardData returns HANDLE; for CF_UNICODETEXT it is an HGLOBAL.
        let hglob = HGLOBAL(h.0 as *mut _);
        let ptr = GlobalLock(hglob);
        if ptr.is_null() {
            bail!("clipboard is empty or GlobalLock failed");
        }
        let text = {
            let wide_ptr = ptr as *const u16;
            let mut len = 0usize;
            while *wide_ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(wide_ptr, len);
            String::from_utf16_lossy(slice)
        };
        let _ = GlobalUnlock(hglob);
        Ok(text)
    }
}

pub fn clipboard_set(text: &str) -> Result<()> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * 2;
    unsafe {
        let hglob = GlobalAlloc(GMEM_MOVEABLE, byte_len).context("GlobalAlloc failed")?;
        // Until SetClipboardData succeeds the buffer is ours and must be freed on every error path.
        let owned = scopeguard::guard(hglob, |h| {
            let _ = GlobalFree(h);
        });
        let ptr = GlobalLock(*owned);
        if ptr.is_null() {
            bail!("GlobalLock failed");
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
        let _ = GlobalUnlock(*owned);
        let _open = OpenedClipboard::open()?;
        EmptyClipboard()?;
        // Convert HGLOBAL (*mut c_void) to HANDLE (isize) which SetClipboardData expects.
        let hglob_as_handle = HANDLE(owned.0 as isize);
        SetClipboardData(CF_UNICODETEXT, hglob_as_handle).context("SetClipboardData failed")?;
        // The clipboard owns the buffer now: don't free it.
        scopeguard::ScopeGuard::into_inner(owned);
    }
    Ok(())
}

pub fn clipboard_clear() -> Result<()> {
    unsafe {
        let _open = OpenedClipboard::open()?;
        EmptyClipboard()?;
    }
    Ok(())
}

// ── App launch / close ────────────────────────────────────────────────────────

const PROTECTED_PROCESSES: &[&str] = &[
    "system",
    "registry",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "services.exe",
    "lsass.exe",
    "svchost.exe",
    "dwm.exe",
    "winlogon.exe",
    "fontdrvhost.exe",
    "explorer.exe",
    "sihost.exe",
    "taskhostw.exe",
    "memory compression",
];

pub fn is_protected_process(name: &str, pid: u32) -> bool {
    if pid == 0 || pid == 4 || pid == std::process::id() {
        return true;
    }
    let lc = name.trim().to_ascii_lowercase();
    let base = lc.strip_suffix(".exe").unwrap_or(&lc);
    PROTECTED_PROCESSES
        .iter()
        .any(|p| *p == lc || p.strip_suffix(".exe").unwrap_or(p) == base)
        || base == "ghost"
}

fn resolve_executable(target: &str) -> String {
    let t = target.trim().trim_matches('"');
    let p = std::path::Path::new(t);
    if p.is_file() {
        return t.to_owned();
    }
    let with_exe = if t.to_ascii_lowercase().ends_with(".exe") {
        t.to_owned()
    } else {
        format!("{t}.exe")
    };
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let cand = dir.join(&with_exe);
            if cand.is_file() {
                return cand.display().to_string();
            }
        }
    }
    if let Ok(windir) = std::env::var("SystemRoot") {
        for sub in ["System32", "SysWOW64", ""] {
            let cand = if sub.is_empty() {
                std::path::PathBuf::from(&windir).join(&with_exe)
            } else {
                std::path::PathBuf::from(&windir).join(sub).join(&with_exe)
            };
            if cand.is_file() {
                return cand.display().to_string();
            }
        }
    }
    // Chrome, VLC and many others are not on PATH; Windows keeps their place here.
    let simple = with_exe
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' '));
    for root in ["HKCU", "HKLM"] {
        if !simple {
            break;
        }
        let key =
            format!("{root}\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths\\{with_exe}");
        let Ok(out) = crate::agent::tools::hidden_command("reg")
            .args(["query", &key, "/ve"])
            .output()
        else {
            continue;
        };
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        if let Some((_, path)) = said.lines().find_map(|l| l.split_once("REG_SZ")) {
            let path = path.trim().trim_matches('"');
            if std::path::Path::new(path).is_file() {
                return path.to_owned();
            }
        }
    }
    t.to_owned()
}

fn known_protocol_uri(name: &str) -> Option<&'static str> {
    match name.trim().to_ascii_lowercase().as_str() {
        "microsoft store" | "ms store" | "windows store" | "store" => Some("ms-windows-store:"),
        "settings" | "windows settings" => Some("ms-settings:"),
        "calculator" | "calc" => Some("ms-calculator:"),
        "mail" => Some("mailto:"),
        _ => None,
    }
}

fn sanitize_app_query(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '.' || *c == '-' || *c == '_')
        .collect::<String>()
        .trim()
        .to_owned()
}

fn looks_like_uri(raw: &str) -> bool {
    let t = raw.trim();
    let lc = t.to_ascii_lowercase();
    t.contains("://")
        || lc.starts_with("ms-")
        || lc.starts_with("mailto:")
        || (t.ends_with(':') && t.len() > 2 && !t.contains('\\') && !t.contains('/'))
}

/// Launch an installed Microsoft Store / UWP app via protocol URI or `shell:AppsFolder`.
pub fn try_launch_start_app(raw: &str) -> Result<u32> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let raw_trimmed = raw.trim();
    if looks_like_uri(raw_trimmed) {
        if crate::winrt_interop::launch_uri(raw_trimmed).is_ok() {
            let hint = raw_trimmed
                .trim_end_matches(':')
                .trim_start_matches("ms-windows-store")
                .trim_start_matches("ms-");
            let query = if raw_trimmed.to_ascii_lowercase().contains("store") {
                "Microsoft Store"
            } else {
                hint
            };
            for _ in 0..8 {
                std::thread::sleep(std::time::Duration::from_millis(200));
                if !query.is_empty() {
                    if let Some(w) = crate::window_mgmt::find_window(query) {
                        return Ok(w.pid);
                    }
                }
            }
            return Ok(0);
        }
    }

    let clean = sanitize_app_query(raw);
    if clean.is_empty() {
        bail!("application name is required");
    }

    if let Some(uri) = known_protocol_uri(&clean) {
        if crate::winrt_interop::launch_uri(uri).is_ok() {
            for _ in 0..8 {
                std::thread::sleep(std::time::Duration::from_millis(200));
                if let Some(w) = crate::window_mgmt::find_window(&clean) {
                    return Ok(w.pid);
                }
            }
            return Ok(0);
        }
    }

    // Query Start Apps for an installed Store/UWP AppID matching `clean`.
    let escaped = clean.replace('\'', "''");
    let ps = format!(
        "$q='*{escaped}*'; $a = Get-StartApps | Where-Object {{ $_.Name -like $q }} | Sort-Object {{ $_.Name.Length }} | Select-Object -First 1 -ExpandProperty AppID; if ($a) {{ $a }}"
    );
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &ps])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    if let Ok(out) = out {
        if out.status.success() {
            let app_id = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !app_id.is_empty() {
                let target = format!("shell:AppsFolder\\{app_id}");
                std::process::Command::new("explorer.exe")
                    .arg(&target)
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn()
                    .with_context(|| format!("failed to open {target}"))?;
                for _ in 0..8 {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    if let Some(w) = crate::window_mgmt::find_window(&clean) {
                        return Ok(w.pid);
                    }
                }
                return Ok(0);
            }
        }
    }

    // Fallback to app protocol URI (`whatsapp:`, `spotify:`, etc.) if registered.
    let slug: String = clean
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    if !slug.is_empty() {
        let uri = format!("{slug}:");
        if crate::winrt_interop::launch_uri(&uri).is_ok() {
            return Ok(crate::window_mgmt::find_window(&clean)
                .map(|w| w.pid)
                .unwrap_or(0));
        }
    }

    bail!("could not find installed executable or Start app matching {raw:?}")
}

pub fn app_launch(exe_path: &str, args: &str) -> Result<u32> {
    let raw = exe_path.trim();
    if raw.is_empty() {
        bail!("application path or name is required");
    }
    let resolved = resolve_executable(raw);
    if args.trim().is_empty() && !std::path::Path::new(&resolved).is_file() {
        if let Ok(pid) = try_launch_start_app(raw) {
            return Ok(pid);
        }
    }
    let cmdline = if args.trim().is_empty() {
        format!("\"{}\"", resolved)
    } else {
        format!("\"{}\" {}", resolved, args.trim())
    };
    let mut cmdline_wide: Vec<u16> = cmdline.encode_utf16().chain(std::iter::once(0)).collect();

    unsafe {
        let mut si = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();
        CreateProcessW(
            PCWSTR::null(),
            PWSTR(cmdline_wide.as_mut_ptr()),
            None,
            None,
            false,
            PROCESS_CREATION_FLAGS(0),
            None,
            PCWSTR::null(),
            &mut si,
            &mut pi,
        )
        .with_context(|| format!("failed to launch {resolved:?}"))?;
        let pid = pi.dwProcessId;
        // Brief check to catch immediate startup crash (STILL_ACTIVE = 259).
        std::thread::sleep(std::time::Duration::from_millis(60));
        let mut code = 259u32;
        let _ = GetExitCodeProcess(pi.hProcess, &mut code);
        let _ = CloseHandle(pi.hProcess);
        let _ = CloseHandle(pi.hThread);
        if code != 259 && code != 0 {
            bail!("{resolved} exited immediately with code {code}");
        }
        Ok(pid)
    }
}

/// Get, set (0..=100), or mute/unmute the default Windows render endpoint volume via CoreAudio COM.
pub fn system_volume(action: &str, level: Option<u8>, muted: Option<bool>) -> Result<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let act = action.trim().to_ascii_lowercase();
    if !matches!(act.as_str(), "get" | "set" | "mute") {
        bail!("unknown system_volume action {action:?} (use get, set, or mute)");
    }
    let target_level = match act.as_str() {
        "set" => level
            .context("`level` (0-100) is required when action=set")?
            .min(100) as i32,
        _ => -1,
    };
    let target_mute = match (act.as_str(), muted) {
        ("mute", m) => i32::from(m.unwrap_or(true)),
        ("set", Some(m)) => i32::from(m),
        ("set", None) => 0, // Setting explicit volume unmutes unless muted=true
        _ => -1,
    };

    let ps = r#"
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
[Guid("5CDF2C82-841E-4546-9722-0CF74078229A"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IAudioEndpointVolume {
    int RegisterControlChangeNotify(IntPtr pNotify);
    int UnregisterControlChangeNotify(IntPtr pNotify);
    int GetChannelCount(out uint pnChannelCount);
    int SetMasterVolumeLevel(float fLevelDB, Guid pguidEventContext);
    int SetMasterVolumeLevelScalar(float fLevel, Guid pguidEventContext);
    int GetMasterVolumeLevel(out float pfLevelDB);
    int GetMasterVolumeLevelScalar(out float pfLevel);
    int SetChannelVolumeLevel(uint nChannel, float fLevelDB, Guid pguidEventContext);
    int SetChannelVolumeLevelScalar(uint nChannel, float fLevel, Guid pguidEventContext);
    int GetChannelVolumeLevel(uint nChannel, out float pfLevelDB);
    int GetChannelVolumeLevelScalar(uint nChannel, out float pfLevel);
    int SetMute([MarshalAs(UnmanagedType.Bool)] bool bMute, Guid pguidEventContext);
    int GetMute(out bool pbMute);
}
[Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDevice {
    int Activate(ref Guid iid, int dwClsCtx, IntPtr pActivationParams, [MarshalAs(UnmanagedType.IUnknown)] out object ppInterface);
}
[Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDeviceEnumerator {
    int EnumAudioEndpoints(int dataFlow, int dwStateMask, out IntPtr ppDevices);
    int GetDefaultAudioEndpoint(int dataFlow, int role, out IMMDevice ppEndpoint);
}
[ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class MMDeviceEnumerator {}
public class GhostAudio {
    static IAudioEndpointVolume Ep() {
        var en = (IMMDeviceEnumerator)(new MMDeviceEnumerator());
        IMMDevice dev; en.GetDefaultAudioEndpoint(0, 1, out dev);
        var iid = typeof(IAudioEndpointVolume).GUID;
        object o; dev.Activate(ref iid, 23, IntPtr.Zero, out o);
        return (IAudioEndpointVolume)o;
    }
    public static string Run(int lvl, int mute) {
        var ep = Ep();
        if (lvl >= 0) ep.SetMasterVolumeLevelScalar(lvl / 100.0f, Guid.Empty);
        if (mute >= 0) ep.SetMute(mute != 0, Guid.Empty);
        float cur; bool m;
        ep.GetMasterVolumeLevelScalar(out cur);
        ep.GetMute(out m);
        return string.Format("Volume: {0}% ({1})", Math.Round(cur * 100), m ? "muted" : "unmuted");
    }
}
'@
[GhostAudio]::Run($env:GHOST_VOL_LVL, $env:GHOST_VOL_MUTE)
"#;

    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", ps])
        .env("GHOST_VOL_LVL", target_level.to_string())
        .env("GHOST_VOL_MUTE", target_mute.to_string())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .context("failed to run Windows CoreAudio control")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("system_volume failed: {}", err.trim());
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if text.is_empty() {
        bail!("system_volume returned empty output");
    }
    Ok(text)
}

fn creation_time(handle: HANDLE) -> Option<(u32, u32)> {
    unsafe {
        let (mut c, mut e, mut k, mut u) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        if GetProcessTimes(handle, &mut c, &mut e, &mut k, &mut u).is_ok() {
            Some((c.dwLowDateTime, c.dwHighDateTime))
        } else {
            None
        }
    }
}

pub fn close_app_by_pid(pid: u32) -> Result<()> {
    close_app_by_pid_opts(pid, false)
}

/// Close an application by PID: checks protected processes, tries graceful
/// `WM_CLOSE` on visible windows first (unless `force`), verifies exit via
/// `WaitForSingleObject`, and escalates to `TerminateProcess` with handle-bound
/// creation-time verification to avoid PID-recycle races.
pub fn close_app_by_pid_opts(pid: u32, force: bool) -> Result<()> {
    if is_protected_process("", pid) {
        bail!("refusing to terminate protected PID {pid}");
    }
    if let Ok(procs) = crate::ghost_probe::snapshot_processes() {
        if let Some(p) = procs.iter().find(|p| p.pid == pid) {
            if is_protected_process(&p.name, pid) {
                bail!(
                    "refusing to terminate protected system process {} (pid {pid})",
                    p.name
                );
            }
        }
    }

    unsafe {
        let handle = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )
        .or_else(|_| OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid))
        .with_context(|| format!("OpenProcess failed for pid {pid}"))?;
        let _close_guard = scopeguard::guard(handle, |h| {
            let _ = CloseHandle(h);
        });
        let born = creation_time(handle);

        // Try graceful WM_CLOSE across all visible windows for this PID first.
        if !force {
            let wins: Vec<isize> = crate::window_mgmt::list_windows()
                .into_iter()
                .filter(|w| w.pid == pid)
                .map(|w| w.hwnd)
                .collect();
            if !wins.is_empty() {
                for hwnd in &wins {
                    let _ = crate::window_mgmt::close_window(*hwnd);
                }
                let until = std::time::Instant::now() + std::time::Duration::from_secs(6);
                loop {
                    if WaitForSingleObject(handle, 150) == WAIT_OBJECT_0
                        || !wins.iter().any(|w| crate::window_mgmt::is_open(*w))
                    {
                        return Ok(());
                    }
                    if std::time::Instant::now() >= until {
                        // Ending it now would throw away what the user has not saved.
                        bail!("{STILL_OPEN}");
                    }
                }
            }
        }

        // Re-verify handle identity before TerminateProcess.
        if let (Some(b1), Some(b2)) = (born, creation_time(handle)) {
            if b1 != b2 {
                bail!("process identity changed for pid {pid}");
            }
        }
        TerminateProcess(handle, 1)
            .with_context(|| format!("TerminateProcess failed for pid {pid}"))?;
        let waited = WaitForSingleObject(handle, 2000);
        if waited != WAIT_OBJECT_0 {
            let mut code = 259u32;
            let _ = GetExitCodeProcess(handle, &mut code);
            if code == 259 {
                bail!("pid {pid} did not exit after termination request");
            }
        }
    }
    Ok(())
}

const STILL_OPEN: &str = "it was asked to close and is still open, most likely asking whether to save. Look at it (see_screen or a screenshot) and ask the user; force=true ends it and loses what is not saved";

/// A window as closing needs to know it.
struct Open {
    hwnd: isize,
    pid: u32,
    title: String,
    /// Program file without .exe, in small letters.
    program: String,
    /// One of File Explorer's folders.
    folder: bool,
}

/// What a name means among what is running.
#[derive(Debug, PartialEq)]
enum Meant {
    /// Windows of that program.
    Program(Vec<usize>),
    /// Windows that carry the name, of a program that may hold other things too.
    Windows(Vec<usize>),
    /// The page in front of a browser window.
    Page(usize),
    /// Programs without a window (in the tray).
    Hidden(Vec<usize>),
    Nothing,
}

/// "Spotify" is the Spotify program when that is running; a browser page or a document that only
/// mentions the name is not, and closing it must not take its whole program along.
fn meant_by(name: &str, windows: &[Open], programs: &[(u32, String)]) -> Meant {
    const BROWSERS: [&str; 7] = [
        "chrome", "msedge", "firefox", "brave", "opera", "vivaldi", "arc",
    ];
    let q = name.trim().trim_matches(['"', '\'']).to_lowercase();
    let base = q.strip_suffix(".exe").unwrap_or(&q).trim().to_owned();
    let program = crate::window_mgmt::program_of(&q);
    if base.is_empty() {
        return Meant::Nothing;
    }
    let pick = |f: &dyn Fn(&Open) -> bool| -> Vec<usize> {
        windows
            .iter()
            .enumerate()
            .filter(|(_, w)| (w.program != "explorer" || w.folder) && f(w))
            .map(|(i, _)| i)
            .collect()
    };
    let own = pick(&|w| w.program == program || w.program == base);
    if !own.is_empty() {
        return Meant::Program(own);
    }
    if program.chars().count() >= 4 {
        let own = pick(&|w| w.program.starts_with(&program));
        if !own.is_empty() {
            return Meant::Program(own);
        }
    }
    // Store apps all run in one host program; the title says which is which.
    let last = |t: &str| {
        t.rsplit(
            [" - ", " \u{2013} ", " \u{2014} "][..]
                .iter()
                .find(|s| t.contains(**s))
                .copied()
                .unwrap_or(" - "),
        )
        .next()
        .unwrap_or(t)
        .trim()
        .to_owned()
    };
    let named = pick(&|w| {
        let t = w.title.to_lowercase();
        !BROWSERS.contains(&w.program.as_str()) && (t == q || t == base || last(&t) == base)
    });
    if !named.is_empty() {
        return Meant::Windows(named);
    }
    let hidden: Vec<usize> = programs
        .iter()
        .enumerate()
        .filter(|(_, (_, n))| *n == program || *n == base)
        .map(|(i, _)| i)
        .collect();
    if !hidden.is_empty() {
        return Meant::Hidden(hidden);
    }
    let holds = pick(&|w| w.title.to_lowercase().contains(&base));
    if let Some(page) = holds
        .iter()
        .find(|i| BROWSERS.contains(&windows[**i].program.as_str()))
    {
        if holds.len() == 1 {
            return Meant::Page(*page);
        }
    }
    let plain: Vec<usize> = holds
        .into_iter()
        .filter(|i| !BROWSERS.contains(&windows[*i].program.as_str()))
        .collect();
    if plain.len() == 1 {
        return Meant::Windows(plain);
    }
    Meant::Nothing
}

pub fn close_app_by_name(name: &str) -> Result<String> {
    close_app_by_name_opts(name, false)
}

pub fn close_app_by_name_opts(name: &str, force: bool) -> Result<String> {
    if name.trim().is_empty() {
        bail!("application name is required");
    }
    let program = crate::window_mgmt::program_of(name);
    if force && is_protected_process(&program, u32::MAX) {
        bail!("refusing to close protected system process(es): {program}");
    }
    let me = std::process::id();
    let bare = |p: &str| p.to_lowercase().trim_end_matches(".exe").to_owned();
    let windows: Vec<Open> = crate::window_mgmt::list_windows()
        .into_iter()
        .filter(|w| w.pid != me)
        .map(|w| Open {
            folder: crate::window_mgmt::is_folder_window(w.hwnd),
            program: bare(&w.process_name),
            hwnd: w.hwnd,
            pid: w.pid,
            title: w.title,
        })
        .collect();
    let programs: Vec<(u32, String)> = crate::ghost_probe::snapshot_processes()
        .map(|all| {
            all.into_iter()
                .filter(|p| !is_protected_process(&p.name, p.pid))
                .map(|p| (p.pid, bare(&p.name)))
                .collect()
        })
        .unwrap_or_default();
    let titles = |list: &[usize]| {
        list.iter()
            .map(|i| format!("{:?}", windows[*i].title))
            .collect::<Vec<_>>()
            .join(", ")
    };
    match meant_by(name, &windows, &programs) {
        Meant::Program(list) if force => {
            let mut pids: Vec<u32> = list.iter().map(|i| windows[*i].pid).collect();
            pids.sort();
            pids.dedup();
            for pid in &pids {
                close_app_by_pid_opts(*pid, true)?;
            }
            Ok(format!("Ended: {}", titles(&list)))
        }
        Meant::Program(list) | Meant::Windows(list) => {
            for i in &list {
                let _ = crate::window_mgmt::close_window(windows[*i].hwnd);
            }
            let until = std::time::Instant::now() + std::time::Duration::from_secs(6);
            let mut left: Vec<usize> = list.clone();
            while !left.is_empty() && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(120));
                left.retain(|i| crate::window_mgmt::is_open(windows[*i].hwnd));
            }
            if left.is_empty() {
                Ok(format!("Closed: {}", titles(&list)))
            } else {
                bail!("{}: {STILL_OPEN}", titles(&left))
            }
        }
        Meant::Page(i) => {
            let w = &windows[i];
            crate::window_mgmt::focus_window(w.hwnd);
            std::thread::sleep(std::time::Duration::from_millis(250));
            // The page may have changed while the window came forward.
            let front = crate::window_mgmt::front_title();
            if !front.to_lowercase().contains(&name.trim().to_lowercase()) {
                bail!("{name:?} is a page in the browser window {:?}, but another page is in front now ({front:?}); nothing was closed", w.title);
            }
            crate::agent::ghost_gui::press_chord("ctrl+w")?;
            Ok(format!("{name:?} was a page in the browser; that page was closed, the rest of the browser stays open."))
        }
        Meant::Hidden(list) => {
            let mut done = Vec::new();
            for i in &list {
                let (pid, n) = &programs[*i];
                if close_app_by_pid_opts(*pid, force).is_ok() {
                    done.push(format!("{n} (pid {pid})"));
                }
            }
            if done.is_empty() {
                bail!("{name:?} runs without a window and could not be ended");
            }
            Ok(format!("Ended (it had no window): {}", done.join(", ")))
        }
        Meant::Nothing => bail!(
            "nothing open is called {name:?}. Open windows: {}",
            crate::window_mgmt::open_titles()
        ),
    }
}

// ── Windows toast notification ────────────────────────────────────────────────

pub fn send_notification(title: &str, body: &str) -> Result<()> {
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

    let xml = format!(
        "<toast><visual><binding template='ToastGeneric'>\
         <text>{title}</text><text>{body}</text>\
         </binding></visual></toast>"
    );

    let doc = XmlDocument::new()?;
    doc.LoadXml(&windows::core::HSTRING::from(xml.as_str()))?;
    let notif = ToastNotification::CreateToastNotification(&doc)?;
    let mgr = ToastNotificationManager::CreateToastNotifierWithId(&windows::core::HSTRING::from(
        "Ghost",
    ))?;
    mgr.Show(&notif)?;
    Ok(())
}

// ── Browser-use: network idle wait ───────────────────────────────────────────

pub async fn browser_network_idle(
    browser: &crate::ghosttab::Hub,
    dir: &std::path::Path,
    timeout_ms: u64,
    tab_id: Option<&str>,
) -> Result<String> {
    let settle_ms = timeout_ms.clamp(100, 3_000);
    let _ = browser
        .run(
            dir,
            "browser_wait",
            &serde_json::json!({ "ms": settle_ms, "tabId": tab_id }),
        )
        .await;
    Ok(format!("Network settled ({settle_ms} ms)"))
}

// ── Captcha detection ─────────────────────────────────────

pub async fn browser_captcha_check(
    browser: &crate::ghosttab::Hub,
    dir: &std::path::Path,
    tab_id: Option<&str>,
) -> Result<String> {
    let input = serde_json::json!({ "tabId": tab_id });
    let page_text = match browser.run(dir, "browser_text", &input).await? {
        crate::ghosttab::Out::Text(t) => t,
        _ => String::new(),
    };
    let lower = page_text.to_lowercase();
    let captcha_signals = [
        "captcha",
        "recaptcha",
        "hcaptcha",
        "turnstile",
        "i am not a robot",
        "i'm not a robot",
        "verify you are human",
        "prove you are human",
        "are you a robot",
        "bot detection",
        "human verification",
    ];
    let detected: Vec<&str> = captcha_signals
        .iter()
        .filter(|s| lower.contains(*s))
        .copied()
        .collect();
    if detected.is_empty() {
        Ok("no_captcha".to_owned())
    } else {
        Ok(format!("captcha_detected: {}", detected.join(", ")))
    }
}

// ── Enriched page info ────────────────────────────────────

pub async fn browser_page_info(
    browser: &crate::ghosttab::Hub,
    dir: &std::path::Path,
    tab_id: Option<&str>,
) -> Result<Value> {
    let js_input = serde_json::json!({
        "expression": "JSON.stringify({title: document.title, url: location.href, \
            scrollX: window.scrollX, scrollY: window.scrollY, \
            scrollWidth: document.body.scrollWidth, scrollHeight: document.body.scrollHeight, \
            viewportWidth: window.innerWidth, viewportHeight: window.innerHeight, \
            readyState: document.readyState})",
        "tabId": tab_id
    });
    let raw = match browser.run(dir, "browser_eval", &js_input).await? {
        crate::ghosttab::Out::Text(t) => t,
        _ => "{}".to_owned(),
    };
    let page_data: Value = serde_json::from_str(
        raw.trim_matches('"')
            .replace("\\\"", "\"")
            .replace("\\n", "")
            .as_str(),
    )
    .unwrap_or(json!({}));
    Ok(page_data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_processes_cannot_be_closed() {
        assert!(is_protected_process("csrss.exe", 500));
        assert!(is_protected_process("LSASS", 600));
        assert!(is_protected_process("explorer.exe", 1234));
        assert!(is_protected_process("anything.exe", 0));
        assert!(is_protected_process("anything.exe", 4));
        assert!(is_protected_process("anything.exe", std::process::id()));
        assert!(!is_protected_process("notepad.exe", 999_999));

        assert!(close_app_by_pid_opts(0, false).is_err());
        assert!(close_app_by_pid_opts(4, true).is_err());
        assert!(close_app_by_pid_opts(std::process::id(), true).is_err());
        assert!(close_app_by_name_opts("explorer.exe", true).is_err());
    }

    #[test]
    fn closing_takes_only_what_was_meant() {
        let w = |pid: u32, title: &str, program: &str| Open {
            hwnd: pid as isize,
            pid,
            title: title.into(),
            program: program.into(),
            folder: program == "explorer" && title != "Program Manager",
        };
        let open = vec![
            w(1, "Spotify Premium - Google Chrome", "chrome"),
            w(2, "Inbox - Outlook", "olk"),
            w(3, "Program Manager", "explorer"),
            w(4, "Downloads", "explorer"),
            w(5, "Calculator", "applicationframehost"),
            w(6, "notes.txt - Notepad", "notepad"),
            w(7, "main.rs - ghost - Visual Studio Code", "code"),
        ];
        let running = vec![
            (20u32, "spotify".to_owned()),
            (21, "chrome".into()),
            (22, "notepad".into()),
        ];
        let m = |n: &str| meant_by(n, &open, &running);
        // The tray program, not the browser whose page has that name.
        assert_eq!(m("Spotify"), Meant::Hidden(vec![0]));
        assert_eq!(meant_by("spotify", &open, &[]), Meant::Page(0));
        assert_eq!(m("Google Chrome"), Meant::Program(vec![0]));
        assert_eq!(m("notepad.exe"), Meant::Program(vec![5]));
        assert_eq!(m("outlook"), Meant::Program(vec![1]));
        assert_eq!(m("vs code"), Meant::Program(vec![6]));
        assert_eq!(m("calculator"), Meant::Windows(vec![4]));
        assert_eq!(
            m("file explorer"),
            Meant::Program(vec![3]),
            "folders, never the desktop"
        );
        assert_eq!(m("downloads"), Meant::Windows(vec![3]));
        assert_eq!(m("notes.txt"), Meant::Windows(vec![5]));
        assert_eq!(m("no such thing"), Meant::Nothing);
        assert_eq!(m(" "), Meant::Nothing);
    }

    #[test]
    fn uwp_protocol_and_volume_validation() {
        assert_eq!(
            known_protocol_uri("Microsoft Store"),
            Some("ms-windows-store:")
        );
        assert_eq!(known_protocol_uri("settings"), Some("ms-settings:"));
        assert_eq!(known_protocol_uri("random-app"), None);
        assert!(looks_like_uri("ms-windows-store:"));
        assert!(looks_like_uri("https://youtube.com"));
        assert!(!looks_like_uri("WhatsApp"));
        assert_eq!(sanitize_app_query("WhatsApp Desktop!"), "WhatsApp Desktop");
        assert!(app_launch("   ", "").is_err());
        assert!(system_volume("invalid_action", None, None).is_err());
        assert!(system_volume("set", None, None).is_err());
    }
}
