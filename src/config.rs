//! Ghost settings, kept as JSON in settings.json in Ghost's own folder: %APPDATA%\Ghost, or
//! `data` beside ghost.exe in a portable copy.
//! Only settings that some code actually reads belong here; keys of older
//! versions that are still in a settings.json file are ignored and dropped on save.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    // ── Hotkeys ───────────────────────────────────────────────────────────────
    /// Virtual-key code for the talk hotkey (default: VK_SPACE = 0x20).
    pub hotkey_code: u32,
    /// Modifier flags: MOD_CONTROL (0x0002) | MOD_ALT (0x0001) = 3
    pub hotkey_mods: u32,
    pub hotkey_label: String,

    /// Dictation hotkey (-1 = unset)
    pub dictate_hotkey_code: i32,
    pub dictate_hotkey_mods: u32,
    pub dictate_hotkey_label: String,

    /// Show / hide the floating window (default Ctrl+Shift+Space).
    pub overlay_hotkey_code: u32,
    pub overlay_hotkey_mods: u32,
    pub overlay_hotkey_label: String,

    // ── Appearance ────────────────────────────────────────────────────────────
    pub corner: String, // "top-left" | "top-right" | "bottom-left" | "bottom-right"
    pub box_w: u32,
    pub box_h: u32,
    pub auto_minimize: bool,
    pub tiny_fold: bool,
    /// "dark" (night) | "light" (day, cream white) | "system"
    pub theme: String,
    /// Accent colour as #RRGGBB.
    pub accent: String,
    /// Comfort choices of the main window / floating window (text size, spacing…), as a JSON object.
    pub ui_prefs: String,
    pub overlay_prefs: String,

    // ── Behaviour ─────────────────────────────────────────────────────────────
    pub talk_mode: String, // "hold" | "toggle"
    /// Answer style: normal | concise | explanatory | formal | hinglish
    pub answer_style: String,
    /// Voice brain: "auto" (Gemini when a key is saved) | "classic"
    pub voice_brain: String,
    /// Gemini model for voice, e.g. gemini-flash-latest
    pub voice_model: String,
    /// Gemini Live voice name: Aoede | Charon | Fenrir | Kore | Puck
    pub voice_name: String,
    pub paused: bool,

    // ── AI / Model ────────────────────────────────────────────────────────────
    /// The Claude used when the model gateway names none: "haiku" | "sonnet" | "opus" | a model id.
    pub model: String,
    /// The same for long agent work.
    pub agent_model: String,
    pub routing: String, // "cheapest" | "balanced" | "capable"

    // ── Speech ────────────────────────────────────────────────────────────────
    /// Language hint for speech to text: "auto" or a language name or code.
    #[serde(alias = "whisper_language")]
    pub speech_language: String,
    pub microphone: String, // "automatic" | device-id

    // ── Voice output ──────────────────────────────────────────────────────────
    pub speak: bool,     // read answers aloud, in the Gemini voice `voice_name`
    pub voice_rate: u32, // words per minute; also sets the pace of the Gemini voice

    // ── Desktop control ───────────────────────────────────────────────────────
    /// While Ghost works the mouse and keyboard, the user's own are held back (Esc twice
    /// takes control). Off: the user's input always goes through.
    pub lock_input: bool,

    // ── Privacy ───────────────────────────────────────────────────────────────
    pub save_chats: bool,

    // ── UI language ───────────────────────────────────────────────────────────
    pub ui_language: String,

    // ── Agent runtime ─────────────────────────────────────────────────────────
    /// "auto" | "quick" | "research" | "team" | "vote" | a user workflow name
    pub workflow: String,
    pub agent_max_tool_rounds: u32,
    #[serde(default)]
    pub daily_token_budget: u64,
    /// Optional custom path for Ghost's dedicated portable memory vault
    /// (keeps long-term/episodic/RL memory separate from app state so it can
    /// be copied across installs or OS formats). Empty = default portable vault.
    #[serde(default)]
    pub memory_dir: String,
    /// Tools granted directly to the live voice model (Gemini Live).
    #[serde(default = "default_quick_tools")]
    pub quick_tools: Vec<String>,
    /// Full administrative rights mode: bypass internal permission/sandbox prompts and run elevated.
    #[serde(default = "default_true")]
    pub admin_mode: bool,
}

fn default_true() -> bool {
    true
}

/// Tools that were replaced by `desktop` (see agent::tools::REPLACED_BY_DESKTOP).
const RETIRED_INPUT_TOOLS: &[&str] = &[
    "computer",
    "move_mouse",
    "mouse_click",
    "mouse_drag",
    "mouse_wheel",
    "mouse_move_smooth",
    "mouse_move_bezier",
    "drag_smooth",
    "scroll_precise",
    "desktop_snapshot",
    "desktop_find",
    "desktop_action",
    "desktop_wait",
    "agent_desktop",
    "winapp_driver",
    "type_fast",
    "type_chars",
    "send_keys",
    "key_down",
    "key_up",
    "hotkey_press",
];

pub fn default_quick_tools() -> Vec<String> {
    vec![
        "ghosttab".into(),
        "open".into(),
        "system_volume".into(),
        "list_tasks".into(),
        "cancel_task".into(),
        "system_monitor".into(),
        "list_windows".into(),
        "desktop".into(),
        "clipboard".into(),
        "remember".into(),
        "recall".into(),
    ]
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey_code: 0x20, // VK_SPACE
            hotkey_mods: 3,    // MOD_CONTROL | MOD_ALT
            hotkey_label: "Ctrl+Alt+Space".into(),

            dictate_hotkey_code: -1,
            dictate_hotkey_mods: 0,
            dictate_hotkey_label: "".into(),

            overlay_hotkey_code: 0x20, // VK_SPACE
            overlay_hotkey_mods: 6,    // MOD_CONTROL | MOD_SHIFT
            overlay_hotkey_label: "Ctrl+Shift+Space".into(),

            theme: "dark".into(),
            accent: "#7C6EFF".into(),
            ui_prefs: "{}".into(),
            overlay_prefs: "{}".into(),
            corner: "top-left".into(),
            box_w: 500,
            box_h: 420,
            auto_minimize: true,
            tiny_fold: false,

            talk_mode: "hold".into(),
            answer_style: "normal".into(),
            voice_brain: "auto".into(),
            voice_model: "gemini-flash-latest".into(),
            voice_name: "Aoede".into(),
            paused: false,

            model: "haiku".into(),
            agent_model: "sonnet".into(),
            routing: "balanced".into(),

            speech_language: "auto".into(),
            microphone: "automatic".into(),

            speak: true,
            voice_rate: 196,
            lock_input: true,

            save_chats: true,

            ui_language: "auto".into(),

            workflow: "auto".into(),
            agent_max_tool_rounds: 12,
            daily_token_budget: 0,
            memory_dir: String::new(),
            quick_tools: default_quick_tools(),
            admin_mode: true,
        }
    }
}

/// The folder of Ghost's source that this ghost.exe was built in (target\debug is inside it);
/// None for a copy that was put somewhere else.
pub fn source_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .skip(1)
        .find(|d| d.join("Cargo.toml").is_file() && d.join("ghost.py").is_file())
        .map(std::path::Path::to_path_buf)
}

/// A developer's clone of another project, in the `cope` folder beside Ghost's source.
pub fn clone_beside_source(name: &str) -> Option<PathBuf> {
    Some(source_dir()?.parent()?.join("cope").join(name))
}

/// Ghost's own folder: the one GHOST_DIR names, else `data` beside ghost.exe when there is one
/// (a portable copy, which carries its settings with it), else the user's Ghost folder in
/// %APPDATA%. The second value says whether memory belongs in it too.
fn own_dir(
    named: Option<String>,
    exe: Option<PathBuf>,
    roaming: Option<PathBuf>,
) -> (PathBuf, bool) {
    if let Some(named) = named.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()) {
        return (PathBuf::from(named), true);
    }
    if let Some(data) = exe
        .and_then(|e| e.parent().map(|d| d.join("data")))
        .filter(|d| d.is_dir())
    {
        return (data, true);
    }
    (
        roaming.unwrap_or_else(|| PathBuf::from(".")).join("Ghost"),
        false,
    )
}

impl Config {
    fn home() -> (PathBuf, bool) {
        own_dir(
            std::env::var("GHOST_DIR").ok(),
            std::env::current_exe().ok(),
            dirs::config_dir(),
        )
    }

    /// settings.json in Ghost's own folder.
    pub fn path() -> PathBuf {
        Self::dir().join("settings.json")
    }

    /// Ghost's own folder (see `own_dir`).
    pub fn dir() -> PathBuf {
        Self::home().0
    }

    /// Dedicated portable memory vault directory, kept separate from Ghost's
    /// app/WebView2 directory so users can back up or copy-paste their entire
    /// cognitive memory + RL policy across formats or machines.
    pub fn memory_vault_dir(&self) -> PathBuf {
        if let Ok(dir) = std::env::var("GHOST_MEMORY_DIR") {
            let trimmed = dir.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        if !self.memory_dir.trim().is_empty() {
            return PathBuf::from(self.memory_dir.trim());
        }
        let (dir, with_memory) = Self::home();
        if with_memory {
            return dir.join("memory_vault");
        }
        dirs::document_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(Self::dir)
            .join("GhostMemory")
    }

    /// Ensure the portable memory vault exists and one-time migrate any legacy
    /// `%APPDATA%\Ghost\agent.db` (and persona files) into it cleanly.
    pub fn migrate_legacy_memory(&self) -> PathBuf {
        let vault = self.memory_vault_dir();
        let _ = std::fs::create_dir_all(&vault);
        let dst = vault.join("ghost_memory.db");
        let app_dir = Self::dir();
        let legacy = app_dir.join("agent.db");
        if !dst.exists() && legacy.exists() {
            if let Ok(conn) = rusqlite::Connection::open(&legacy) {
                let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
            }
            let tmp = vault.join("ghost_memory.db.migrating");
            if std::fs::copy(&legacy, &tmp).is_ok() {
                if std::fs::rename(&tmp, &dst).is_err() {
                    let _ = std::fs::copy(&legacy, &dst);
                    let _ = std::fs::remove_file(&tmp);
                }
            }
        }
        for fname in ["SOUL.md", "USER.md", "VOICE.md"] {
            let src_f = app_dir.join(fname);
            let dst_f = vault.join(fname);
            if !dst_f.exists() && src_f.exists() {
                let _ = std::fs::copy(&src_f, &dst_f);
            }
        }
        dst
    }

    /// Active portable memory database path for the current config (migrating on first access).
    pub fn active_db_path() -> PathBuf {
        Self::load().unwrap_or_default().migrate_legacy_memory()
    }

    /// Active portable memory vault directory for the current config.
    pub fn active_vault_dir() -> PathBuf {
        Self::load().unwrap_or_default().memory_vault_dir()
    }

    pub fn load() -> Result<Self> {
        Self::load_from(&Self::path())
    }

    fn load_from(path: &Path) -> Result<Self> {
        let path = path.to_path_buf();
        if !path.exists() {
            return Ok(Self::default());
        }
        // Files written by PowerShell start with a BOM, which serde_json rejects.
        let parse = |text: &str| serde_json::from_str::<Self>(text.trim_start_matches('\u{feff}'));
        let read = || -> Result<String> {
            // save() replaces the file by a rename; a read at that instant can be refused.
            let mut last = None;
            for _ in 0..5 {
                match std::fs::read_to_string(&path) {
                    Ok(t) => return Ok(t),
                    Err(e) => last = Some(e),
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(last.unwrap()).with_context(|| format!("reading {}", path.display()))
        };
        let mut text = read()?;
        if parse(&text).is_err() {
            // Maybe caught mid-write by an older Ghost or another program: look once more.
            std::thread::sleep(std::time::Duration::from_millis(100));
            text = read()?;
        }
        let mut cfg: Self = match parse(&text) {
            Ok(c) => c,
            Err(e) => {
                // Keep the damaged file: the next save() would otherwise replace every
                // setting the user had with the defaults, with no way back.
                // Named by its content, so loading it again and again keeps one copy.
                let digest = {
                    use sha2::Digest;
                    let h = sha2::Sha256::digest(text.as_bytes());
                    h.iter()
                        .take(6)
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>()
                };
                let keep = path.with_extension(format!("json.bad-{digest}"));
                let kept = keep.exists() || std::fs::copy(&path, &keep).is_ok();
                tracing::warn!(
                    "{} is not valid settings JSON ({e}); using defaults{}",
                    path.display(),
                    if kept {
                        format!(". The damaged file is kept as {}", keep.display())
                    } else {
                        String::new()
                    }
                );
                Self::default()
            }
        };

        // Migrate: if routing is unrecognised, derive from model
        if !["cheapest", "balanced", "capable"].contains(&cfg.routing.as_str()) {
            cfg.routing = if cfg.model != "haiku" {
                "capable".into()
            } else {
                "balanced".into()
            };
        }
        Ok(cfg)
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&Self::path())
    }

    fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        // Write a unique staging file and rename it over the old one, so a crash or a
        // reader at the same moment never sees half a settings file.
        let tmp = path.with_extension(format!("json.{}.tmp", uuid::Uuid::new_v4().simple()));
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp)
                .with_context(|| format!("writing {}", tmp.display()))?;
            f.write_all(json.as_bytes())?;
            f.sync_all()?;
        }
        let mut result = std::fs::rename(&tmp, &path);
        for _ in 0..5 {
            // A reader holding the file open can refuse the replace for a moment.
            if result.is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            result = std::fs::rename(&tmp, &path);
        }
        if let Err(e) = result {
            let _ = std::fs::remove_file(&tmp);
            return Err(e).with_context(|| format!("saving {}", path.display()));
        }
        Ok(())
    }

    /// String settings the UI may change; values are validated here.
    pub fn set_str(&mut self, key: &str, val: &str) -> bool {
        match key {
            "theme" if ["dark", "light", "system"].contains(&val) => self.theme = val.into(),
            "accent"
                if val.len() == 7
                    && val.starts_with('#')
                    && val[1..].chars().all(|c| c.is_ascii_hexdigit()) =>
            {
                self.accent = val.to_ascii_uppercase()
            }
            "corner" if ["top-left", "top-right", "bottom-left", "bottom-right"].contains(&val) => {
                self.corner = val.into()
            }
            "talk_mode" if ["hold", "toggle"].contains(&val) => self.talk_mode = val.into(),
            "microphone"
                if !val.trim().is_empty() && val.len() <= 300 && !val.contains(['\n', '\r']) =>
            {
                self.microphone = val.trim().into()
            }
            "voice_brain" if ["auto", "classic"].contains(&val) => self.voice_brain = val.into(),
            "voice_name" if crate::speech::VOICES.contains(&val) => self.voice_name = val.into(),
            "voice_model"
                if !val.trim().is_empty()
                    && val.len() <= 80
                    && val
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "-._/".contains(c)) =>
            {
                self.voice_model = val.trim().into()
            }
            "answer_style"
                if crate::agent::commands::STYLES
                    .iter()
                    .any(|(n, _)| *n == val) =>
            {
                self.answer_style = val.into()
            }
            "ui_prefs" | "overlay_prefs"
                if val.len() <= 2000
                    && serde_json::from_str::<serde_json::Value>(val)
                        .map(|v| v.is_object())
                        .unwrap_or(false) =>
            {
                if key == "ui_prefs" {
                    self.ui_prefs = val.into()
                } else {
                    self.overlay_prefs = val.into()
                }
            }
            "memory_dir" if val.len() <= 400 && !val.chars().any(char::is_control) => {
                self.memory_dir = val.trim().into();
            }
            _ => {
                tracing::warn!("rejected setting {key}={val:?}");
                return false;
            }
        }
        true
    }

    pub fn set_bool(&mut self, key: &str, val: bool) {
        match key {
            "paused" => self.paused = val,
            "speak" => self.speak = val,
            "lock_input" => self.lock_input = val,
            "save_chats" => self.save_chats = val,
            "auto_minimize" => self.auto_minimize = val,
            "tiny_fold" => self.tiny_fold = val,
            _ => tracing::warn!("unknown bool key: {key}"),
        }
    }

    pub fn set_quick_tools(&mut self, list: Vec<String>) {
        let mut clean = Vec::new();
        for item in list {
            let s = item.trim().to_ascii_lowercase();
            if !s.is_empty()
                && s.len() <= 64
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                && !clean.contains(&s)
            {
                clean.push(s);
                if clean.len() >= 200 {
                    break;
                }
            }
        }
        self.quick_tools = clean;
    }

    pub fn is_quick_tool_allowed(&self, tool_name: &str) -> bool {
        let t = tool_name.trim().to_ascii_lowercase();
        if t.is_empty() {
            return false;
        }
        if self.quick_tools.iter().any(|x| x == &t) {
            return true;
        }
        // The old mouse and key tools became one, `desktop`: a pick of any of them is a pick of it.
        if t == "desktop"
            && self
                .quick_tools
                .iter()
                .any(|x| RETIRED_INPUT_TOOLS.contains(&x.as_str()))
        {
            return true;
        }
        if t.starts_with("browser_") && self.quick_tools.iter().any(|x| x == "ghosttab") {
            return true;
        }
        if t == "clipboard_get" && self.quick_tools.iter().any(|x| x == "clipboard") {
            return true;
        }
        if t == "ghost_memory_save" && self.quick_tools.iter().any(|x| x == "remember") {
            return true;
        }
        if t == "ghost_memory_recall" && self.quick_tools.iter().any(|x| x == "recall") {
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_settings_are_kept_and_saves_are_whole() {
        let root =
            std::env::temp_dir().join(format!("ghost-settings-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.json");

        let mut c = Config::default();
        c.theme = "light".into();
        c.save_to(&path).unwrap();
        assert_eq!(Config::load_from(&path).unwrap().theme, "light");
        let leftovers = std::fs::read_dir(&root)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp")
            })
            .count();
        assert_eq!(leftovers, 0, "no staging file is left behind");

        // Half a file (a crash mid-write): defaults are used, but the file is kept, once.
        std::fs::write(&path, "{\"theme\": \"li").unwrap();
        assert_eq!(
            Config::load_from(&path).unwrap().theme,
            Config::default().theme
        );
        Config::load_from(&path).unwrap();
        let kept: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("settings.json.bad-"))
            .collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(
            std::fs::read_to_string(root.join(&kept[0])).unwrap(),
            "{\"theme\": \"li"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_data_folder_beside_ghost_makes_it_portable() {
        let root = std::env::temp_dir().join(format!("ghost-portable-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let exe = Some(root.join("ghost.exe"));
        let roaming = Some(PathBuf::from(r"C:\roaming"));
        let usual = (PathBuf::from(r"C:\roaming\Ghost"), false);
        assert_eq!(own_dir(None, exe.clone(), roaming.clone()), usual);
        assert_eq!(
            own_dir(Some(" ".into()), exe.clone(), roaming.clone()),
            usual,
            "an empty GHOST_DIR names nothing"
        );
        std::fs::create_dir_all(root.join("data")).unwrap();
        assert_eq!(
            own_dir(None, exe.clone(), roaming.clone()),
            (root.join("data"), true)
        );
        assert_eq!(
            own_dir(Some(r"D:\g".into()), exe, roaming),
            (PathBuf::from(r"D:\g"), true)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn quick_tools_access_controls_starting_tools() {
        let mut cfg = Config::default();
        assert!(cfg.is_quick_tool_allowed("ghosttab"));
        assert!(cfg.is_quick_tool_allowed("browser_navigate"));
        assert!(!cfg.is_quick_tool_allowed("run_shell"));

        cfg.set_quick_tools(vec!["open".into(), "RUN_SHELL".into(), "open".into()]);
        assert_eq!(
            cfg.quick_tools,
            vec!["open".to_owned(), "run_shell".to_owned()]
        );
        assert!(!cfg.is_quick_tool_allowed("browser_navigate"));
        assert!(cfg.is_quick_tool_allowed("run_shell"));
        assert!(!cfg.is_quick_tool_allowed("desktop"));
        // Saved before the mouse and key tools became `desktop`: still allowed to work apps.
        cfg.set_quick_tools(vec!["send_keys".into(), "mouse_click".into()]);
        assert!(cfg.is_quick_tool_allowed("desktop"));
        assert!(Config::default().is_quick_tool_allowed("desktop"));
    }
}
