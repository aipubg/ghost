//! Features modelled on other agents, written for Ghost:
//!   * Soul & profile: SOUL.md (how Ghost talks and behaves) and USER.md (about you),
//!     both in %APPDATA%\Ghost and added to every system prompt.
//!   * File checkpoints: before Ghost changes a file it keeps a copy, so any change
//!     can be undone (`undo_file_change`), even creating a new file.
//!   * Conversation search over past turns (`search_conversations`).
//!   * Doctor: one report on everything Ghost needs (`ghost.exe --doctor`, Health page).

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::db::Db;

const MAX_PERSONA: usize = 6_000;

fn fmt_ts(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

// ── Soul & profile ───────────────────────────────────────────────────────────

pub fn soul_path(dir: &Path) -> PathBuf {
    if dir == crate::config::Config::dir() {
        let vault = crate::config::Config::active_vault_dir().join("SOUL.md");
        if vault.exists() || !dir.join("SOUL.md").exists() {
            return vault;
        }
    }
    dir.join("SOUL.md")
}
pub fn user_path(dir: &Path) -> PathBuf {
    if dir == crate::config::Config::dir() {
        let vault = crate::config::Config::active_vault_dir().join("USER.md");
        if vault.exists() || !dir.join("USER.md").exists() {
            return vault;
        }
    }
    dir.join("USER.md")
}

fn read_capped(p: &Path) -> String {
    let t = std::fs::read_to_string(p).unwrap_or_default();
    let t = t.trim_start_matches('\u{feff}').trim();
    t.chars().take(MAX_PERSONA).collect()
}

/// Extra system-prompt text from SOUL.md and USER.md (empty when neither exists).
pub fn prompt_block(dir: &Path) -> String {
    let soul = read_capped(&soul_path(dir));
    let user = read_capped(&user_path(dir));
    let mut out = String::new();
    if !soul.is_empty() {
        out.push_str("\n\n## Your personality (from the user's SOUL.md; follow it unless it conflicts with safety)\n");
        out.push_str(&soul);
    }
    if !user.is_empty() {
        out.push_str("\n\n## About the user (from USER.md)\n");
        out.push_str(&user);
    }
    out
}

pub fn persona_json(dir: &Path) -> Value {
    json!({ "soul": read_capped(&soul_path(dir)), "user": read_capped(&user_path(dir)), "max": MAX_PERSONA })
}

pub fn save_persona(dir: &Path, soul: &str, user: &str) -> Result<()> {
    for (p, text) in [(soul_path(dir), soul), (user_path(dir), user)] {
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text: String = text.trim().chars().take(MAX_PERSONA).collect();
        if text.is_empty() {
            if p.exists() {
                std::fs::remove_file(&p)?;
            }
        } else {
            std::fs::write(&p, text + "\n")?;
        }
    }
    Ok(())
}

// ── File checkpoints ─────────────────────────────────────────────────────────

const KEEP_CHANGES: usize = 300;
const MAX_BACKUP_BYTES: u64 = 25 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Change {
    pub id: u64,
    pub ts: i64,
    pub path: String,
    /// Copy of the file before the change; None when the file did not exist yet.
    pub backup: Option<String>,
    pub tool: String,
    #[serde(default)]
    pub undone: bool,
}

fn cp_dir(dir: &Path) -> PathBuf {
    dir.join("checkpoints")
}
fn index_path(dir: &Path) -> PathBuf {
    cp_dir(dir).join("index.json")
}

pub fn changes(dir: &Path) -> Vec<Change> {
    std::fs::read_to_string(index_path(dir))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_changes(dir: &Path, list: &[Change]) -> Result<()> {
    std::fs::create_dir_all(cp_dir(dir))?;
    let tmp = index_path(dir).with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(list)?)?;
    std::fs::rename(&tmp, index_path(dir))?;
    Ok(())
}

/// Record a file's state before `tool` changes it. Never fails the edit itself.
pub fn checkpoint(dir: &Path, path: &Path, tool: &str) {
    if let Err(e) = try_checkpoint(dir, path, tool) {
        tracing::warn!("checkpoint for {}: {e:#}", path.display());
    }
}

fn try_checkpoint(dir: &Path, path: &Path, tool: &str) -> Result<()> {
    let mut list = changes(dir);
    let id = list.iter().map(|c| c.id).max().unwrap_or(0) + 1;
    let ts = super::text::unix_ms();
    let backup = if path.is_file() {
        if std::fs::metadata(path)?.len() > MAX_BACKUP_BYTES {
            return Ok(()); // too big to keep a copy of
        }
        let name = format!(
            "{id}-{}",
            path.file_name().and_then(|n| n.to_str()).unwrap_or("file")
        );
        std::fs::create_dir_all(cp_dir(dir))?;
        std::fs::copy(path, cp_dir(dir).join(&name))?;
        Some(name)
    } else if path.exists() {
        return Ok(()); // a folder: nothing to keep
    } else {
        None
    };
    list.push(Change {
        id,
        ts,
        path: path.display().to_string(),
        backup,
        tool: tool.to_owned(),
        undone: false,
    });
    // Keep the newest entries; delete copies that fall off.
    if list.len() > KEEP_CHANGES {
        let drop = list.len() - KEEP_CHANGES;
        for old in list.drain(..drop) {
            if let Some(b) = old.backup {
                let _ = std::fs::remove_file(cp_dir(dir).join(b));
            }
        }
    }
    save_changes(dir, &list)
}

/// Undo a change: by id, else the newest not-undone change of `path`.
/// A file the change created goes to the Recycle Bin; otherwise the copy is put back
/// (the current version is checkpointed first, so an undo can itself be undone).
pub fn undo(dir: &Path, id: Option<u64>, path: Option<&str>) -> Result<String> {
    let list = changes(dir);
    let target = match (id, path) {
        (Some(id), _) => list
            .iter()
            .find(|c| c.id == id)
            .cloned()
            .with_context(|| format!("no change #{id}"))?,
        (None, Some(p)) => {
            let want = super::files::absolute(p)?
                .display()
                .to_string()
                .to_lowercase();
            list.iter()
                .rev()
                .find(|c| !c.undone && c.path.to_lowercase() == want)
                .cloned()
                .with_context(|| format!("no recorded change to {p}"))?
        }
        (None, None) => list
            .iter()
            .rev()
            .find(|c| !c.undone)
            .cloned()
            .context("no file changes recorded yet")?,
    };
    if target.undone {
        bail!("change #{} was already undone", target.id);
    }
    let file = PathBuf::from(&target.path);
    let msg = match &target.backup {
        Some(b) => {
            let copy = cp_dir(dir).join(b);
            if !copy.is_file() {
                bail!("the saved copy for change #{} is gone", target.id);
            }
            checkpoint(dir, &file, "undo");
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(&copy, &file)?;
            format!(
                "Restored {} to how it was before change #{}.",
                target.path, target.id
            )
        }
        None => {
            if file.exists() {
                super::files::recycle(&file)?;
                format!(
                    "{} did not exist before change #{}; moved it to the Recycle Bin.",
                    target.path, target.id
                )
            } else {
                format!("{} is already gone.", target.path)
            }
        }
    };
    let mut list = changes(dir);
    if let Some(c) = list.iter_mut().find(|c| c.id == target.id) {
        c.undone = true;
    }
    save_changes(dir, &list)?;
    Ok(msg)
}

pub fn changes_text(dir: &Path, path: Option<&str>, limit: usize) -> String {
    let want = path
        .and_then(|p| super::files::absolute(p).ok())
        .map(|p| p.display().to_string().to_lowercase());
    let list: Vec<Change> = changes(dir)
        .into_iter()
        .rev()
        .filter(|c| want.as_ref().map_or(true, |w| c.path.to_lowercase() == *w))
        .take(limit)
        .collect();
    if list.is_empty() {
        return "No file changes recorded.".into();
    }
    list.iter()
        .map(|c| {
            format!(
                "#{} {} {} by {}{}{}",
                c.id,
                fmt_ts(c.ts),
                c.path,
                c.tool,
                if c.backup.is_none() {
                    " (new file)"
                } else {
                    ""
                },
                if c.undone { " [undone]" } else { "" }
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// ── Conversation search ──────────────────────────────────────────────────────

/// Past turns whose request or answer contains every word of `query` (newest first).
pub fn search_conversations(db: &Db, query: &str, limit: usize) -> Result<String> {
    let words: Vec<String> = query
        .split_whitespace()
        .map(|w| w.to_lowercase())
        .filter(|w| w.len() > 1)
        .take(8)
        .collect();
    if words.is_empty() {
        bail!("give some words to search for");
    }
    let rows = db.with(|c| {
        let mut sql = String::from("SELECT ts, request, answer FROM turns WHERE 1=1");
        for i in 0..words.len() {
            sql.push_str(&format!(" AND (lower(request) LIKE ?{n} ESCAPE '\\' OR lower(answer) LIKE ?{n} ESCAPE '\\')", n = i + 1));
        }
        sql.push_str(&format!(" ORDER BY ts DESC LIMIT {}", limit.clamp(1, 30)));
        let mut st = c.prepare(&sql)?;
        let params: Vec<String> = words.iter().map(|w| format!("%{}%", w.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"))).collect();
        let rows = st.query_map(rusqlite::params_from_iter(params.iter()), |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    })?;
    if rows.is_empty() {
        return Ok(format!("No past conversation mentions “{query}”."));
    }
    let clip = |s: &str, n: usize| -> String {
        let t: String = s.chars().take(n).collect();
        if s.chars().count() > n {
            t + "…"
        } else {
            t
        }
    };
    Ok(rows
        .iter()
        .map(|(ts, q, a)| {
            format!(
                "[{}]\nUser: {}\nGhost: {}",
                fmt_ts(*ts),
                clip(q, 300),
                clip(a, 600)
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n"))
}

// ── Home dashboard ───────────────────────────────────────────────────────────

/// Real numbers for the Home page.
pub fn home_json(dir: &Path) -> Value {
    let day = 86_400_000i64;
    let now = super::text::unix_ms();
    let start_today = {
        use chrono::{Local, TimeZone};
        let d = Local::now().date_naive().and_hms_opt(0, 0, 0).unwrap();
        Local
            .from_local_datetime(&d)
            .single()
            .map(|t| t.timestamp_millis())
            .unwrap_or(now - now % day)
    };
    let db_path = if dir == crate::config::Config::dir() {
        crate::config::Config::active_db_path()
    } else {
        dir.join("agent.db")
    };
    let db = match Db::open(&db_path) {
        Ok(d) => d,
        Err(e) => return json!({ "error": format!("{e:#}") }),
    };
    let q = |sql: &str| -> i64 {
        db.with(|c| Ok(c.query_row(sql, [], |r| r.get::<_, i64>(0))?))
            .unwrap_or(0)
    };
    let qp = |sql: &str, p: i64| -> i64 {
        db.with(|c| Ok(c.query_row(sql, [p], |r| r.get::<_, i64>(0))?))
            .unwrap_or(0)
    };
    // Tokens per day for the last 14 days (oldest first).
    let mut tokens = Vec::new();
    for i in (0..14).rev() {
        let from = start_today - i * day;
        let n = db.with(|c| Ok(c.query_row("SELECT COALESCE(SUM(input_tokens + output_tokens), 0) FROM usage WHERE ts >= ?1 AND ts < ?2", [from, from + day], |r| r.get::<_, i64>(0))?)).unwrap_or(0);
        tokens.push(json!({ "day": fmt_ts(from).get(..10).unwrap_or("").to_owned(), "tokens": n }));
    }
    let recent: Vec<Value> = db.with(|c| {
        let mut st = c.prepare("SELECT ts, request, workflow FROM turns ORDER BY ts DESC LIMIT 5")?;
        let v = st.query_map([], |r| Ok(json!({ "ts": r.get::<_, i64>(0)?, "request": r.get::<_, String>(1)?, "workflow": r.get::<_, String>(2)? })))?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(v)
    }).unwrap_or_default();
    let tasks: Vec<Value> = db.with(|c| {
        let mut st = c.prepare("SELECT title, kind, status, next_run_at FROM tasks WHERE status NOT IN ('completed','cancelled','failed') ORDER BY updated_at DESC LIMIT 5")?;
        let v = st.query_map([], |r| Ok(json!({ "title": r.get::<_, String>(0)?, "kind": r.get::<_, String>(1)?, "status": r.get::<_, String>(2)?, "next": r.get::<_, Option<i64>>(3)? })))?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(v)
    }).unwrap_or_default();
    let skills = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|p| p.join("skills")))
        .and_then(|p| std::fs::read_dir(p).ok())
        .map(|d| d.count())
        .unwrap_or(0)
        + std::fs::read_dir(dir.join("skills"))
            .map(|d| d.count())
            .unwrap_or(0);
    let mcp_tools = super::mcp::running().map(|m| m.specs().len()).unwrap_or(0);
    json!({
        "turns_today": qp("SELECT COUNT(*) FROM turns WHERE ts >= ?1", start_today),
        "turns_total": q("SELECT COUNT(*) FROM turns"),
        "tasks_open": q("SELECT COUNT(*) FROM tasks WHERE status NOT IN ('completed','cancelled','failed')"),
        "tasks_running": q("SELECT COUNT(*) FROM tasks WHERE status = 'running'"),
        "memories": q("SELECT COUNT(*) FROM memories"),
        "memories_week": qp("SELECT COUNT(*) FROM memories WHERE ts >= ?1", now - 7 * day),
        "tokens_today": tokens.last().map(|t| t["tokens"].as_i64().unwrap_or(0)).unwrap_or(0),
        "tokens": tokens,
        "skills": skills,
        "artifacts": super::studio::list(dir).len(),
        "mcp_tools": mcp_tools,
        "recent": recent,
        "tasks": tasks,
    })
}

// ── Doctor ───────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Serialize)]
pub struct Check {
    pub area: &'static str,
    pub name: String,
    /// "ok" | "warn" | "fail"
    pub level: &'static str,
    pub detail: String,
    pub fix: String,
}

fn ck(
    area: &'static str,
    name: &str,
    level: &'static str,
    detail: impl Into<String>,
    fix: impl Into<String>,
) -> Check {
    Check {
        area,
        name: name.into(),
        level,
        detail: detail.into(),
        fix: fix.into(),
    }
}

fn on_path(cmd: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    for d in std::env::split_paths(&paths) {
        for ext in ["exe", "cmd", "bat"] {
            let f = d.join(format!("{cmd}.{ext}"));
            if f.is_file() {
                return Some(f);
            }
        }
    }
    None
}

/// Check everything Ghost depends on. Never changes anything.
pub async fn doctor(dir: &Path) -> Vec<Check> {
    let mut out = Vec::new();

    // Data folder and database
    let probe = dir.join(".doctor-probe");
    match std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&probe, b"ok")) {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            out.push(ck(
                "Data",
                "Data folder",
                "ok",
                dir.display().to_string(),
                "",
            ));
        }
        Err(e) => out.push(ck(
            "Data",
            "Data folder",
            "fail",
            format!("{} is not writable: {e}", dir.display()),
            "Check the folder's permissions or free disk space.",
        )),
    }
    let db_path = if dir == crate::config::Config::dir() {
        crate::config::Config::active_db_path()
    } else {
        dir.join("agent.db")
    };
    match Db::open(&db_path).and_then(|db| {
        db.with(|c| Ok(c.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))?))
    }) {
        Ok(r) if r == "ok" => out.push(ck(
            "Data",
            "Memory vault",
            "ok",
            db_path.display().to_string(),
            "",
        )),
        Ok(r) => out.push(ck(
            "Data",
            "Database",
            "fail",
            format!("agent.db check: {r}"),
            "Close Ghost and restore agent.db from a backup.",
        )),
        Err(e) => out.push(ck(
            "Data",
            "Database",
            "fail",
            format!("{e:#}"),
            "Close other Ghost windows; agent.db may be locked.",
        )),
    }
    let settings = dir.join("settings.json");
    match std::fs::read_to_string(&settings) {
        // Checked against the real settings layout: valid JSON with a wrong type in it
        // ("box_w": "500") is still ignored as a whole by Config::load.
        Ok(t) => match serde_json::from_str::<crate::config::Config>(t.trim_start_matches('\u{feff}')) {
            Ok(_) => out.push(ck("Data", "Settings", "ok", "settings.json is valid", "")),
            Err(e) => out.push(ck(
                "Data",
                "Settings",
                "fail",
                format!("settings.json can't be used, so every setting is at its default: {e}"),
                "Fix the line named, or delete the file to start from defaults (a copy of a damaged file is kept as settings.json.bad-…).",
            )),
        },
        Err(_) => out.push(ck(
            "Data",
            "Settings",
            "warn",
            "no settings.json yet (defaults in use)",
            "",
        )),
    }

    // Model
    match super::gateway::Gateway::load(dir) {
        Ok(gw) => {
            let status = super::gateway::status_json(&gw, dir);
            let providers = status["providers"].as_array().cloned().unwrap_or_default();
            let active = providers
                .iter()
                .find(|p| p["id"] == status["active"])
                .cloned()
                .or_else(|| {
                    providers
                        .iter()
                        .find(|p| {
                            p["has_key"].as_bool() == Some(true)
                                && p["needs_key"].as_bool() == Some(true)
                        })
                        .cloned()
                });
            match active {
                Some(p) if p["has_key"].as_bool() == Some(true) => {
                    out.push(ck(
                        "Model",
                        "Provider",
                        "ok",
                        format!(
                            "{} · {}",
                            p["label"].as_str().unwrap_or(""),
                            p["model"].as_str().unwrap_or("")
                        ),
                        "",
                    ));
                    let base = p["base_url"].as_str().unwrap_or("").to_owned();
                    let id = p["id"].as_str().unwrap_or("").to_owned();
                    let model = p["model"].as_str().unwrap_or("").to_owned();
                    // Its model list, asked with its key. The base URL alone answers 404 at
                    // services that work, so it said nothing about them.
                    let listed = tokio::time::timeout(
                        std::time::Duration::from_secs(10),
                        super::gateway::remote_models(dir, &id),
                    )
                    .await;
                    let bare = |m: &str| m.trim_start_matches("models/").to_ascii_lowercase();
                    let net_fix = "Check the internet connection, VPN or firewall.";
                    match listed {
                        Ok(Ok(ids)) if ids.is_empty() || model.is_empty() => out.push(ck(
                            "Model",
                            "Provider reachable",
                            "ok",
                            format!("{base} answered; its key is checked by the first real request"),
                            "",
                        )),
                        Ok(Ok(ids)) if ids.iter().any(|i| bare(i.as_str()) == bare(model.as_str())) => out.push(ck(
                            "Model",
                            "Provider reachable",
                            "ok",
                            format!("{base} offers {} models, {model} among them", ids.len()),
                            "",
                        )),
                        Ok(Ok(ids)) => out.push(ck(
                            "Model",
                            "Provider reachable",
                            "warn",
                            format!("{base} offers {} models, but not {model}", ids.len()),
                            "Pick one of its models on the Model gateway page: a model a service no longer offers fails every request.",
                        )),
                        Ok(Err(e)) => {
                            let why = format!("{e:#}");
                            if why.contains("answered 401") || why.contains("answered 403") {
                                out.push(ck("Model", "Provider reachable", "fail", why, "Its key was refused: replace it on the Model gateway page."));
                            } else if why.starts_with("cannot reach") {
                                out.push(ck("Model", "Provider reachable", "fail", why, net_fix));
                            } else {
                                // Some services have no model list; that says nothing about the rest.
                                out.push(ck(
                                    "Model",
                                    "Provider reachable",
                                    "warn",
                                    format!("{base} gave no model list ({why})"),
                                    "A real request shows whether it works: ask Ghost something.",
                                ));
                            }
                        }
                        Err(_) => out.push(ck("Model", "Provider reachable", "fail", format!("{base} did not answer within 10 s"), net_fix)),
                    }
                }
                Some(p) => out.push(ck(
                    "Model",
                    "Provider",
                    "fail",
                    format!("{} has no key", p["label"].as_str().unwrap_or("")),
                    "Add its key on the Model gateway page.",
                )),
                None => out.push(ck(
                    "Model",
                    "Provider",
                    "fail",
                    "no provider has a key",
                    "Add a key on the Model gateway page (a free Gemini or NVIDIA key is enough).",
                )),
            }
        }
        Err(e) => out.push(ck(
            "Model",
            "Gateway",
            "fail",
            format!("{e:#}"),
            "Fix or delete %APPDATA%\\Ghost\\gateway.json.",
        )),
    }

    // Voice: the live conversation, speech to text and spoken answers all use Gemini.
    let gemini = super::gateway::gemini_keys(dir).len();
    out.push(if gemini > 0 {
        ck(
            "Voice",
            "Speech",
            "ok",
            format!(
                "Google Gemini, {gemini} key{} (live voice, speech to text, spoken answers)",
                if gemini == 1 { "" } else { "s" }
            ),
            "",
        )
    } else {
        ck(
            "Voice",
            "Speech",
            "fail",
            "no Google Gemini key",
            "Add a Gemini key on the Models page; Ghost hears and speaks through it.",
        )
    });
    #[cfg(windows)]
    match tokio::task::spawn_blocking(crate::audio::default_mic_name).await {
        Ok(Ok(name)) => out.push(ck("Voice", "Microphone", "ok", name, "")),
        Ok(Err(e)) => out.push(ck(
            "Voice",
            "Microphone",
            "fail",
            format!("{e:#}"),
            "Connect a microphone and set it as the default input in Windows Sound settings.",
        )),
        Err(e) => out.push(ck("Voice", "Microphone", "warn", e.to_string(), "")),
    }

    // Tools and MCP
    let skills = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|p| p.join("skills")))
        .and_then(|p| std::fs::read_dir(p).ok())
        .map(|d| d.count())
        .unwrap_or(0);
    out.push(if skills > 0 {
        ck(
            "Abilities",
            "Bundled skills",
            "ok",
            format!("{skills} skills next to ghost.exe"),
            "",
        )
    } else {
        ck(
            "Abilities",
            "Bundled skills",
            "warn",
            "no skills folder next to ghost.exe",
            "Rebuild Ghost so build.rs copies the skills.",
        )
    });
    match on_path("node") {
        Some(p) => out.push(ck(
            "Abilities",
            "Node.js (npx MCP servers)",
            "ok",
            p.display().to_string(),
            "",
        )),
        None => out.push(ck(
            "Abilities",
            "Node.js (npx MCP servers)",
            "warn",
            "not found",
            "Install Node.js LTS to use npx-based MCP servers.",
        )),
    }
    match on_path("uvx") {
        Some(p) => out.push(ck(
            "Abilities",
            "uv (uvx MCP servers)",
            "ok",
            p.display().to_string(),
            "",
        )),
        None => out.push(ck(
            "Abilities",
            "uv (uvx MCP servers)",
            "warn",
            "not found",
            "Install uv (astral.sh/uv) to use uvx-based MCP servers.",
        )),
    }
    match super::mcp::McpFile::load(dir) {
        Ok(f) if f.servers.is_empty() => {
            out.push(ck("Abilities", "MCP servers", "ok", "none configured", ""))
        }
        Ok(f) => {
            let live = super::mcp::running().map(|m| m.status_json());
            for (name, cfg) in &f.servers {
                if cfg.disabled {
                    out.push(ck(
                        "Abilities",
                        &format!("MCP · {name}"),
                        "ok",
                        "turned off",
                        "",
                    ));
                    continue;
                }
                let st = live.as_ref().and_then(|l| {
                    l["servers"]
                        .as_array()
                        .and_then(|a| a.iter().find(|s| s["name"] == name.as_str()).cloned())
                });
                match st {
                    Some(s) if s["state"] == "ready" => out.push(ck(
                        "Abilities",
                        &format!("MCP · {name}"),
                        "ok",
                        format!("{} tools", s["tools"].as_array().map_or(0, |t| t.len())),
                        "",
                    )),
                    Some(s) if s["state"] == "error" => out.push(ck(
                        "Abilities",
                        &format!("MCP · {name}"),
                        "fail",
                        s["error"].as_str().unwrap_or("").to_owned(),
                        "Check the command/URL on the MCP page, then Reconnect.",
                    )),
                    Some(_) => out.push(ck(
                        "Abilities",
                        &format!("MCP · {name}"),
                        "warn",
                        "still connecting",
                        "",
                    )),
                    None => out.push(ck(
                        "Abilities",
                        &format!("MCP · {name}"),
                        "ok",
                        format!("configured ({})", cfg.kind()),
                        "",
                    )),
                }
            }
        }
        Err(e) => out.push(ck(
            "Abilities",
            "MCP servers",
            "fail",
            format!("{e:#}"),
            "Fix or delete %APPDATA%\\Ghost\\mcp.json.",
        )),
    }

    // Personality
    let soul = soul_path(dir).is_file();
    let user = user_path(dir).is_file();
    out.push(ck(
        "You",
        "Soul & profile",
        "ok",
        match (soul, user) {
            (true, true) => "SOUL.md and USER.md in use",
            (true, false) => "SOUL.md in use",
            (false, true) => "USER.md in use",
            _ => "default personality",
        },
        "",
    ));
    let n = changes(dir).iter().filter(|c| !c.undone).count();
    out.push(ck(
        "You",
        "File checkpoints",
        "ok",
        format!("{n} undoable file changes kept"),
        "",
    ));
    out
}

pub fn doctor_text(checks: &[Check]) -> String {
    let mut s = String::new();
    let mut area = "";
    for c in checks {
        if c.area != area {
            area = c.area;
            s.push_str(&format!("\n{area}\n"));
        }
        let mark = match c.level {
            "ok" => "✓",
            "warn" => "!",
            _ => "✗",
        };
        s.push_str(&format!("  {mark} {:<28} {}\n", c.name, c.detail));
        if c.level != "ok" && !c.fix.is_empty() {
            s.push_str(&format!("      → {}\n", c.fix));
        }
    }
    let fails = checks.iter().filter(|c| c.level == "fail").count();
    let warns = checks.iter().filter(|c| c.level == "warn").count();
    s.push_str(&format!(
        "\n{} checks · {fails} problems · {warns} warnings\n",
        checks.len()
    ));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("ghost-personal-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn persona_round_trip() {
        let dir = tmp();
        assert_eq!(prompt_block(&dir), "");
        save_persona(&dir, "Talk in Hinglish.", "Name: Zero").unwrap();
        let b = prompt_block(&dir);
        assert!(b.contains("Talk in Hinglish.") && b.contains("Name: Zero"));
        save_persona(&dir, "", "").unwrap();
        assert!(!soul_path(&dir).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn checkpoint_and_undo() {
        let dir = tmp();
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let f = work.join("a.txt");
        std::fs::write(&f, "v1").unwrap();
        checkpoint(&dir, &f, "write_file");
        std::fs::write(&f, "v2").unwrap();
        assert!(changes_text(&dir, None, 10).contains("a.txt"));
        let msg = undo(&dir, None, Some(&f.display().to_string())).unwrap();
        assert!(msg.contains("Restored"));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "v1");
        // The undo itself was checkpointed, so it can be undone too.
        let latest = changes(&dir)
            .into_iter()
            .filter(|c| !c.undone)
            .last()
            .unwrap();
        assert_eq!(latest.tool, "undo");
        undo(&dir, Some(latest.id), None).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "v2");
        assert!(
            undo(&dir, Some(1), None).is_err(),
            "an undone change can't be undone twice"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn conversation_search() {
        let db = Db::in_memory().unwrap();
        db.with(|c| {
            c.execute("INSERT INTO turns (ts, request, answer, workflow) VALUES (1, 'Compare Rust and Go', 'Rust is faster 100%', 'quick'), (2, 'weather in Delhi', 'Sunny', 'quick')", [])?;
            Ok(())
        }).unwrap();
        assert!(search_conversations(&db, "rust go", 5)
            .unwrap()
            .contains("Compare Rust and Go"));
        assert!(search_conversations(&db, "100%", 5)
            .unwrap()
            .contains("faster"));
        assert!(search_conversations(&db, "python", 5)
            .unwrap()
            .starts_with("No past"));
        assert!(search_conversations(&db, " ", 5).is_err());
    }
}
