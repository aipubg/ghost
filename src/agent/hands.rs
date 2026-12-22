//! Hands: Ghost's one way to work the windows of other apps, for every model (Gemini Live,
//! the chat brain and the background workers alike).
//!
//! The method is the one Roamies uses on Windows (E:\Roamies, hands-win), written here in
//! Ghost's own code: read a window's controls through Windows UI Automation and number them,
//! then act on a control by its number. A button is pressed and a field is filled through the
//! app itself, so nothing depends on guessing where to click on a picture. The real mouse and
//! keyboard are used only when an app will not do it itself, and then on the control's own
//! rectangle, through `ghost_gui` (the only code in Ghost that sends input).
//!
//! From freefall (MIT), adapted to what Ghost's agents need:
//! - A window is bound to its app instance (process id and start time). A control is found
//!   again before it is used: same kind and name, and where it was. Freefall stops when it
//!   moved; Ghost finds it again when that is unmistakable, and otherwise answers with the
//!   window as it is now, so the agent goes on without an extra look.
//! - One way to press is chosen from what the control offers (no trying one after another),
//!   with the classic default action for old Win32 controls.
//! - Freefall refuses a window that is behind or minimized; Ghost brings it forward and works.
//! - Freefall caps a typed line at 1,000 characters; Ghost fills fields directly and pastes
//!   long text, so there is no cap.
//! - Menus, popups and dialogs of the app are read with it, listed first (they are on top).
//!
//! Several agents share one desktop. An agent that acts in an app holds that app for a short
//! while; another agent is told who is working there and works elsewhere or waits. The user's
//! own conversation (Gemini, the chat) always goes first (see `Caller`).
//!
//! A screenshot is for looking. Clicking at a point of a screenshot (`click_at`) is the
//! fallback for apps that show no controls at all (games, canvas and video surfaces).

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{ComInterface, BSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, BOOL, FILETIME, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, ExpandCollapseState_Collapsed, IUIAutomation, IUIAutomation2,
    IUIAutomationElement, IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern,
    IUIAutomationLegacyIAccessiblePattern, IUIAutomationScrollItemPattern,
    IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern, IUIAutomationValuePattern,
    TreeScope_Descendants, UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId,
    UIA_ControlTypePropertyId, UIA_ExpandCollapsePatternId, UIA_FrameworkIdPropertyId,
    UIA_InvokePatternId, UIA_IsEnabledPropertyId, UIA_IsOffscreenPropertyId,
    UIA_IsPasswordPropertyId, UIA_LegacyIAccessiblePatternId, UIA_NamePropertyId,
    UIA_ScrollItemPatternId, UIA_SelectionItemPatternId, UIA_TogglePatternId, UIA_ValuePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, ShowWindow,
    SwitchToThisWindow, WindowFromPoint, GA_ROOT, SW_SHOWNOACTIVATE,
};

use super::ghost_gui::{self, MouseButton};

/// Most controls listed for one window: enough for a busy app, small enough to read.
const MAX_CONTROLS: usize = 260;
/// Most characters of the window's own words (labels, messages) given with its controls.
const MAX_TEXT: usize = 4000;
/// How far a control may have moved and still be taken for the same one without asking.
const SAME_PLACE_PX: i32 = 4;
/// How long an agent holds the app it acts in (renewed by every action of it).
const HOLD_FRONT: Duration = Duration::from_secs(30);
const HOLD_WORKER: Duration = Duration::from_secs(45);

// UI Automation control types, by number (stable across Windows versions).
const CT_BUTTON: i32 = 50000;
const CT_CHECKBOX: i32 = 50002;
const CT_COMBOBOX: i32 = 50003;
const CT_EDIT: i32 = 50004;
const CT_LINK: i32 = 50005;
const CT_LISTITEM: i32 = 50007;
const CT_MENUITEM: i32 = 50011;
const CT_RADIO: i32 = 50013;
const CT_SLIDER: i32 = 50015;
const CT_SPINNER: i32 = 50016;
const CT_TABITEM: i32 = 50019;
const CT_TEXT: i32 = 50020;
const CT_TREEITEM: i32 = 50024;
const CT_DATAITEM: i32 = 50029;
const CT_DOCUMENT: i32 = 50030;
const CT_SPLITBUTTON: i32 = 50031;
const CT_HEADERITEM: i32 = 50035;

fn role(ct: i32) -> Option<&'static str> {
    Some(match ct {
        CT_BUTTON => "button",
        CT_CHECKBOX => "checkbox",
        CT_COMBOBOX => "combobox",
        CT_EDIT => "text field",
        CT_LINK => "link",
        CT_LISTITEM => "list item",
        CT_MENUITEM => "menu item",
        CT_RADIO => "radio",
        CT_SLIDER => "slider",
        CT_SPINNER => "spinner",
        CT_TABITEM => "tab",
        CT_TREEITEM => "tree item",
        CT_DATAITEM => "row",
        CT_DOCUMENT => "text area",
        CT_SPLITBUTTON => "split button",
        CT_HEADERITEM => "column header",
        _ => return None,
    })
}

fn is_field(ct: i32) -> bool {
    matches!(ct, CT_EDIT | CT_DOCUMENT | CT_COMBOBOX)
}

fn is_browser(app: &str) -> bool {
    matches!(
        app.to_ascii_lowercase().as_str(),
        "chrome" | "msedge" | "brave" | "firefox" | "opera" | "vivaldi" | "arc"
    )
}

// ── Who is acting ────────────────────────────────────────────────────────────

/// Who asks for an action: the user's own conversation (Gemini, the chat) or a background
/// worker. The conversation goes first; workers share the desktop with it and each other.
#[derive(Clone, Debug)]
pub struct Caller {
    pub id: String,
    pub label: String,
    pub front: bool,
}

impl Caller {
    /// The user's conversation.
    pub fn front() -> Self {
        Self {
            id: "front".into(),
            label: "the user's conversation".into(),
            front: true,
        }
    }

    pub fn of(ctx: &super::RunCtx) -> Self {
        if let Some(s) = super::orchestration_tools::current() {
            return Self {
                id: format!("{}:{}", s.run_id, s.agent_id),
                label: format!("background worker \"{}\"", s.agent_id),
                front: false,
            };
        }
        if ctx.background {
            let what = super::text::preview(&ctx.request, 50);
            return Self {
                id: format!("bg:{}", super::text::sha256_hex(ctx.request.as_bytes())),
                label: format!("a background worker ({what})"),
                front: false,
            };
        }
        Self::front()
    }
}

// ── Windows ──────────────────────────────────────────────────────────────────

/// A top-level window: its handle, its app instance (process id and start time; for a Store
/// app the app's own process, not the frame host), program, title and screen rectangle
/// (left, top, right, bottom).
#[derive(Clone, Debug)]
pub struct Win {
    pub hwnd: isize,
    pub pid: u32,
    /// The process that owns the window itself (ApplicationFrameHost for a Store app).
    pub frame_pid: u32,
    pub started: u64,
    pub app: String,
    pub title: String,
    pub r: [i32; 4],
    pub minimized: bool,
}

impl Win {
    fn info(&self) -> Value {
        let mut v = json!({ "id": self.hwnd, "app": self.app, "title": self.title, "bounds": [self.r[0], self.r[1], self.r[2] - self.r[0], self.r[3] - self.r[1]] });
        if self.minimized {
            v["minimized"] = true.into();
        }
        if let Some(c) = holder_of(self) {
            v["busy"] = format!("{} is working here", c.label).into();
        }
        v
    }
    fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.r[0] && x < self.r[2] && y >= self.r[1] && y < self.r[3]
    }
    fn label(&self) -> String {
        if self.title.trim().is_empty() {
            self.app.clone()
        } else {
            format!(
                "{} ({})",
                self.title.chars().take(60).collect::<String>(),
                self.app
            )
        }
    }
    /// One of this app instance's processes: its own, or one it started for its content (the
    /// web view processes behind apps built on WebView2).
    fn owns_pid(&self, pid: u32) -> bool {
        pid == self.pid || pid == self.frame_pid || (pid != 0 && descends_from(pid, self.pid))
    }
}

/// Every process's parent, read now.
fn process_parents() -> HashMap<u32, u32> {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    let mut map = HashMap::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return map;
        };
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                map.insert(e.th32ProcessID, e.th32ParentProcessID);
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    map
}

/// `pid` was started by `root`, directly or a few steps down (a web view's renderer is the
/// grandchild of the app).
fn descends_from(pid: u32, root: u32) -> bool {
    chain_reaches(&process_parents(), pid, root)
}

fn chain_reaches(parents: &HashMap<u32, u32>, pid: u32, root: u32) -> bool {
    let mut p = pid;
    for _ in 0..4 {
        match parents.get(&p) {
            Some(&up) if up == root => return true,
            Some(&up) if up != 0 && up != p => p = up,
            _ => return false,
        }
    }
    false
}

fn program(name: &str) -> String {
    name.strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".EXE"))
        .unwrap_or(name)
        .to_owned()
}

fn pid_of(hwnd: isize) -> u32 {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(HWND(hwnd), Some(&mut pid));
    }
    pid
}

/// A process's program name and start time (0 when it cannot be read).
fn process_facts(pid: u32) -> (String, u64) {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return (String::new(), 0);
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let name =
            if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
                .is_ok()
            {
                let path = String::from_utf16_lossy(&buf[..len as usize]);
                program(path.rsplit(['\\', '/']).next().unwrap_or(""))
            } else {
                String::new()
            };
        let (mut created, mut a, mut b, mut c) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        let started = if GetProcessTimes(h, &mut created, &mut a, &mut b, &mut c).is_ok() {
            (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime)
        } else {
            0
        };
        let _ = CloseHandle(h);
        (name, started)
    }
}

/// The process behind a Store app's frame: its CoreWindow's.
fn store_app_pid(hwnd: isize) -> Option<u32> {
    let core = unsafe {
        FindWindowExW(
            HWND(hwnd),
            HWND(0),
            windows::core::w!("Windows.UI.Core.CoreWindow"),
            PCWSTR::null(),
        )
    };
    (core.0 != 0).then(|| pid_of(core.0)).filter(|p| *p != 0)
}

fn make_win(hwnd: isize, frame_pid: u32, frame_app: &str, title: String, r: [i32; 4]) -> Win {
    let mut pid = frame_pid;
    let mut app = program(frame_app);
    if app.eq_ignore_ascii_case("ApplicationFrameHost") {
        if let Some(p) = store_app_pid(hwnd) {
            pid = p;
            let (name, _) = process_facts(p);
            if !name.is_empty() {
                app = name;
            }
        }
    }
    let started = process_facts(pid).1;
    Win {
        hwnd,
        pid,
        frame_pid,
        started,
        app,
        title,
        r,
        minimized: unsafe { IsIconic(HWND(hwnd)) }.as_bool(),
    }
}

/// Windows of other apps, front to back; minimized ones last (they can be brought back).
pub fn windows() -> Vec<Win> {
    let me = std::process::id();
    let mut list: Vec<Win> = crate::window_mgmt::list_windows()
        .into_iter()
        .filter(|w| w.pid != me)
        .map(|w| {
            make_win(
                w.hwnd,
                w.pid,
                &w.process_name,
                w.title,
                [
                    w.rect[0],
                    w.rect[1],
                    w.rect[0] + w.rect[2],
                    w.rect[1] + w.rect[3],
                ],
            )
        })
        .collect();
    list.sort_by_key(|w| w.minimized);
    list
}

/// The window a request means: "front" (the app in front, never Ghost itself), "window:<id>",
/// "app:<name>", or a program name or title. A minimized one is found too.
pub fn resolve(target: &str) -> Result<Win> {
    let t = target.trim();
    let list = windows();
    if t.is_empty() || t.eq_ignore_ascii_case("front") {
        let fg = unsafe { GetForegroundWindow().0 };
        return list
            .iter()
            .find(|w| w.hwnd == fg)
            .or_else(|| {
                list.iter()
                    .find(|w| !w.minimized && w.title != "Program Manager")
            })
            .cloned()
            .context("no app window is open");
    }
    if let Some(id) = t
        .strip_prefix("window:")
        .and_then(|s| s.trim().parse::<isize>().ok())
    {
        return list
            .into_iter()
            .find(|w| w.hwnd == id)
            .with_context(|| format!("window {id} is not open any more; list the windows again"));
    }
    let q = t.strip_prefix("app:").unwrap_or(t).trim();
    let ql = program(&q.to_lowercase());
    // The program itself first (front to back, open before minimized), then a title with the words.
    if let Some(w) = list.iter().find(|w| w.app.to_lowercase() == ql) {
        return Ok(w.clone());
    }
    let ql_words = q.to_lowercase();
    if let Some(w) = list
        .iter()
        .find(|w| !ql_words.is_empty() && w.title.to_lowercase().contains(&ql_words))
    {
        return Ok(w.clone());
    }
    if let Some(w) = crate::window_mgmt::find_window(q)
        .and_then(|f| list.iter().find(|w| w.hwnd == f.hwnd).cloned())
    {
        return Ok(w);
    }
    bail!(
        "no open window matches \"{q}\". Open now: {}",
        crate::window_mgmt::open_titles()
    )
}

/// The same app instance, still there: its window, or (when that one closed, e.g. a dialog
/// replaced it) its window in front. None when the app closed or was started again.
fn rebind(w: &Win) -> Option<Win> {
    let alive = unsafe { IsWindow(HWND(w.hwnd)) }.as_bool() && pid_of(w.hwnd) == w.frame_pid;
    let list = windows();
    if alive {
        if let Some(now) = list
            .iter()
            .find(|x| x.hwnd == w.hwnd && x.started == w.started)
        {
            return Some(now.clone());
        }
    }
    list.into_iter()
        .find(|x| x.pid == w.pid && x.started == w.started && !x.minimized)
}

/// Brings the window to the front (restoring it when minimized) and makes sure it got there.
fn bring_front(w: &Win) -> Result<()> {
    let fg = || unsafe { GetForegroundWindow().0 };
    if fg() == w.hwnd {
        return Ok(());
    }
    let arrived = || {
        for _ in 0..15 {
            if fg() == w.hwnd {
                std::thread::sleep(Duration::from_millis(60));
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    };
    crate::window_mgmt::focus_window(w.hwnd);
    if arrived() {
        return Ok(());
    }
    // Windows sometimes refuses to hand the front to another program; this way it does not.
    unsafe { SwitchToThisWindow(HWND(w.hwnd), true) };
    if arrived() {
        return Ok(());
    }
    bail!("{} could not be brought to the front, so nothing was clicked or typed. Ask the user to click its window once, then try again.", w.label())
}

/// Shows a minimized window again without taking the front, so it can be read.
fn unminimize_quietly(w: &mut Win) {
    if w.minimized {
        unsafe {
            let _ = ShowWindow(HWND(w.hwnd), SW_SHOWNOACTIVATE);
        }
        std::thread::sleep(Duration::from_millis(300));
        let mut rc = RECT::default();
        if unsafe { GetWindowRect(HWND(w.hwnd), &mut rc) }.is_ok() {
            w.r = [rc.left, rc.top, rc.right, rc.bottom];
        }
        w.minimized = false;
    }
}

/// The app instance whose window is on top at a screen point.
fn pid_at(x: i32, y: i32) -> u32 {
    unsafe {
        let h = WindowFromPoint(POINT { x, y });
        let root = GetAncestor(h, GA_ROOT);
        pid_of(if root.0 != 0 { root.0 } else { h.0 })
    }
}

/// The app's other visible top-level windows (menus, popups, dialogs), front to back, with
/// what they are. The app's own main window is not in it.
fn layers_of(w: &Win) -> Vec<(isize, [i32; 4], &'static str)> {
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
        let list = &mut *(lp.0 as *mut Vec<isize>);
        list.push(h.0);
        BOOL(1)
    }
    let mut all: Vec<isize> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut all as *mut _ as isize));
    }
    let mut out = Vec::new();
    for h in all {
        if h == w.hwnd || !w.owns_pid(pid_of(h)) || !unsafe { IsWindowVisible(HWND(h)) }.as_bool() {
            continue;
        }
        let mut cloaked = 0u32;
        let _ = unsafe {
            DwmGetWindowAttribute(HWND(h), DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4)
        };
        if cloaked != 0 {
            continue;
        }
        let mut rc = RECT::default();
        if unsafe { GetWindowRect(HWND(h), &mut rc) }.is_err()
            || rc.right - rc.left < 8
            || rc.bottom - rc.top < 8
        {
            continue;
        }
        let mut class = [0u16; 64];
        let n = unsafe { GetClassNameW(HWND(h), &mut class) };
        let class = String::from_utf16_lossy(&class[..n.max(0) as usize]);
        let mut title = [0u16; 8];
        let has_title = unsafe { GetWindowTextW(HWND(h), &mut title) } > 0;
        let kind = if class == "#32768" {
            "menu"
        } else if has_title {
            "dialog"
        } else {
            "popup"
        };
        out.push((h, [rc.left, rc.top, rc.right, rc.bottom], kind));
        if out.len() >= 6 {
            break;
        }
    }
    out
}

// ── Reading a window ─────────────────────────────────────────────────────────

/// One control of a window, as it was read.
struct Ctl {
    el: IUIAutomationElement,
    ct: i32,
    name: String,
    auto_id: String,
    r: [i32; 4],
    enabled: bool,
    web: bool,
    password: bool,
    /// The menu, popup or dialog it is in; None in the main window.
    layer: Option<&'static str>,
    /// The rectangle of the window it is in.
    win_r: [i32; 4],
}

impl Ctl {
    fn sig(&self) -> String {
        format!("{}|{}|{}", self.ct, self.name, self.auto_id)
    }
    fn mid(&self) -> (i32, i32) {
        ((self.r[0] + self.r[2]) / 2, (self.r[1] + self.r[3]) / 2)
    }
    fn label(&self) -> String {
        let n: String = self
            .name
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(80)
            .collect();
        if n.is_empty() {
            role(self.ct).unwrap_or("control").to_owned()
        } else {
            format!("\"{n}\"")
        }
    }
}

/// The window as it reads, in one number: which controls are where, and the words it shows.
/// A click that did something changes it (a chat opens, a menu drops, a page loads).
fn look_of(ctls: &[Ctl], words: &[String]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for c in ctls {
        (c.ct, &c.name, &c.auto_id, c.r, c.enabled).hash(&mut h);
    }
    words.hash(&mut h);
    h.finish()
}

/// How long an action's effect is waited for before it counts as having done nothing.
const SETTLE: Duration = Duration::from_millis(1500);

/// Waits (bounded) for the window to look different from `before`. True once it does.
fn changed_since(rd: &Reader, w: &Win, before: u64) -> bool {
    let until = Instant::now() + SETTLE;
    loop {
        std::thread::sleep(Duration::from_millis(250));
        let now = rebind(w).unwrap_or_else(|| w.clone());
        if now.hwnd != w.hwnd {
            return true; // another window of the app came up: a dialog, a new page
        }
        if let Ok((c, t)) = rd.walk(&now) {
            if look_of(&c, &t) != before {
                return true;
            }
        }
        if Instant::now() >= until {
            return false;
        }
    }
}

/// A line of what the window shows now: what an answer to the user can rest on.
fn shows_now(rd: &Reader, w: &Win) -> String {
    let Some(now) = rebind(w) else {
        return String::new();
    };
    let Ok((_, words)) = rd.walk(&now) else {
        return format!(" Now: {}.", now.label());
    };
    let text: String = words
        .iter()
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty())
        .take(14)
        .collect::<Vec<_>>()
        .join(" | ");
    let text: String = text.chars().take(260).collect();
    format!(" Now: {}. It shows: {text}", now.label())
}

/// After Enter on text just filled in: sent (the box let go of it and the window shows it),
/// not sent (the box still holds it), or unclear.
fn send_verdict(rd: &Reader, w: &Win, before: u64, text: &str) -> String {
    let changed = changed_since(rd, w, before);
    let key: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(40)
        .collect();
    let still_in_box = rd
        .focused_in(w)
        .and_then(|(f, ct)| is_field(ct).then(|| value_of(&f)).flatten())
        .is_some_and(|v| {
            v.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .contains(&key)
        });
    let shown = rebind(w)
        .and_then(|now| rd.walk(&now).ok())
        .is_some_and(|(c, words)| {
            words.iter().chain(c.iter().map(|c| &c.name)).any(|s| {
                s.split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .contains(&key)
            })
        });
    send_words(changed, still_in_box, shown)
}

fn send_words(changed: bool, still_in_box: bool, shown: bool) -> String {
    if still_in_box {
        " — NOT SENT: the text is still in the box. Do not tell the user it was sent".into()
    } else if changed && shown {
        " — sent: the box is empty and the window shows the text".into()
    } else if changed {
        " — the box let go of the text, but the window does not show it yet: read it again before saying it was sent".into()
    } else {
        format!(" — {NOT_CONFIRMED}")
    }
}

const NOT_CONFIRMED: &str = "NOT CONFIRMED: the window did not change after it, so it probably did not work. Do not tell the user it is done; read the window and check, or try another way";

struct Reader {
    auto: IUIAutomation,
}

impl Reader {
    fn new() -> Result<Self> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let auto: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
                .context("Windows UI Automation is not available")?;
            // An app that hangs must not hang Ghost.
            if let Ok(a2) = auto.cast::<IUIAutomation2>() {
                let _ = a2.SetConnectionTimeout(2_000);
                let _ = a2.SetTransactionTimeout(4_000);
            }
            Ok(Self { auto })
        }
    }

    /// The app's controls a person could use, and the words it shows: its open menus, popups
    /// and dialogs first (they are on top), then its window. A browser makes its page readable
    /// only once it is asked, so a browser without its page is read once more.
    fn walk(&self, w: &Win) -> Result<(Vec<Ctl>, Vec<String>)> {
        let mut out = self.walk_once(w)?;
        if is_browser(&w.app) && !out.0.iter().any(|c| c.ct == CT_DOCUMENT) {
            std::thread::sleep(Duration::from_millis(500));
            out = self.walk_once(w)?;
        }
        Ok(out)
    }

    fn walk_once(&self, w: &Win) -> Result<(Vec<Ctl>, Vec<String>)> {
        let mut ctls = Vec::new();
        let mut words = Vec::new();
        let mut said = 0usize;
        for (h, r, kind) in layers_of(w) {
            let _ = self.walk_window(h, r, Some(kind), &mut ctls, &mut words, &mut said);
        }
        self.walk_window(w.hwnd, w.r, None, &mut ctls, &mut words, &mut said)
            .context("that window shares nothing with UI Automation")?;
        Ok((ctls, words))
    }

    fn walk_window(
        &self,
        hwnd: isize,
        win_r: [i32; 4],
        layer: Option<&'static str>,
        ctls: &mut Vec<Ctl>,
        words: &mut Vec<String>,
        said: &mut usize,
    ) -> Result<()> {
        let inside =
            |x: i32, y: i32| x >= win_r[0] && x < win_r[2] && y >= win_r[1] && y < win_r[3];
        unsafe {
            let root = self.auto.ElementFromHandle(HWND(hwnd))?;
            let req = self.auto.CreateCacheRequest()?;
            for p in [
                UIA_NamePropertyId,
                UIA_ControlTypePropertyId,
                UIA_BoundingRectanglePropertyId,
                UIA_IsEnabledPropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_FrameworkIdPropertyId,
                UIA_IsPasswordPropertyId,
                UIA_AutomationIdPropertyId,
            ] {
                req.AddProperty(p)?;
            }
            let all = root.FindAllBuildCache(
                TreeScope_Descendants,
                &self.auto.ControlViewCondition()?,
                &req,
            )?;
            let n = all.Length().unwrap_or(0);
            for i in 0..n {
                let Ok(el) = all.GetElement(i) else { continue };
                let ct = el.CachedControlType().map(|c| c.0 as i32).unwrap_or(0);
                if el.CachedIsOffscreen().is_ok_and(|b| b.as_bool()) {
                    continue;
                }
                let Ok(rc) = el.CachedBoundingRectangle() else {
                    continue;
                };
                let r = [rc.left, rc.top, rc.right, rc.bottom];
                if r[2] - r[0] < 2
                    || r[3] - r[1] < 2
                    || !inside((r[0] + r[2]) / 2, (r[1] + r[3]) / 2)
                {
                    continue;
                }
                let name = el.CachedName().map(|b| b.to_string()).unwrap_or_default();
                if ct == CT_TEXT {
                    let t = name.trim();
                    if !t.is_empty()
                        && *said < MAX_TEXT
                        && words.last().is_none_or(|l: &String| l.as_str() != t)
                    {
                        *said += t.len();
                        words.push(t.to_owned());
                    }
                    continue;
                }
                if role(ct).is_none() || ctls.len() >= MAX_CONTROLS {
                    continue;
                }
                let auto_id = el
                    .CachedAutomationId()
                    .map(|b| b.to_string())
                    .unwrap_or_default();
                if name.trim().is_empty() && auto_id.is_empty() && !is_field(ct) {
                    continue;
                }
                ctls.push(Ctl {
                    ct,
                    name,
                    auto_id,
                    r,
                    enabled: el.CachedIsEnabled().is_ok_and(|b| b.as_bool()),
                    web: el.CachedFrameworkId().is_ok_and(|f| {
                        let f = f.to_string();
                        f == "Chrome" || f == "Gecko" || f == "MicrosoftEdge"
                    }),
                    password: el.CachedIsPassword().is_ok_and(|b| b.as_bool()),
                    layer,
                    win_r,
                    el,
                });
            }
        }
        Ok(())
    }

    /// The focused element when it belongs to this app instance.
    fn focused_in(&self, w: &Win) -> Option<(IUIAutomationElement, i32)> {
        unsafe {
            let f = self.auto.GetFocusedElement().ok()?;
            w.owns_pid(f.CurrentProcessId().ok()? as u32).then(|| {
                (
                    f.clone(),
                    f.CurrentControlType().map(|c| c.0 as i32).unwrap_or(0),
                )
            })
        }
    }

    fn same(&self, a: &IUIAutomationElement, b: &IUIAutomationElement) -> bool {
        unsafe { self.auto.CompareElements(a, b).is_ok_and(|x| x.as_bool()) }
    }
}

fn value_of(el: &IUIAutomationElement) -> Option<String> {
    unsafe {
        let vp = el
            .GetCurrentPattern(UIA_ValuePatternId)
            .ok()?
            .cast::<IUIAutomationValuePattern>()
            .ok()?;
        vp.CurrentValue().ok().map(|b| b.to_string())
    }
}

fn live_rect(el: &IUIAutomationElement) -> Option<[i32; 4]> {
    let rc: RECT = unsafe { el.CurrentBoundingRectangle().ok()? };
    (rc.right - rc.left >= 2 && rc.bottom - rc.top >= 2)
        .then_some([rc.left, rc.top, rc.right, rc.bottom])
}

fn scroll_into_view(el: &IUIAutomationElement) {
    unsafe {
        if let Ok(p) = el
            .GetCurrentPattern(UIA_ScrollItemPatternId)
            .and_then(|p| p.cast::<IUIAutomationScrollItemPattern>())
        {
            let _ = p.ScrollIntoView();
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

/// How a control is pressed through the app itself. Chosen once from what it offers; not
/// tried one after another, which could do two things.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Press {
    Invoke,
    Toggle,
    Select,
    Expand,
    Collapse,
    Default,
}

fn press_plan(el: &IUIAutomationElement) -> Option<Press> {
    unsafe {
        let has = |id| el.GetCurrentPattern(id).is_ok();
        if has(UIA_InvokePatternId) {
            return Some(Press::Invoke);
        }
        if has(UIA_TogglePatternId) {
            return Some(Press::Toggle);
        }
        if has(UIA_SelectionItemPatternId) {
            return Some(Press::Select);
        }
        if let Ok(p) = el
            .GetCurrentPattern(UIA_ExpandCollapsePatternId)
            .and_then(|p| p.cast::<IUIAutomationExpandCollapsePattern>())
        {
            let collapsed = p
                .CurrentExpandCollapseState()
                .is_ok_and(|s| s == ExpandCollapseState_Collapsed);
            return Some(if collapsed {
                Press::Expand
            } else {
                Press::Collapse
            });
        }
        // Classic Win32 controls with none of the above.
        if let Ok(p) = el
            .GetCurrentPattern(UIA_LegacyIAccessiblePatternId)
            .and_then(|p| p.cast::<IUIAutomationLegacyIAccessiblePattern>())
        {
            if p.CurrentDefaultAction().is_ok_and(|a| !a.is_empty()) {
                return Some(Press::Default);
            }
        }
        None
    }
}

fn do_press(el: &IUIAutomationElement, how: Press) -> Result<&'static str> {
    unsafe {
        match how {
            Press::Invoke => el
                .GetCurrentPattern(UIA_InvokePatternId)?
                .cast::<IUIAutomationInvokePattern>()?
                .Invoke()?,
            Press::Toggle => el
                .GetCurrentPattern(UIA_TogglePatternId)?
                .cast::<IUIAutomationTogglePattern>()?
                .Toggle()?,
            Press::Select => el
                .GetCurrentPattern(UIA_SelectionItemPatternId)?
                .cast::<IUIAutomationSelectionItemPattern>()?
                .Select()?,
            Press::Expand => el
                .GetCurrentPattern(UIA_ExpandCollapsePatternId)?
                .cast::<IUIAutomationExpandCollapsePattern>()?
                .Expand()?,
            Press::Collapse => el
                .GetCurrentPattern(UIA_ExpandCollapsePatternId)?
                .cast::<IUIAutomationExpandCollapsePattern>()?
                .Collapse()?,
            Press::Default => el
                .GetCurrentPattern(UIA_LegacyIAccessiblePatternId)?
                .cast::<IUIAutomationLegacyIAccessiblePattern>()?
                .DoDefaultAction()?,
        }
    }
    Ok(match how {
        Press::Invoke | Press::Default => "pressed",
        Press::Toggle => "ticked/unticked",
        Press::Select => "selected",
        Press::Expand => "opened",
        Press::Collapse => "closed",
    })
}

// ── Numbers stay meaningful ──────────────────────────────────────────────────

/// What each app's numbers meant when it was last read: kind and name, and where it was.
#[derive(Clone)]
struct Seen {
    sig: String,
    r: [i32; 4],
}

static LAST_READ: Mutex<Option<HashMap<(u32, u64), Vec<Seen>>>> = Mutex::new(None);

fn remember(w: &Win, ctls: &[Ctl]) {
    let mut g = LAST_READ.lock().unwrap_or_else(|e| e.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    if map.len() > 40 {
        map.clear();
    }
    map.insert(
        (w.pid, w.started),
        ctls.iter()
            .map(|c| Seen {
                sig: c.sig(),
                r: c.r,
            })
            .collect(),
    );
}

fn centre_gap(a: [i32; 4], b: [i32; 4]) -> i32 {
    (((a[0] + a[2]) - (b[0] + b[2])) / 2).abs() + (((a[1] + a[3]) - (b[1] + b[3])) / 2).abs()
}

/// Which control of `now` the number `id` of the last reading means: same kind and name, and
/// in the same place (or moved, but unmistakable). Err tells why it is not certain.
fn match_seen(
    seen: &[Seen],
    now: &[(String, [i32; 4])],
    id: usize,
) -> std::result::Result<(usize, bool), String> {
    let Some(was) = seen.get(id.wrapping_sub(1)) else {
        return Err(format!("there is no control {id}"));
    };
    if let Some((sig, r)) = now.get(id - 1) {
        if *sig == was.sig && centre_gap(*r, was.r) <= SAME_PLACE_PX {
            return Ok((id - 1, false));
        }
    }
    let mut same: Vec<(usize, i32)> = now
        .iter()
        .enumerate()
        .filter(|(_, (s, _))| *s == was.sig)
        .map(|(i, (_, r))| (i, centre_gap(*r, was.r)))
        .collect();
    same.sort_by_key(|x| x.1);
    match same.as_slice() {
        [] => Err(format!("control {id} is not there any more")),
        [(i, gap)] => Ok((*i, *gap > SAME_PLACE_PX)),
        // Several look alike: the one where it was, if it clearly is the nearest.
        [(i, gap), (_, next), ..] if *gap <= 60 && *next > gap + 20 => {
            Ok((*i, *gap > SAME_PLACE_PX))
        }
        _ => Err(format!("several controls now look like {id}")),
    }
}

/// The control numbered `id` when the app was read, found again in it as it is now.
fn pick<'a>(w: &Win, ctls: &'a [Ctl], words: &[String], id: usize) -> Result<(&'a Ctl, bool)> {
    let seen = LAST_READ
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(&(w.pid, w.started)).cloned());
    let Some(seen) = seen else {
        remember(w, ctls);
        bail!("{} had not been read yet, so its numbers are not known. Nothing was done. It reads:\n{}", w.label(), listing(w, ctls, words));
    };
    let now: Vec<(String, [i32; 4])> = ctls.iter().map(|c| (c.sig(), c.r)).collect();
    match match_seen(&seen, &now, id) {
        Ok((i, moved)) => Ok((&ctls[i], moved)),
        Err(why) => {
            // Not stopping here: the window as it is now, with numbers that hold.
            remember(w, ctls);
            bail!(
                "{why} in {} (it changed since it was read). Nothing was done. It reads now:\n{}",
                w.label(),
                listing(w, ctls, words)
            )
        }
    }
}

/// Words on a control that could delete, pay, send or sign out: those need the user's yes.
fn risky(label: &str) -> bool {
    let l = label.to_lowercase();
    [
        "delete",
        "remove",
        "erase",
        "uninstall",
        "format",
        "pay",
        "buy",
        "purchase",
        "place order",
        "checkout",
        "send",
        "submit",
        "transfer",
        "sign out",
        "log out",
        "logout",
        "unsubscribe",
        "discard",
        "don't save",
        "permanently",
    ]
    .iter()
    .any(|w| l.contains(w))
}

// ── Sharing the desktop ──────────────────────────────────────────────────────

/// Who works in which app right now.
#[derive(Clone, Debug)]
struct Hold {
    pid: u32,
    started: u64,
    app: String,
    who: String,
    label: String,
    front: bool,
    at: Instant,
}

impl Hold {
    fn live(&self) -> bool {
        self.at.elapsed() < if self.front { HOLD_FRONT } else { HOLD_WORKER }
    }
}

static HOLDS: Mutex<Vec<Hold>> = Mutex::new(Vec::new());

fn holder_of(w: &Win) -> Option<Hold> {
    let mut g = HOLDS.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(Hold::live);
    g.iter()
        .find(|h| h.pid == w.pid && h.started == w.started)
        .cloned()
}

/// Takes the app for `caller`, or says who has it. The user's conversation always gets it
/// (the worker there is told to wait); a worker gets an app nobody else is working in.
fn take(w: &Win, caller: &Caller) -> Result<Option<String>> {
    let mut g = HOLDS.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(Hold::live);
    let mut note = None;
    if let Some(h) = g
        .iter()
        .find(|h| h.pid == w.pid && h.started == w.started && h.who != caller.id)
    {
        let left = (if h.front { HOLD_FRONT } else { HOLD_WORKER })
            .saturating_sub(h.at.elapsed())
            .as_secs()
            .max(1);
        if !caller.front {
            if h.front {
                bail!("the user's conversation is working in {} right now, so nothing was done there. Do other parts of the work first, or wait (about {left} s) and try again.", w.app);
            }
            bail!("{} is working in {} right now, so nothing was done there. Work in another app meanwhile, or wait (about {left} s) and try again.", h.label, w.app);
        }
        note = Some(format!(
            "{} was working in {}; it waits now until you are done there.",
            h.label, w.app
        ));
    }
    g.retain(|h| !(h.pid == w.pid && h.started == w.started));
    g.push(Hold {
        pid: w.pid,
        started: w.started,
        app: w.app.clone(),
        who: caller.id.clone(),
        label: caller.label.clone(),
        front: caller.front,
        at: Instant::now(),
    });
    Ok(note)
}

/// Who works where, in one line, for agents that want to know (empty when nobody).
pub fn who_works_where() -> String {
    let mut g = HOLDS.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(Hold::live);
    g.iter()
        .map(|h| format!("{} in {}", h.label, h.app))
        .collect::<Vec<_>>()
        .join("; ")
}

// ── The tool ─────────────────────────────────────────────────────────────────

/// `desktop` tool for the user's conversation (tests, the settings preview).
pub fn run(input: &Value) -> Result<String> {
    run_as(input, &Caller::front())
}

/// `desktop` tool: action = windows | read | find | act | click_at.
pub fn run_as(input: &Value, caller: &Caller) -> Result<String> {
    let action = input["action"]
        .as_str()
        .unwrap_or("read")
        .trim()
        .to_ascii_lowercase();
    let target = input["window"]
        .as_str()
        .or(input["app"].as_str())
        .or(input["target"].as_str())
        .unwrap_or("front");
    match action.as_str() {
        "windows" | "list" => {
            let list: Vec<Value> = windows().iter().take(30).map(Win::info).collect();
            Ok(serde_json::to_string(&json!({ "windows": list }))?)
        }
        "read" | "look" | "controls" => read(target),
        "find" => find(
            target,
            input["text"]
                .as_str()
                .or(input["name"].as_str())
                .unwrap_or(""),
        ),
        "act" => {
            let steps = match &input["steps"] {
                Value::Array(a) => a.clone(),
                Value::String(s) => serde_json::from_str::<Vec<Value>>(s).context("`steps` is not a JSON list")?,
                _ if input["do"].is_string() => vec![input.clone()],
                _ => bail!("give `steps`: a list like [{{\"do\":\"click\",\"id\":3}}, {{\"do\":\"fill\",\"id\":5,\"text\":\"hello\"}}]"),
            };
            act(target, &steps, caller)
        }
        "click_at" => click_at(input, caller),
        other => {
            bail!("unknown desktop action {other:?}; use windows, read, find, act or click_at")
        }
    }
}

/// The app as a numbered list of controls and its text.
fn listing(w: &Win, ctls: &[Ctl], words: &[String]) -> String {
    let mut out = format!("{} — window:{}\n", w.label(), w.hwnd);
    if let Some(h) = holder_of(w) {
        out.push_str(&format!("({} is working in this app.)\n", h.label));
    }
    if ctls.is_empty() {
        out.push_str("This app shows no controls to UI Automation. Look with screen_capture and use desktop action='click_at' with x,y from that screenshot.\n");
    } else {
        out.push_str("Controls (act on them by number with action='act'):\n");
        for (i, c) in ctls.iter().enumerate() {
            let mut line = format!(
                "{} {} {}",
                i + 1,
                role(c.ct).unwrap_or("control"),
                c.label()
            );
            if is_field(c.ct) {
                if c.password {
                    line.push_str(" [password]");
                } else if let Some(v) =
                    value_of(&c.el).filter(|v| !v.trim().is_empty() && v.trim() != c.name.trim())
                {
                    line.push_str(&format!(
                        " = \"{}\"",
                        v.chars().take(120).collect::<String>()
                    ));
                }
            }
            if !c.enabled {
                line.push_str(" (disabled)");
            }
            if let Some(l) = c.layer {
                line.push_str(&format!(" (in open {l})"));
            }
            out.push_str(&line);
            out.push('\n');
        }
    }
    if !words.is_empty() {
        out.push_str("\nText in the window:\n");
        out.push_str(&words.join(" · ").chars().take(MAX_TEXT).collect::<String>());
        out.push('\n');
    }
    out
}

fn read(target: &str) -> Result<String> {
    let mut w = resolve(target)?;
    // A minimized app is shown again (without taking the front) so it can be read and worked.
    unminimize_quietly(&mut w);
    let rd = Reader::new()?;
    let (ctls, words) = rd.walk(&w)?;
    remember(&w, &ctls);
    Ok(listing(&w, &ctls, &words))
}

fn find(target: &str, text: &str) -> Result<String> {
    let q = text.trim().to_lowercase();
    if q.is_empty() {
        bail!("give `text`: the words on the control to find");
    }
    let mut w = resolve(target)?;
    unminimize_quietly(&mut w);
    let rd = Reader::new()?;
    let (ctls, _) = rd.walk(&w)?;
    remember(&w, &ctls);
    let mut hits: Vec<(usize, &Ctl)> = ctls
        .iter()
        .enumerate()
        .filter(|(_, c)| c.name.to_lowercase().contains(&q) || c.auto_id.to_lowercase() == q)
        .collect();
    // The exact words first.
    hits.sort_by_key(|(_, c)| c.name.trim().to_lowercase() != q);
    if hits.is_empty() {
        bail!(
            "no control with \"{}\" in {}. Read the window to see what is there",
            text.trim(),
            w.label()
        );
    }
    let lines: Vec<String> = hits
        .iter()
        .take(12)
        .map(|(i, c)| {
            format!(
                "{} {} {}",
                i + 1,
                role(c.ct).unwrap_or("control"),
                c.label()
            )
        })
        .collect();
    Ok(format!(
        "{} — window:{}\n{}",
        w.label(),
        w.hwnd,
        lines.join("\n")
    ))
}

fn is_media_key(keys: &str) -> bool {
    matches!(
        keys.trim().to_ascii_lowercase().as_str(),
        "playpause"
            | "nexttrack"
            | "prevtrack"
            | "mediastop"
            | "volumeup"
            | "volumedown"
            | "volumemute"
    )
}

fn act(target: &str, steps: &[Value], caller: &Caller) -> Result<String> {
    if steps.is_empty() {
        bail!("no steps to do");
    }
    let mut w = resolve(target)?;
    unminimize_quietly(&mut w);
    let mut done: Vec<String> = Vec::new();
    if let Some(note) = take(&w, caller)? {
        done.push(note);
    }
    let rd = Reader::new()?;
    // The text the last fill put in a box: Enter after it is a send, judged by where it went.
    let mut last_fill: Option<String> = None;
    for (k, s) in steps.iter().enumerate() {
        let n = k + 1;
        let what = s["do"].as_str().unwrap_or("").trim().to_ascii_lowercase();
        let fail = |why: String, done: &[String]| -> anyhow::Error {
            if done.is_empty() {
                anyhow::anyhow!("Step {n}: {why}")
            } else {
                anyhow::anyhow!("Done: {}. Step {n}: {why}", done.join("; "))
            }
        };
        // Still the same app instance? An earlier step may have closed this window (a dialog's
        // OK): then the app's window in front. If the app itself closed, stop.
        if what != "wait" {
            match rebind(&w) {
                Some(now) => {
                    if now.hwnd != w.hwnd {
                        done.push(format!("went on in {}", now.label()));
                    }
                    w = now;
                }
                None => return Err(fail(format!("{} closed (or was started again), so nothing more was done. Read the window you want next.", w.app), &done)),
            }
        }
        let walk = |w: &Win| rd.walk(w).map_err(|e| fail(format!("{e:#}"), &done));
        match what.as_str() {
            "click" | "double_click" | "right_click" | "focus" | "toggle" | "select" | "expand" | "collapse" => {
                let id = s["id"].as_u64().ok_or_else(|| fail("`id` (the control's number) is missing".into(), &done))? as usize;
                let (ctls, words) = walk(&w)?;
                let before = look_of(&ctls, &words);
                let (c, moved) = pick(&w, &ctls, &words, id).map_err(|e| fail(format!("{e:#}"), &done))?;
                let label = c.label();
                let mut used: Option<Press> = None;
                if !c.enabled {
                    return Err(fail(format!("{label} is disabled right now"), &done));
                }
                if what != "focus" && risky(&label) && s["confirmed"].as_bool() != Some(true) {
                    return Err(fail(format!("stopped before {label}: it could delete, pay, send or sign out. Ask the user (a background worker: only what the user allowed when the work was handed over); after the yes repeat this step with confirmed=true"), &done));
                }
                scroll_into_view(&c.el);
                let how = if what == "focus" || (what == "click" && is_field(c.ct)) {
                    // Pressing a text box does not put the cursor in it; focus does.
                    unsafe {
                        let _ = c.el.SetFocus();
                    }
                    format!("focused {label}")
                } else if matches!(what.as_str(), "click" | "toggle" | "select" | "expand" | "collapse") {
                    let wanted = match what.as_str() {
                        "toggle" => Some(Press::Toggle),
                        "select" => Some(Press::Select),
                        "expand" => Some(Press::Expand),
                        "collapse" => Some(Press::Collapse),
                        _ => press_plan(&c.el),
                    };
                    match wanted.map(|p| (p, do_press(&c.el, p))) {
                        Some((p, Ok(how))) => {
                            used = Some(p);
                            format!("{how} {label}")
                        }
                        // The app offers no way, or refused it: a real click on the control.
                        _ => {
                            physical_click(&w, c, MouseButton::Left, 1).map_err(|e| fail(format!("{e:#}"), &done))?;
                            format!("clicked {label}")
                        }
                    }
                } else {
                    let (button, times) = if what == "right_click" { (MouseButton::Right, 1) } else { (MouseButton::Left, 2) };
                    physical_click(&w, c, button, times).map_err(|e| fail(format!("{e:#}"), &done))?;
                    format!("{} {label}", what.replace('_', "-"))
                };
                // A press the app accepted is not proof it did anything: the window must show it.
                // A tick box's state is not part of how it reads, so it is not judged this way.
                let judged = what != "focus" && !(what == "click" && is_field(c.ct)) && used != Some(Press::Toggle) && !matches!(c.ct, CT_CHECKBOX | CT_RADIO);
                let how = if judged && !changed_since(&rd, &w, before) {
                    // Chat and file lists often accept "select" without opening the item: one real click.
                    let list_like = matches!(c.ct, CT_LISTITEM | CT_TREEITEM | CT_DATAITEM) || used == Some(Press::Select);
                    if used.is_some() && list_like && physical_click(&w, c, MouseButton::Left, 1).is_ok() {
                        if changed_since(&rd, &w, before) {
                            format!("{how}; the app's own press did nothing, so it was clicked")
                        } else {
                            format!("{how}, then clicked it — {NOT_CONFIRMED}")
                        }
                    } else {
                        format!("{how} — {NOT_CONFIRMED}")
                    }
                } else {
                    how
                };
                done.push(if moved { format!("{how} (it had moved; found again)") } else { how });
            }
            "fill" | "set" => {
                let id = s["id"].as_u64().map(|v| v as usize);
                let text = s["text"].as_str().unwrap_or("");
                let (ctls, words) = walk(&w)?;
                let (c, note) = field_for(&rd, &w, &ctls, &words, id).map_err(|e| fail(format!("{e:#}"), &done))?;
                if let Some(note) = note {
                    done.push(note);
                }
                let shown = fill(&rd, &w, c, text).map_err(|e| fail(format!("{e:#}"), &done))?;
                last_fill = (!c.password && !text.trim().is_empty()).then(|| text.to_owned());
                let what_in = if c.password { "the password".to_owned() } else { format!("\"{}\"", text.chars().take(60).collect::<String>()) };
                done.push(match shown {
                    Some(v) if !c.password && v.trim() != text.trim() => format!("typed {what_in} into {} (it now shows \"{}\")", c.label(), v.chars().take(80).collect::<String>()),
                    _ => format!("filled {} with {what_in}", c.label()),
                });
            }
            "type" => {
                let text = s["text"].as_str().unwrap_or("");
                bring_front(&w).map_err(|e| fail(format!("{e:#}"), &done))?;
                // Typing outside a text field fires the app's shortcuts instead.
                match rd.focused_in(&w) {
                    Some((_, ct)) if is_field(ct) => {}
                    _ if s["anywhere"].as_bool() == Some(true) => {}
                    _ => return Err(fail("the cursor is not in a text field of that window, so the typing would go nowhere. Use {do:'fill', id, text}, or click the field first (click_at when the app shows no controls), or pass anywhere=true when keys are meant for the app itself".into(), &done)),
                }
                // Any length: long text is pasted; every character is checked to go where it began.
                ghost_gui::human_type(text).map_err(|e| fail(format!("{e:#}"), &done))?;
                last_fill = (!text.trim().is_empty()).then(|| text.to_owned());
                done.push(format!("typed \"{}\"", text.chars().take(60).collect::<String>()));
            }
            "key" | "keys" | "press" => {
                let keys = s["keys"].as_str().or(s["key"].as_str()).unwrap_or("").trim().to_owned();
                if keys.is_empty() {
                    return Err(fail("`keys` is missing, e.g. \"enter\" or \"ctrl+s\"".into(), &done));
                }
                // Music and volume keys work from anywhere: no window is pulled forward for them.
                if !is_media_key(&keys) {
                    bring_front(&w).map_err(|e| fail(format!("{e:#}"), &done))?;
                }
                let enter = matches!(keys.to_ascii_lowercase().as_str(), "enter" | "return");
                let before = if enter { rd.walk(&w).ok().map(|(c, t)| look_of(&c, &t)) } else { None };
                for _ in 0..s["repeat"].as_u64().unwrap_or(1).clamp(1, 50) {
                    ghost_gui::press_chord(&keys).map_err(|e| fail(format!("{e:#}"), &done))?;
                    std::thread::sleep(Duration::from_millis(40));
                }
                // Enter is how chats send and forms submit: the window must show it happened.
                let verdict = match (before, last_fill.take()) {
                    (Some(b), Some(text)) => Some(send_verdict(&rd, &w, b, &text)),
                    (Some(b), None) if !changed_since(&rd, &w, b) => Some(format!(" — {NOT_CONFIRMED}")),
                    _ => None,
                };
                done.push(format!("pressed {keys}{}", verdict.unwrap_or_default()));
                std::thread::sleep(Duration::from_millis(150));
            }
            "scroll" => {
                let dir = s["direction"].as_str().unwrap_or("down").to_ascii_lowercase();
                let amount = s["amount"].as_i64().unwrap_or(5).clamp(1, 50) as i32;
                let (x, y) = match s["id"].as_u64() {
                    Some(id) => {
                        let (ctls, words) = walk(&w)?;
                        pick(&w, &ctls, &words, id as usize).map_err(|e| fail(format!("{e:#}"), &done))?.0.mid()
                    }
                    None => ((w.r[0] + w.r[2]) / 2, (w.r[1] + w.r[3]) / 2),
                };
                bring_front(&w).map_err(|e| fail(format!("{e:#}"), &done))?;
                let (clicks, sideways) = match dir.as_str() {
                    "up" => (amount, false),
                    "left" => (-amount, true),
                    "right" => (amount, true),
                    _ => (-amount, false),
                };
                ghost_gui::scroll_at(x, y, clicks, sideways).map_err(|e| fail(format!("{e:#}"), &done))?;
                done.push(format!("scrolled {dir}"));
                std::thread::sleep(Duration::from_millis(200));
            }
            "drag" => {
                let (ctls, words) = walk(&w)?;
                let from = s["id"].as_u64().ok_or_else(|| fail("`id` (what to drag) is missing".into(), &done))? as usize;
                let to = s["to_id"].as_u64().ok_or_else(|| fail("`to_id` (where to drop it) is missing".into(), &done))? as usize;
                let (a, _) = pick(&w, &ctls, &words, from).map_err(|e| fail(format!("{e:#}"), &done))?;
                let (b, _) = pick(&w, &ctls, &words, to).map_err(|e| fail(format!("{e:#}"), &done))?;
                bring_front(&w).map_err(|e| fail(format!("{e:#}"), &done))?;
                let ((x0, y0), (x1, y1)) = (a.mid(), b.mid());
                ghost_gui::human_drag(x0, y0, x1, y1, MouseButton::Left).map_err(|e| fail(format!("{e:#}"), &done))?;
                done.push(format!("dragged {} onto {}", a.label(), b.label()));
            }
            "wait" => {
                let secs = s["seconds"].as_f64().unwrap_or(1.0).clamp(0.1, 15.0);
                std::thread::sleep(Duration::from_secs_f64(secs));
                done.push(format!("waited {secs} s"));
            }
            "" => return Err(fail("`do` is missing".into(), &done)),
            other => return Err(fail(format!("unknown step {other:?}; use click, double_click, right_click, focus, fill, type, key, scroll, drag or wait"), &done)),
        }
    }
    // Still holding the app: renewed with every action.
    let _ = take(&w, caller);
    // What the window shows afterwards: the evidence any "it's done" must rest on.
    let now = match rebind(&w) {
        Some(_) => format!(
            "{} Read it again before using more numbers.",
            shows_now(&rd, &w)
        ),
        None => resolve("front")
            .ok()
            .map(|a| format!(" Now in front: {}.", a.label()))
            .unwrap_or_default(),
    };
    Ok(format!("Done: {}.{now}", done.join("; ")))
}

/// A box text can go into: an edit or combo box, or a native text area. A web page's own
/// document is not one, though it reads as a text area.
fn typeable(c: &Ctl) -> bool {
    c.enabled && (matches!(c.ct, CT_EDIT | CT_COMBOBOX) || (c.ct == CT_DOCUMENT && !c.web))
}

/// Nearest text box to a place, if one is close enough to be the one meant (an id one off
/// lands on the button beside the box).
const NEAR_FIELD_PX: i32 = 220;

fn nearest_field<'a>(ctls: &'a [Ctl], r: [i32; 4]) -> Option<&'a Ctl> {
    ctls.iter()
        .filter(|c| typeable(c))
        .map(|c| (centre_gap(c.r, r), c))
        .filter(|(gap, _)| *gap <= NEAR_FIELD_PX)
        .min_by_key(|(gap, _)| *gap)
        .map(|(_, c)| c)
}

/// The text box a `fill` means. Its number when that is a text box. Otherwise, instead of
/// stopping (chats and feeds renumber all the time): the box beside the control it named,
/// the box the cursor is in, or the window's only box. Stops only when none is clear.
fn field_for<'a>(
    rd: &Reader,
    w: &Win,
    ctls: &'a [Ctl],
    words: &[String],
    id: Option<usize>,
) -> Result<(&'a Ctl, Option<String>)> {
    let focused = || -> Option<&'a Ctl> {
        let (f, _) = rd.focused_in(w)?;
        ctls.iter().find(|c| typeable(c) && rd.same(&f, &c.el))
    };
    let only = || -> Option<&'a Ctl> {
        let mut boxes = ctls.iter().filter(|c| typeable(c));
        match (boxes.next(), boxes.next()) {
            (Some(c), None) => Some(c),
            _ => None,
        }
    };
    let Some(id) = id else {
        return focused()
            .or_else(only)
            .map(|c| (c, None))
            .ok_or_else(|| anyhow::anyhow!("say which box with `id`: the window has several and the cursor is in none. It reads:\n{}", listing(w, ctls, words)));
    };
    let why = match pick(w, ctls, words, id) {
        Ok((c, _)) if is_field(c.ct) => return Ok((c, None)),
        Ok((c, _)) => {
            if let Some(f) = nearest_field(ctls, c.r) {
                return Ok((
                    f,
                    Some(format!(
                        "{id} was {}, so the box beside it was used: {}",
                        c.label(),
                        f.label()
                    )),
                ));
            }
            format!(
                "{} is a {}, not a text field",
                c.label(),
                role(c.ct).unwrap_or("control")
            )
        }
        Err(e) => format!("{e:#}"),
    };
    // The number did not hold: where it was, the cursor, or the only box.
    let was = LAST_READ
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| {
            m.get(&(w.pid, w.started))
                .and_then(|s| s.get(id.wrapping_sub(1)).map(|s| s.r))
        });
    let found = was
        .and_then(|r| nearest_field(ctls, r))
        .or_else(focused)
        .or_else(only);
    match found {
        Some(f) => {
            remember(w, ctls);
            Ok((
                f,
                Some(format!(
                    "number {id} no longer held, so the text box {} was used",
                    f.label()
                )),
            ))
        }
        None => bail!("{why}"),
    }
}

/// Puts the cursor in a field, replaces its text, and reads back what it shows. A native field
/// takes the value directly; a web page's (or one that refuses) gets real keystrokes once it has focus.
fn fill(rd: &Reader, w: &Win, c: &Ctl, text: &str) -> Result<Option<String>> {
    if !is_field(c.ct) {
        bail!(
            "{} is a {}, not a text field",
            c.label(),
            role(c.ct).unwrap_or("control")
        );
    }
    scroll_into_view(&c.el);
    unsafe {
        let _ = c.el.SetFocus();
    }
    std::thread::sleep(Duration::from_millis(80));
    if !c.web {
        let set = unsafe {
            c.el.GetCurrentPattern(UIA_ValuePatternId)
                .and_then(|p| p.cast::<IUIAutomationValuePattern>())
                .is_ok_and(|vp| {
                    !vp.CurrentIsReadOnly().is_ok_and(|b| b.as_bool())
                        && vp.SetValue(&BSTR::from(text)).is_ok()
                })
        };
        if set && value_of(&c.el).as_deref().is_some_and(|v| v == text) {
            return Ok(Some(text.to_owned()));
        }
    }
    bring_front(w)?;
    let r = live_rect(&c.el).unwrap_or(c.r);
    // The top line of a tall field, where its text starts.
    let (x, y) = ((r[0] + r[2]) / 2, ((r[1] + r[3]) / 2).min(r[1] + 12));
    on_top_at(w, x, y)?;
    ghost_gui::human_click(x, y, MouseButton::Left, 1)?;
    std::thread::sleep(Duration::from_millis(90));
    let here = rd.focused_in(w).is_some_and(|(f, _)| {
        rd.same(&f, &c.el)
            || live_rect(&f)
                .is_some_and(|fr| fr[0] < r[2] && r[0] < fr[2] && fr[1] < r[3] && r[1] < fr[3])
    });
    if !here {
        bail!(
            "could not put the cursor in {}, so nothing was typed",
            c.label()
        );
    }
    ghost_gui::press_chord("ctrl+a")?;
    if text.is_empty() {
        ghost_gui::press_chord("delete")?;
    } else {
        ghost_gui::human_type(text)?;
    }
    std::thread::sleep(Duration::from_millis(120));
    Ok(value_of(&c.el))
}

/// The app is on top at that point; if something covers it, it is brought forward once more.
fn on_top_at(w: &Win, x: i32, y: i32) -> Result<()> {
    if w.owns_pid(pid_at(x, y)) {
        return Ok(());
    }
    bring_front(w)?;
    if w.owns_pid(pid_at(x, y)) {
        return Ok(());
    }
    let over = windows()
        .into_iter()
        .find(|o| o.contains(x, y) && !o.minimized)
        .map(|o| o.label())
        .unwrap_or_else(|| "another window".into());
    bail!(
        "{over} covers that spot of {}, so nothing was clicked. Move or close it, then try again.",
        w.app
    )
}

/// A real click on a control's middle, in its own window, with that window in front and
/// nothing else on top at that point.
fn physical_click(w: &Win, c: &Ctl, button: MouseButton, times: u32) -> Result<()> {
    let r = live_rect(&c.el).unwrap_or(c.r);
    let (x, y) = ((r[0] + r[2]) / 2, (r[1] + r[3]) / 2);
    let wr = c.win_r;
    if !(x >= wr[0] && x < wr[2] && y >= wr[1] && y < wr[3]) {
        bail!("that control is outside its window right now; scroll it into view first");
    }
    bring_front(w)?;
    on_top_at(w, x, y)?;
    ghost_gui::human_click(x, y, button, times)
}

/// The fallback for apps that show no controls: a click at a point of the last screenshot.
fn click_at(input: &Value, caller: &Caller) -> Result<String> {
    let x = input["x"]
        .as_f64()
        .context("`x` is required (pixels of the last screenshot)")?;
    let y = input["y"]
        .as_f64()
        .context("`y` is required (pixels of the last screenshot)")?;
    let (px, py) = super::computer::to_screen(x, y, input["coord_space"].as_str())?;
    let named = input["window"]
        .as_str()
        .or(input["app"].as_str())
        .filter(|t| !t.trim().is_empty() && !t.eq_ignore_ascii_case("front"));
    // The app meant: the one named, else the one on top at that point.
    let w = match named {
        Some(t) => {
            let w = resolve(t)?;
            if !w.contains(px, py) {
                bail!("({x},{y}) is not on {}; nothing was clicked. Take a new screenshot and look again", w.label());
            }
            Some(w)
        }
        None => {
            let pid = pid_at(px, py);
            windows()
                .into_iter()
                .find(|o| o.owns_pid(pid) && o.contains(px, py))
        }
    };
    let mut note = String::new();
    if let Some(w) = &w {
        if let Some(n) = take(w, caller)? {
            note = format!(" {n}");
        }
        bring_front(w)?;
        on_top_at(w, px, py)?;
    }
    let button = input["button"]
        .as_str()
        .and_then(MouseButton::from_name)
        .unwrap_or(MouseButton::Left);
    let times = if input["double"].as_bool() == Some(true) {
        2
    } else {
        1
    };
    // Apps that show no controls are judged by their pixels: the window before and after.
    let area = w
        .as_ref()
        .map(|w| [w.r[0], w.r[1], w.r[2] - w.r[0], w.r[3] - w.r[1]])
        .filter(|a| a[2] > 0 && a[3] > 0);
    let pixels = |a: [i32; 4]| {
        use std::hash::{Hash, Hasher};
        crate::screen::capture_rgba(Some(a)).ok().map(|(_, _, px)| {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            px.hash(&mut h);
            h.finish()
        })
    };
    let before = area.and_then(pixels);
    ghost_gui::human_click(px, py, button, times)?;
    let mut changed = None;
    if let (Some(a), Some(b)) = (area, before) {
        let until = Instant::now() + SETTLE;
        changed = Some(false);
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(250));
            if pixels(a).is_some_and(|now| now != b) {
                changed = Some(true);
                break;
            }
        }
    } else {
        std::thread::sleep(Duration::from_millis(200));
    }
    let on = w.map(|w| format!(" on {}", w.label())).unwrap_or_default();
    Ok(match changed {
        Some(false) => format!("Clicked at ({x},{y}) of the screenshot{on}.{note} {NOT_CONFIRMED}."),
        _ => format!("Clicked at ({x},{y}) of the screenshot{on}.{note} The window changed; look again to check it is what you wanted."),
    })
}

/// Whether a `desktop` call moves the real mouse or keyboard (for the input lock and one-at-a-time).
pub fn drives_input(input: &Value) -> bool {
    matches!(
        input["action"]
            .as_str()
            .unwrap_or("read")
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "act" | "click_at"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn risky_words_need_a_yes() {
        for l in [
            "\"Delete\"",
            "\"Send now\"",
            "\"Place order\"",
            "\"Sign out\"",
            "\"Pay ₹499\"",
        ] {
            assert!(risky(l), "{l}");
        }
        for l in ["\"Save\"", "\"Open\"", "\"Search\"", "\"Next\""] {
            assert!(!risky(l), "{l}");
        }
    }

    #[test]
    fn known_roles_only() {
        assert_eq!(role(CT_BUTTON), Some("button"));
        assert_eq!(role(CT_DOCUMENT), Some("text area"));
        assert!(
            role(CT_TEXT).is_none(),
            "plain text is read as words, not as a control"
        );
        assert!(is_field(CT_EDIT) && is_field(CT_COMBOBOX) && !is_field(CT_BUTTON));
        assert!(is_media_key("playpause") && !is_media_key("ctrl+s"));
    }

    #[test]
    fn act_needs_steps() {
        let e = run(&json!({ "action": "act", "window": "front" }))
            .unwrap_err()
            .to_string();
        assert!(e.contains("steps") || e.contains("window"), "{e}");
    }

    #[test]
    fn a_send_is_judged_by_where_the_text_went() {
        assert!(
            send_words(true, true, true).contains("NOT SENT"),
            "text still in the box: not sent, whatever else changed"
        );
        assert!(send_words(true, false, true).contains("sent: the box is empty"));
        assert!(send_words(true, false, false).contains("read it again"));
        assert!(send_words(false, false, false).contains("NOT CONFIRMED"));
    }

    #[test]
    fn a_window_that_shows_new_words_has_changed() {
        let before = look_of(&[], &["list".to_owned(), "item one".to_owned()]);
        assert_eq!(
            before,
            look_of(&[], &["list".to_owned(), "item one".to_owned()]),
            "same reading, same look"
        );
        assert_ne!(
            before,
            look_of(&[], &["item one".to_owned(), "details".to_owned()]),
            "something opened"
        );
        assert!(
            NOT_CONFIRMED.starts_with("NOT CONFIRMED"),
            "the prompts look for these words"
        );
    }

    #[test]
    fn web_view_processes_belong_to_their_app() {
        // app 100 -> msedgewebview2 200 -> renderer 300; 400 is someone else's.
        let parents: HashMap<u32, u32> = [(200, 100), (300, 200), (400, 7), (100, 4)]
            .into_iter()
            .collect();
        assert!(chain_reaches(&parents, 200, 100));
        assert!(
            chain_reaches(&parents, 300, 100),
            "a renderer is the app's grandchild"
        );
        assert!(!chain_reaches(&parents, 400, 100));
        assert!(!chain_reaches(&parents, 999, 100), "unknown process");
        let looped: HashMap<u32, u32> = [(5, 6), (6, 5)].into_iter().collect();
        assert!(!chain_reaches(&looped, 5, 100), "a parent loop ends");
    }

    #[test]
    fn numbers_follow_the_control_and_refuse_when_unsure() {
        let s = |sig: &str, x: i32| (sig.to_owned(), [x, 10, x + 20, 30]);
        let seen: Vec<Seen> = [s("b|Save|", 0), s("b|Open|", 100), s("b|Close|", 200)]
            .into_iter()
            .map(|(sig, r)| Seen { sig, r })
            .collect();
        // Unchanged.
        assert_eq!(
            match_seen(
                &seen,
                &[s("b|Save|", 0), s("b|Open|", 100), s("b|Close|", 200)],
                2
            ),
            Ok((1, false))
        );
        // A row was added above and everything moved down a place: found again.
        assert_eq!(
            match_seen(
                &seen,
                &[
                    s("b|New|", 0),
                    s("b|Save|", 30),
                    s("b|Open|", 130),
                    s("b|Close|", 230)
                ],
                2
            ),
            Ok((2, true))
        );
        // Gone.
        assert!(match_seen(&seen, &[s("b|Save|", 0)], 3).is_err());
        // Two of them now, both far from where it was: not certain.
        assert!(match_seen(&seen, &[s("b|Open|", 400), s("b|Open|", 500)], 2).is_err());
        // Two, one clearly where it was.
        assert_eq!(
            match_seen(&seen, &[s("b|Open|", 102), s("b|Open|", 500)], 2),
            Ok((0, false))
        );
        assert!(match_seen(&seen, &[], 0).is_err() && match_seen(&seen, &[], 9).is_err());
    }

    #[test]
    fn the_conversation_goes_first_and_workers_share() {
        let w = Win {
            hwnd: 1,
            pid: 424242,
            frame_pid: 424242,
            started: 7,
            app: "excel".into(),
            title: "Book1".into(),
            r: [0, 0, 10, 10],
            minimized: false,
        };
        let worker = Caller {
            id: "run:a".into(),
            label: "background worker \"a\"".into(),
            front: false,
        };
        let other = Caller {
            id: "run:b".into(),
            label: "background worker \"b\"".into(),
            front: false,
        };
        assert!(take(&w, &worker).unwrap().is_none());
        assert!(
            take(&w, &worker).unwrap().is_none(),
            "the same worker again"
        );
        let e = take(&w, &other).unwrap_err().to_string();
        assert!(e.contains("worker \"a\"") && e.contains("excel"), "{e}");
        let note = take(&w, &Caller::front())
            .unwrap()
            .expect("the worker is told");
        assert!(note.contains("worker \"a\""), "{note}");
        let e = take(&w, &worker).unwrap_err().to_string();
        assert!(e.contains("conversation"), "{e}");
        assert!(who_works_where().contains("excel"));
        HOLDS.lock().unwrap().retain(|h| h.pid != 424242);
    }

    /// Reads real windows without touching the mouse or keyboard. Needs a desktop.
    #[test]
    #[ignore = "reads the windows of the real desktop"]
    fn reads_real_windows_without_input() {
        let list = run(&json!({ "action": "windows" })).unwrap();
        assert!(list.contains("\"windows\""), "{list}");
        let started = std::time::Instant::now();
        let out = run(&json!({ "action": "read", "window": "front" })).unwrap();
        println!(
            "read front in {:?}:\n{}",
            started.elapsed(),
            out.chars().take(1500).collect::<String>()
        );
        assert!(out.contains("window:"), "{out}");
    }

    /// Notepad end to end: read, fill by number, read back. Needs a desktop.
    #[test]
    #[ignore = "opens Notepad on the real desktop"]
    fn notepad_read_fill_read() {
        let mut child = std::process::Command::new("notepad.exe").spawn().unwrap();
        std::thread::sleep(Duration::from_secs(2));
        let out = run(&json!({ "action": "read", "window": "notepad" })).unwrap();
        let line = out
            .lines()
            .find(|l| l.contains("text area") || l.contains("text field"))
            .expect(&out)
            .to_owned();
        let id: u64 = line.split_whitespace().next().unwrap().parse().unwrap();
        let r = run(&json!({ "action": "act", "window": "notepad", "steps": [{ "do": "fill", "id": id, "text": "Ghost hands 4711" }] })).unwrap();
        assert!(
            r.contains("Ghost hands 4711") || r.contains("filled"),
            "{r}"
        );
        let again = run(&json!({ "action": "read", "window": "notepad" })).unwrap();
        assert!(again.contains("Ghost hands 4711"), "{again}");
        let _ = child.kill();
    }
}
