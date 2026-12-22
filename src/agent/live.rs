// The live voice conversation, run by Pipecat (`stt/pipecat_voice.py`) with
// Google Gemini Live: the microphone goes to Gemini and its voice comes back,
// with barge-in, software echo suppression, key rotation and reconnects.
// Ghost's tools run here in Rust; the Python side asks for them by name.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

// ── Public events ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub enum LiveEvent {
    Connected,
    UserTranscript(String),
    ModelTranscript(String),
    Status(String),
    ActiveKey(usize),
    Error(String),
    Stopped,
}

// ── Session handle ────────────────────────────────────────────────────────────

#[derive(Clone)]
pub struct ScreenController {
    active: Arc<AtomicBool>,
    share_generation: Arc<AtomicU64>,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
}

impl ScreenController {
    pub fn is_enabled(&self) -> bool {
        self.active.load(Ordering::SeqCst) && self.share_generation.load(Ordering::SeqCst) % 2 == 1
    }

    pub fn set_enabled(&self, enabled: bool) {
        // Odd generations are enabled. Serialize transitions with frame writes so an
        // in-flight capture from an older generation cannot cross an off/on boundary.
        let generation = {
            let mut guard = self.stdin.lock().unwrap_or_else(|e| e.into_inner());
            let Some(stdin) = guard.as_mut() else { return };
            if !self.active.load(Ordering::SeqCst) || self.is_enabled() == enabled {
                return;
            }
            let cmd = serde_json::json!({ "op": "screen_share", "enabled": enabled });
            if writeln!(stdin, "{cmd}")
                .and_then(|_| stdin.flush())
                .is_err()
            {
                return;
            }
            self.share_generation.fetch_add(1, Ordering::SeqCst) + 1
        };
        if !enabled {
            return;
        }
        let active = self.active.clone();
        let share_generation = self.share_generation.clone();
        let stdin_arc = self.stdin.clone();
        let worker = std::thread::Builder::new()
            .name("ghost-live-screen".into())
            .spawn(move || {
                use base64::Engine as _;
                let mut previous_frame = Vec::new();
                let mut previous_view = None;
                let mut last_sent = std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_secs(30))
                    .unwrap_or_else(std::time::Instant::now);
                let current = || {
                    active.load(Ordering::SeqCst)
                        && share_generation.load(Ordering::SeqCst) == generation
                };
                while current() {
                    if let Ok((w, h, rgb, view)) = crate::screen::capture_live_frame_rgb(1024) {
                        let changed = rgb != previous_frame || previous_view != Some((w, h, view));
                        if changed || last_sent.elapsed() >= std::time::Duration::from_secs(12) {
                            let b64 = base64::engine::general_purpose::STANDARD.encode(&rgb);
                            let line = serde_json::json!({
                                "op": "video_frame",
                                "w": w,
                                "h": h,
                                "rgb_b64": b64,
                            })
                            .to_string();
                            let mut guard = stdin_arc.lock().unwrap_or_else(|e| e.into_inner());
                            if !current() {
                                break;
                            }
                            let Some(stdin) = guard.as_mut() else { break };
                            if writeln!(stdin, "{line}")
                                .and_then(|_| stdin.flush())
                                .is_err()
                            {
                                break;
                            }
                            // Points the model reads off this frame map back to the screen.
                            let [vx, vy, vw, vh] = view;
                            super::computer::remember_shot(vx, vy, vw as u32, vh as u32, w, h);
                            drop(guard);
                            previous_frame = rgb;
                            previous_view = Some((w, h, view));
                            last_sent = std::time::Instant::now();
                        }
                    }
                    for _ in 0..25 {
                        if !current() {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                }
            });
        if let Err(error) = worker {
            tracing::warn!("Could not start screen capture: {error}");
            let mut guard = self.stdin.lock().unwrap_or_else(|e| e.into_inner());
            if self
                .share_generation
                .compare_exchange(
                    generation,
                    generation + 1,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                )
                .is_ok()
            {
                if let Some(stdin) = guard.as_mut() {
                    let _ = writeln!(stdin, "{{\"op\":\"screen_share\",\"enabled\":false}}");
                    let _ = stdin.flush();
                }
            }
        }
    }
}

pub struct LiveSession {
    active: Arc<AtomicBool>,
    share_generation: Arc<AtomicU64>,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    child: Arc<Mutex<Option<Child>>>,
    /// The voice process is in a job that ends it when Ghost ends, however Ghost ends: a voice
    /// left behind by a crashed or closed Ghost went on talking over the next one.
    #[cfg(windows)]
    _job: Option<super::mcp::JobHandle>,
}

/// Is a live voice session on right now (Gemini is the voice then, and nothing else speaks)?
static VOICE_ON: AtomicBool = AtomicBool::new(false);
/// Counts the sessions started, so a late end of an old one is told apart from the new one.
static SESSION: AtomicU64 = AtomicU64::new(0);

pub fn voice_on() -> bool {
    VOICE_ON.load(Ordering::SeqCst)
}

/// Ghost's own Python processes whose Ghost is gone: a live voice from a Ghost that crashed, or
/// from a build before the job above, keeps talking over the new one. Only Ghost's private
/// Python (`.tools\python311`) is looked at, and only processes whose parent no longer exists.
#[cfg(windows)]
fn end_orphaned_voices(py: &std::path::Path) {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    };
    let want = py.to_string_lossy().to_lowercase();
    let mut all: Vec<(u32, u32, String)> = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return;
        };
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let n = e
                    .szExeFile
                    .iter()
                    .position(|c| *c == 0)
                    .unwrap_or(e.szExeFile.len());
                all.push((
                    e.th32ProcessID,
                    e.th32ParentProcessID,
                    String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase(),
                ));
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        let alive: std::collections::HashSet<u32> = all.iter().map(|p| p.0).collect();
        for (pid, parent, exe) in &all {
            if exe != "python.exe" || alive.contains(parent) {
                continue;
            }
            let Ok(h): windows::core::Result<HANDLE> = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
                false,
                *pid,
            ) else {
                continue;
            };
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            if QueryFullProcessImageNameW(
                h,
                PROCESS_NAME_WIN32,
                windows::core::PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok()
                && String::from_utf16_lossy(&buf[..len as usize]).to_lowercase() == want
            {
                tracing::warn!("ending a voice left behind by an earlier Ghost (pid {pid})");
                let _ = TerminateProcess(h, 1);
            }
            let _ = CloseHandle(h);
        }
    }
}

/// The file at `rel` beside ghost.exe or in any folder above it (a build runs from
/// target\debug inside the checkout), then under the current folder: so Ghost finds its own
/// files wherever it was put, on any drive.
pub(crate) fn find_beside_ghost(rel: &[&str]) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    let near_exe: Vec<PathBuf> = exe
        .as_deref()
        .and_then(std::path::Path::parent)
        .map(|d| {
            d.ancestors()
                .map(std::path::Path::to_path_buf)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    near_exe
        .into_iter()
        .chain(std::env::current_dir().ok())
        .map(|base| rel.iter().fold(base, |p, r| p.join(r)))
        .find(|p| p.is_file())
}

fn resolve_python() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("GHOST_STT_PYTHON") {
        let pb = PathBuf::from(p.trim());
        if pb.is_file() {
            return Some(pb);
        }
    }
    find_beside_ghost(&[".tools", "python311", "python.exe"])
}

pub fn resolve_python_public() -> Option<PathBuf> {
    resolve_python()
}

fn resolve_pipecat_script() -> Option<PathBuf> {
    find_beside_ghost(&["stt", "pipecat_voice.py"])
}

fn resolve_gemini_keys_pool(dir: &std::path::Path) -> (String, String, usize) {
    let gw = super::gateway::Gateway::load(dir).unwrap_or_default();
    let ordered = super::gateway::live_api_keys_ordered(&gw, dir);
    let active_slot = ordered
        .first()
        .map(|(idx, _)| idx + 1)
        .unwrap_or_else(|| super::gateway::active_live_slot_idx(&gw, dir) + 1);
    let primary = ordered
        .first()
        .map(|(_, k)| k.clone())
        .or_else(|| gw.find("gemini").and_then(|p| super::gateway::key(dir, p)))
        .unwrap_or_else(|| std::env::var("GEMINI_API_KEY").unwrap_or_default());
    let pool: Vec<serde_json::Value> = ordered
        .into_iter()
        .map(|(idx, k)| serde_json::json!({ "slot": idx + 1, "key": k }))
        .collect();
    let pool_json = serde_json::to_string(&pool).unwrap_or_else(|_| "[]".into());
    (primary, pool_json, active_slot)
}

/// Core automation, desktop, mouse, keyboard, window, browser, shell, file, system & scheduler
/// tools registered directly on Gemini Live with full parameter schemas. All other Ghost tools
/// remain callable immediately via `ghost_fast_tool` or background workers.
pub const LIVE_DIRECT_TOOLS: &[&str] = &[
    "open",
    "ghosttab",
    // The one way to work other apps: read a window's controls, act on them by number.
    "desktop",
    "cli_anything",
    "ghost_install_github",
    "app_launch",
    "app_close",
    "focus_window",
    "place_window",
    "window_control",
    "window_verify",
    "list_windows",
    "clipboard",
    "input_control",
    "screen_capture",
    "system_monitor",
    "system_volume",
    "run_shell",
    "read_file",
    "write_file",
    "list_dir",
    "web_search",
    "fetch_url",
    "weather",
    "schedule_task",
    "list_tasks",
    "cancel_task",
    "pty_terminal",
    "remember",
    "recall",
];

/// Summarize configured ready gateway providers, models, and task routes for Gemini Live's prompt.
pub fn build_model_roster(dir: &std::path::Path) -> String {
    let Ok(gw) = super::gateway::Gateway::load(dir) else {
        return String::new();
    };
    let mut lines = Vec::new();
    let ready_providers: Vec<String> = gw
        .providers
        .iter()
        .filter(|p| super::gateway::ready(dir, p))
        .map(|p| {
            let active_m = gw.model_for(p);
            let locality = if super::gateway::Gateway::is_local_provider(p) {
                "local/offline"
            } else {
                "cloud"
            };
            let mut models_preview: Vec<String> = Vec::new();
            if !active_m.is_empty() {
                models_preview.push(active_m);
            }
            for m in &p.models {
                if models_preview.len() >= 4 {
                    break;
                }
                if !m.trim().is_empty() && !models_preview.iter().any(|x| x == m.trim()) {
                    models_preview.push(m.trim().to_owned());
                }
            }
            format!(
                "{} ({}, models: {})",
                p.id,
                locality,
                models_preview.join(", ")
            )
        })
        .collect();
    if !ready_providers.is_empty() {
        lines.push(format!("Ready providers: {}", ready_providers.join(" | ")));
    }
    if !gw.routes.is_empty() {
        let mut route_parts: Vec<String> = gw
            .routes
            .iter()
            .filter(|r| !r.provider.trim().is_empty())
            .map(|r| format!("{}->{}:{}", r.kind, r.provider, r.model))
            .collect();
        route_parts.sort();
        if !route_parts.is_empty() {
            lines.push(format!("Configured routes: {}", route_parts.join(", ")));
        }
    }
    lines.join("\n")
}

fn write_stdin_json(stdin_arc: &Arc<Mutex<Option<ChildStdin>>>, payload: &serde_json::Value) {
    if let Ok(mut guard) = stdin_arc.lock() {
        if let Some(stdin) = guard.as_mut() {
            let line = payload.to_string();
            let _ = writeln!(stdin, "{line}");
            let _ = stdin.flush();
        }
    }
}

impl LiveSession {
    pub fn start<F, R, D>(
        cfg: crate::config::Config,
        dir: std::path::PathBuf,
        specs: Vec<super::provider::ToolSpec>,
        on_event: F,
        run_tool: R,
        _delegate: D,
    ) -> Self
    where
        F: Fn(LiveEvent) + Send + Sync + 'static,
        R: Fn(
                String,
                serde_json::Value,
            )
                -> std::pin::Pin<Box<dyn std::future::Future<Output = (String, bool)> + Send>>
            + Send
            + Sync
            + 'static,
        D: Fn(String, String, String, String) -> anyhow::Result<()> + Send + Sync + 'static,
    {
        let active = Arc::new(AtomicBool::new(true));
        let share_generation = Arc::new(AtomicU64::new(0));
        let stdin_arc: Arc<Mutex<Option<ChildStdin>>> = Arc::new(Mutex::new(None));
        let child_arc: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));

        let Some(py) = resolve_python() else {
            on_event(LiveEvent::Error(
                "Python 3.11 not found for Pipecat voice pipeline".into(),
            ));
            active.store(false, Ordering::SeqCst);
            return Self {
                active,
                share_generation,
                stdin: stdin_arc,
                child: child_arc,
                #[cfg(windows)]
                _job: None,
            };
        };
        let Some(script) = resolve_pipecat_script() else {
            on_event(LiveEvent::Error("stt/pipecat_voice.py not found".into()));
            active.store(false, Ordering::SeqCst);
            return Self {
                active,
                share_generation,
                stdin: stdin_arc,
                child: child_arc,
                #[cfg(windows)]
                _job: None,
            };
        };

        let (gemini_key, gemini_keys_json, gemini_active_slot) = resolve_gemini_keys_pool(&dir);
        let active_db = crate::config::Config::active_db_path();
        let memory_ctx = super::db::Db::open(&active_db)
            .map(|db| {
                // What is running and what is fresh is in there; the rest is one call of
                // ghost_session_status or ghost_memory_recall away.
                let cog = super::memory::cognitive_context_block(&db, "", false);
                let goals = super::goals::context_block(&db).unwrap_or_default();
                // The board first: the prompt is cut from the end.
                [super::board::opening_block(&db), cog, goals]
                    .into_iter()
                    .filter(|b| !b.trim().is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n")
            })
            .unwrap_or_default();
        // The personality the user wrote (VOICE.md, else the default) plus SOUL.md and
        // USER.md: the same words the typed voice brain gets, so both sound alike.
        let persona: String = format!(
            "{}{}",
            super::voice::persona(&dir),
            super::personal::prompt_block(&dir)
        )
        .chars()
        .take(9_000)
        .collect();
        let all_tool_names: Vec<String> = specs.iter().map(|s| s.name.clone()).collect();
        let all_tools_csv = all_tool_names.join(",");
        let mut live_direct: Vec<String> =
            LIVE_DIRECT_TOOLS.iter().map(|s| (*s).to_owned()).collect();
        // The user's own services, for a quick look. Every other plugin tool is reached through
        // ghost_fast_tool: dozens of them here only make the right one harder to pick.
        const OWN_SERVICES: &[&str] = &[
            "gmail", "calendar", "contacts", "drive", "whatsapp", "slack", "telegram", "outlook",
            "notion", "todo",
        ];
        for s in &specs {
            if s.name.starts_with("mcp_")
                && OWN_SERVICES
                    .iter()
                    .any(|k| s.name.to_ascii_lowercase().contains(k))
                && !live_direct.iter().any(|x| x == &s.name)
                && live_direct.len() < LIVE_DIRECT_TOOLS.len() + 12
            {
                live_direct.push(s.name.clone());
            }
        }
        // The user's picks after the core while there is room (see VOICE_DIRECT_MAX); the
        // rest stay one call away through ghost_fast_tool, named first in its list.
        let mut overflow: Vec<String> = Vec::new();
        for t in &cfg.quick_tools {
            let lt = t.trim().to_ascii_lowercase();
            // A pick saved before a tool was retired (the old mouse and key tools) is skipped.
            if lt.is_empty()
                || live_direct.contains(&lt)
                || overflow.contains(&lt)
                || !specs.iter().any(|s| s.name == lt)
            {
                continue;
            }
            // GhostTab drives the browser already; a declaration per browser_* tool only crowds the list.
            if lt.starts_with("browser_") && live_direct.iter().any(|x| x == "ghosttab") {
                continue;
            }
            if live_direct.len() < super::voice::VOICE_DIRECT_MAX {
                live_direct.push(lt);
            } else {
                overflow.push(lt);
            }
        }
        let quick_tools_json = serde_json::to_string(&live_direct).unwrap_or_else(|_| "[]".into());
        let model_roster = build_model_roster(&dir);
        let skills_summary = {
            let list = super::skills::discover_all(&dir);
            let mut out = String::new();
            for s in &list {
                let entry = format!("{}: {}", s.name, super::text::preview(&s.description, 60));
                if out.len() + entry.len() + 3 > 5500 {
                    // Append remaining skill names concisely so the model still knows they exist.
                    let remaining: Vec<&str> = list
                        .iter()
                        .skip_while(|x| x.name != s.name)
                        .map(|x| x.name.as_str())
                        .collect();
                    if !remaining.is_empty() {
                        out.push_str(" | more_skills: ");
                        out.push_str(&remaining.join(", "));
                    }
                    break;
                }
                if !out.is_empty() {
                    out.push_str(" | ");
                }
                out.push_str(&entry);
            }
            out
        };
        let compact_specs: Vec<serde_json::Value> = specs
            .iter()
            .map(|s| {
                let g = super::voice::to_gemini_schema(&s.input_schema);
                let props = g
                    .get("properties")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                let req = g
                    .get("required")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!([]));
                let desc: String = s.description.chars().take(280).collect();
                serde_json::json!({
                    "name": s.name,
                    "description": desc,
                    "properties": props,
                    "required": req,
                })
            })
            .collect();
        let tool_specs_json = serde_json::to_string(&compact_specs).unwrap_or_else(|_| "[]".into());
        let specs_file = dir.join(".pipecat_tool_specs.json");
        let specs_file_env = if tool_specs_json.len() > 20_000 {
            let _ = std::fs::write(&specs_file, &tool_specs_json);
            specs_file.to_string_lossy().into_owned()
        } else {
            String::new()
        };

        let si = super::ghost_gui::screen_info();
        let screen_geometry = format!(
            "virtual_origin=({},{}), virtual_size={}x{}, primary={}x{}; live_screen_share_max_width=1024. \
             To work an app: desktop action='read' (window='front' or its name) lists its controls with numbers; then desktop action='act' \
             with steps on those numbers ({{do:'click',id}}, {{do:'fill',id,text}}, {{do:'key',keys}}). The screen frames are for looking only; \
             desktop action='click_at' with x,y in a frame's pixels is only for an app whose read shows no controls.{}",
            si.virtual_x, si.virtual_y, si.virtual_w, si.virtual_h, si.primary_w, si.primary_h,
            crate::agent::db::Db::open(&crate::config::Config::active_db_path())
                .map(|db| super::motor::context_block(&db, &super::motor::front_app()))
                .unwrap_or_default()
        );

        let mut cmd = Command::new(&py);
        cmd.arg("-u")
            .arg(&script)
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONUTF8", "1")
            .env("PIPECAT_INPUT_DEVICE", &cfg.microphone)
            .env("PIPECAT_QUICK_TOOLS", &quick_tools_json)
            .env("PIPECAT_PREFERRED_TOOLS", overflow.join(","))
            .env("PIPECAT_ALL_TOOLS", &all_tools_csv)
            .env("PIPECAT_MODEL_ROSTER", &model_roster)
            .env("PIPECAT_SKILLS_SUMMARY", &skills_summary)
            .env("PIPECAT_SCREEN_GEOMETRY", &screen_geometry)
            .env(
                "PIPECAT_TOOL_SPECS",
                if specs_file_env.is_empty() {
                    tool_specs_json.as_str()
                } else {
                    ""
                },
            )
            .env("PIPECAT_TOOL_SPECS_FILE", &specs_file_env)
            .env("GEMINI_API_KEY", &gemini_key)
            .env("PIPECAT_GEMINI_KEYS", &gemini_keys_json)
            .env("PIPECAT_GEMINI_ACTIVE_SLOT", gemini_active_slot.to_string())
            .env("PIPECAT_MEMORY_CONTEXT", &memory_ctx)
            .env("PIPECAT_SYSTEM_PROMPT", super::voice::LIVE_VOICE_STYLE_RULE)
            .env("PIPECAT_PERSONA", &persona)
            .env("PIPECAT_VOICE", &cfg.voice_name)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }

        // A voice still talking from a Ghost that is gone would answer next to this one.
        #[cfg(windows)]
        end_orphaned_voices(&py);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                on_event(LiveEvent::Error(format!("Failed to start Pipecat: {e}")));
                active.store(false, Ordering::SeqCst);
                return Self {
                    active,
                    share_generation,
                    stdin: stdin_arc,
                    child: child_arc,
                    #[cfg(windows)]
                    _job: None,
                };
            }
        };

        *stdin_arc.lock().unwrap() = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        #[cfg(windows)]
        let job = {
            use std::os::windows::io::AsRawHandle;
            super::mcp::JobHandle::assign(child.as_raw_handle())
                .map_err(|e| {
                    tracing::warn!("the live voice could not be tied to Ghost's life: {e:#}")
                })
                .ok()
        };
        *child_arc.lock().unwrap() = Some(child);
        let my_turn = SESSION.fetch_add(1, Ordering::SeqCst) + 1;
        VOICE_ON.store(true, Ordering::SeqCst);

        let last_err_line: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
        let last_err_writer = last_err_line.clone();
        if let Some(err_stream) = stderr {
            std::thread::Builder::new()
                .name("ghost-pipecat-stderr".into())
                .spawn(move || {
                    for line in BufReader::new(err_stream).lines().map_while(Result::ok) {
                        let t = line.trim();
                        if !t.is_empty() {
                            *last_err_writer.lock().unwrap_or_else(|e| e.into_inner()) =
                                t.to_owned();
                            if t.contains("ERROR")
                                || t.contains("WARNING")
                                || t.contains("Traceback")
                            {
                                tracing::warn!("pipecat: {t}");
                            } else {
                                tracing::info!("pipecat: {t}");
                            }
                        }
                    }
                })
                .ok();
        }

        let active_rd = active.clone();
        let child_rd = child_arc.clone();
        let stdin_rd = stdin_arc.clone();
        let run_tool = Arc::new(run_tool);
        std::thread::Builder::new()
            .name("ghost-pipecat-stdout".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(4)
                    .enable_all()
                    .build()
                    .ok();
                let mut saw_ready = false;
                let mut saw_error = false;
                if let Some(out) = stdout {
                    for line in BufReader::new(out).lines().map_while(Result::ok) {
                        let t = line.trim();
                        if t.is_empty() {
                            continue;
                        }
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(t) {
                            match v["event"].as_str().unwrap_or("") {
                                "ready" => {
                                    saw_ready = true;
                                    on_event(LiveEvent::Connected);
                                }
                                "user" => {
                                    if let Some(txt) = v["text"].as_str() {
                                        on_event(LiveEvent::UserTranscript(txt.to_owned()));
                                    }
                                }
                                "model" => {
                                    if let Some(txt) = v["text"].as_str() {
                                        on_event(LiveEvent::ModelTranscript(txt.to_owned()));
                                    }
                                }
                                "status" => {
                                    if let Some(st) = v["status"].as_str() {
                                        on_event(LiveEvent::Status(st.to_owned()));
                                    }
                                }
                                "active_key" => {
                                    if let Some(slot) = v["slot"].as_u64() {
                                        on_event(LiveEvent::ActiveKey(slot as usize));
                                    }
                                }
                                "tool_call" => {
                                    let call_id = v["id"].as_str().unwrap_or("").to_owned();
                                    let name =
                                        v["name"].as_str().unwrap_or("ghost_execute").to_owned();
                                    let args = v["args"].clone();
                                    let run_tool_c = run_tool.clone();
                                    let stdin_c = stdin_rd.clone();
                                    if let Some(rt) = &rt {
                                        // Non-blocking concurrent dispatch so stdout events & parallel tool calls never stall.
                                        rt.spawn(async move {
                                            let (output, is_error) = run_tool_c(name, args).await;
                                            write_stdin_json(
                                                &stdin_c,
                                                &serde_json::json!({
                                                    "op": "tool_result",
                                                    "id": call_id,
                                                    "output": output,
                                                    "is_error": is_error,
                                                }),
                                            );
                                        });
                                    } else {
                                        write_stdin_json(
                                            &stdin_rd,
                                            &serde_json::json!({
                                                "op": "tool_result",
                                                "id": call_id,
                                                "output": "Internal runtime unavailable",
                                                "is_error": true,
                                            }),
                                        );
                                    }
                                }
                                "error" => {
                                    saw_error = true;
                                    if let Some(e) = v["error"].as_str() {
                                        on_event(LiveEvent::Error(e.to_owned()));
                                    }
                                }
                                "stopped" => break,
                                _ => {}
                            }
                        }
                    }
                }
                active_rd.store(false, Ordering::SeqCst);
                // Only the newest session says the voice is off: an old one ending late must not.
                if SESSION.load(Ordering::SeqCst) == my_turn {
                    VOICE_ON.store(false, Ordering::SeqCst);
                }
                if let Some(mut c) = child_rd.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    let _ = c.wait();
                }
                if !saw_ready && !saw_error {
                    let detail = last_err_line
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    if !detail.is_empty() {
                        on_event(LiveEvent::Error(detail));
                    }
                }
                on_event(LiveEvent::Stopped);
            })
            .ok();

        Self {
            active,
            share_generation,
            stdin: stdin_arc,
            child: child_arc,
            #[cfg(windows)]
            _job: job,
        }
    }

    pub fn send_text(&self, text: String) {
        write_stdin_json(
            &self.stdin,
            &serde_json::json!({ "op": "text", "text": text }),
        );
    }

    pub fn stdin_sender(&self) -> Arc<Mutex<Option<ChildStdin>>> {
        self.stdin.clone()
    }

    pub fn switch_key(&self, slot: usize) {
        if let Some(stdin) = self.stdin.lock().unwrap().as_mut() {
            let line = serde_json::json!({ "op": "switch_key", "slot": slot }).to_string();
            let _ = writeln!(stdin, "{line}");
            let _ = stdin.flush();
        }
    }

    pub fn set_muted(&self, muted: bool) {
        if let Some(stdin) = self.stdin.lock().unwrap().as_mut() {
            let line = serde_json::json!({ "op": "mute", "muted": muted }).to_string();
            let _ = writeln!(stdin, "{line}");
            let _ = stdin.flush();
        }
    }

    pub fn screen_controller(&self) -> ScreenController {
        ScreenController {
            active: self.active.clone(),
            share_generation: self.share_generation.clone(),
            stdin: self.stdin.clone(),
        }
    }

    pub fn is_screen_sharing(&self) -> bool {
        self.active.load(Ordering::SeqCst) && self.share_generation.load(Ordering::SeqCst) % 2 == 1
    }

    pub fn set_screen_share(&self, enabled: bool) {
        self.screen_controller().set_enabled(enabled);
    }

    pub fn stop(&self) {
        self.active.store(false, Ordering::SeqCst);
        VOICE_ON.store(false, Ordering::SeqCst);
        if let Some(mut stdin) = self.stdin.lock().unwrap().take() {
            let _ = writeln!(stdin, "{{\"op\":\"stop\"}}");
            let _ = stdin.flush();
        }
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }
}

/// The session that is open now. Work started in an earlier one reports here, so
/// switching the microphone off and on does not cut it off.
static CURRENT: Mutex<Option<Arc<Mutex<Option<ChildStdin>>>>> = Mutex::new(None);

pub fn set_current(stdin: Arc<Mutex<Option<ChildStdin>>>) {
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = Some(stdin);
}

/// Silent context for the open session, if there is one. True when a session got it.
pub fn push_current(text: &str) -> bool {
    if !voice_on() {
        return false;
    }
    let now = CURRENT.lock().unwrap_or_else(|e| e.into_inner()).clone();
    match now {
        Some(stdin) if !text.trim().is_empty() => {
            notify_stdin_context_update(&stdin, text);
            true
        }
        _ => false,
    }
}

/// The result of a tool Gemini no longer waited for. Unlike a notice it is spoken about: the
/// user asked for it and is still waiting.
pub fn push_late_result(text: &str) {
    let now = CURRENT.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(stdin) = now {
        write_stdin_json(
            &stdin,
            &serde_json::json!({ "op": "late_result", "text": text }),
        );
    }
}

/// Heavy tool calls since the user last said something.
static HEAVY_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Mouse, keyboard and window actions since the user last said something.
static SCREEN_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn new_user_turn() {
    HEAVY_CALLS.store(0, Ordering::SeqCst);
    SCREEN_CALLS.store(0, Ordering::SeqCst);
}

pub fn screen_call() -> usize {
    SCREEN_CALLS.fetch_add(1, Ordering::SeqCst) + 1
}

pub fn heavy_call() -> usize {
    HEAVY_CALLS.fetch_add(1, Ordering::SeqCst) + 1
}

pub fn notify_stdin_context_update(stdin: &Arc<Mutex<Option<ChildStdin>>>, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    write_stdin_json(
        stdin,
        &serde_json::json!({ "op": "context_update", "text": text }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires Windows desktop capture and the bundled Python runtime"]
    fn screen_frames_resume_after_rapid_toggles() {
        let probe = r#"
import json, sys
enabled = False
for line in sys.stdin:
    cmd = json.loads(line)
    if cmd["op"] == "screen_share":
        enabled = cmd["enabled"]
        print("on" if enabled else "off", flush=True)
    elif cmd["op"] == "video_frame":
        assert enabled and cmd["w"] > 0 and cmd["h"] > 0
        assert len(cmd["rgb_b64"]) == 4 * ((cmd["w"] * cmd["h"] * 3 + 2) // 3)
        print("frame", flush=True)
"#;
        let mut child = scopeguard::guard(
            Command::new(resolve_python().expect("Python for capture probe"))
                .args(["-c", probe])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
            |mut child| {
                let _ = child.kill();
                let _ = child.wait();
            },
        );
        let controller = ScreenController {
            active: Arc::new(AtomicBool::new(true)),
            share_generation: Arc::new(AtomicU64::new(0)),
            stdin: Arc::new(Mutex::new(child.stdin.take())),
        };
        let output = child.stdout.take().unwrap();
        let (send, recv) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        let next = || {
            recv.recv_timeout(std::time::Duration::from_secs(8))
                .unwrap()
        };
        controller.set_enabled(true);
        assert_eq!(next(), "on");
        assert_eq!(next(), "frame");
        for _ in 0..5 {
            controller.set_enabled(false);
            controller.set_enabled(true);
            assert_eq!(next(), "off");
            assert_eq!(next(), "on");
        }
        assert_eq!(next(), "frame");
        controller.set_enabled(false);
        assert_eq!(next(), "off");
    }

    #[test]
    fn live_direct_tools_cover_automation_browser_shell_and_memory() {
        for req in [
            "run_shell",
            "write_file",
            "read_file",
            "desktop",
            "focus_window",
            "app_launch",
            "ghosttab",
            "web_search",
            "schedule_task",
            "pty_terminal",
            "remember",
            "recall",
        ] {
            assert!(
                LIVE_DIRECT_TOOLS.contains(&req),
                "LIVE_DIRECT_TOOLS missing {req}"
            );
        }
    }

    #[test]
    fn model_roster_lists_ready_local_provider_and_routes() {
        let dir = std::env::temp_dir().join(format!("ghost-roster-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let gw_json = serde_json::json!({
            "active": "ollama",
            "model": "qwen2.5:7b",
            "providers": [
                {
                    "id": "ollama",
                    "label": "Ollama",
                    "kind": "openai",
                    "base_url": "http://127.0.0.1:11434/v1",
                    "model": "qwen2.5:7b",
                    "models": ["qwen2.5:7b", "qwen2.5-coder:14b"],
                    "needs_key": false
                }
            ],
            "routes": [
                { "kind": "software", "provider": "ollama", "model": "qwen2.5-coder:14b" }
            ]
        });
        std::fs::write(
            dir.join("gateway.json"),
            serde_json::to_string_pretty(&gw_json).unwrap(),
        )
        .unwrap();
        let roster = build_model_roster(&dir);
        assert!(roster.contains("ollama (local/offline"), "{roster}");
        assert!(roster.contains("qwen2.5-coder:14b"), "{roster}");
        assert!(
            roster.contains("software->ollama:qwen2.5-coder:14b"),
            "{roster}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
