//! Per-agent workspaces and profiles.
//!
//! Every helper agent (`spawn_agents`, `[subagent:<id>]` runs) gets its own
//! workspace folder under `agents/<id>/workspace` for scratch files and
//! outputs, next to its own private memory. A profile
//! (`agents/<id>/profile.json`) can narrow what that agent may do:
//! which tools it may or may not use, and whether its writes are confined to
//! its workspace (plus any extra folders). Without a profile nothing is
//! restricted, so existing helpers keep working.
//! A helper can never change its own profile.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

use super::RunCtx;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    /// Only these tools (exact names, or a prefix ending in `*`). Empty: any tool.
    #[serde(default)]
    pub tools_allow: Vec<String>,
    /// Never these tools (same matching).
    #[serde(default)]
    pub tools_deny: Vec<String>,
    /// Writes only inside the workspace and `write_roots`; shell-like tools are off.
    #[serde(default)]
    pub confine_writes: bool,
    #[serde(default)]
    pub write_roots: Vec<String>,
    #[serde(default)]
    pub notes: String,
}

/// Tools any agent keeps, whatever its allow-list says.
const ALWAYS: &[&str] = &[
    "search_tools",
    "agent_memory_read",
    "agent_memory_write",
    "activate_skill",
];

/// Tools that can write anywhere, so a confined agent can't use them.
const UNCONFINABLE: &[&str] = &[
    "run_shell",
    "run_python",
    "pty_terminal",
    "cli_anything",
    "powershell",
    "custom_tool",
];

/// Tools that write to the path arguments listed.
fn write_paths(tool: &str, input: &Value) -> Option<Vec<String>> {
    let keys: &[&str] = match tool {
        "write_file" | "edit_lines" | "replace_text" | "make_folder" | "recycle_path"
        | "undo_file_change" => &["path"],
        "copy_path" => &["to"],
        "move_path" => &["from", "to"],
        "fill_pdf_form" => &["output"],
        _ => return None,
    };
    Some(
        keys.iter()
            .filter_map(|k| input[*k].as_str().map(str::to_owned))
            .collect(),
    )
}

pub fn agent_of(request: &str) -> Option<String> {
    let rest = request.strip_prefix("[subagent:")?;
    let (id, _) = rest.split_once(']')?;
    Some(id.trim().to_owned()).filter(|s| !s.is_empty())
}

fn agent_dir(dir: &Path, id: &str) -> PathBuf {
    let safe: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    dir.join("agents").join(safe)
}

pub fn workspace(dir: &Path, id: &str) -> PathBuf {
    agent_dir(dir, id).join("workspace")
}

pub fn load(dir: &Path, id: &str) -> Option<Profile> {
    let text = std::fs::read_to_string(agent_dir(dir, id).join("profile.json")).ok()?;
    match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
        Ok(p) => Some(p),
        Err(e) => {
            // A broken profile must not silently lift the limits: deny everything but the basics.
            tracing::warn!(
                "agent profile for {id} is not valid JSON ({e}); limiting it to basic tools"
            );
            Some(Profile {
                tools_allow: vec!["read_file".into(), "list_dir".into()],
                confine_writes: true,
                ..Default::default()
            })
        }
    }
}

pub fn save(dir: &Path, id: &str, p: &Profile) -> anyhow::Result<PathBuf> {
    let folder = agent_dir(dir, id);
    std::fs::create_dir_all(folder.join("workspace"))?;
    let file = folder.join("profile.json");
    let tmp = folder.join(format!("profile.{}.tmp", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, serde_json::to_string_pretty(p)?)?;
    std::fs::rename(&tmp, &file)?;
    Ok(file)
}

fn matches(list: &[String], tool: &str) -> bool {
    list.iter().any(|p| match p.strip_suffix('*') {
        Some(prefix) => tool.starts_with(prefix),
        None => p == tool,
    })
}

/// `p` as an absolute, `..`-free, lower-case string for prefix checks. None if it can't be judged.
fn plain(p: &Path) -> Option<String> {
    if !p.is_absolute() || p.components().any(|c| matches!(c, Component::ParentDir)) {
        return None;
    }
    let s = p.to_string_lossy().replace('/', "\\").to_lowercase();
    Some(s.trim_end_matches('\\').to_owned())
}

fn inside(path: &str, roots: &[PathBuf]) -> bool {
    let Some(p) = plain(Path::new(path)) else {
        return false;
    };
    roots
        .iter()
        .filter_map(|r| plain(r))
        .any(|r| p == r || p.starts_with(&format!("{r}\\")))
}

/// Is this agent allowed to make this call? `Err` carries the reason shown to the model.
pub fn check(ctx: &RunCtx, tool: &str, input: &Value) -> Result<(), String> {
    let Some(id) = agent_of(&ctx.request) else {
        return Ok(());
    };
    if tool == "agent_profile_set" {
        return Err("a helper agent can't change agent profiles".into());
    }
    let Some(p) = load(&ctx.shared.dir, &id) else {
        return Ok(());
    };
    if ALWAYS.contains(&tool) {
        return Ok(());
    }
    if matches(&p.tools_deny, tool) {
        return Err(format!(
            "agent `{id}` is not allowed to use `{tool}` (its profile denies it)"
        ));
    }
    if !p.tools_allow.is_empty() && !matches(&p.tools_allow, tool) {
        return Err(format!(
            "agent `{id}` may only use: {}",
            p.tools_allow.join(", ")
        ));
    }
    if p.confine_writes {
        if UNCONFINABLE.contains(&tool) {
            return Err(format!(
                "agent `{id}` is confined to its workspace, so it can't use `{tool}`"
            ));
        }
        if let Some(paths) = write_paths(tool, input) {
            let mut roots = vec![workspace(&ctx.shared.dir, &id)];
            roots.extend(p.write_roots.iter().map(PathBuf::from));
            if let Some(bad) = paths.iter().find(|path| !inside(path, &roots)) {
                return Err(format!(
                    "agent `{id}` may only write inside {} — `{bad}` is outside",
                    roots
                        .iter()
                        .map(|r| r.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        }
    }
    Ok(())
}

/// One line for the helper's prompt: where its own files go.
pub fn workspace_note(dir: &Path, id: &str) -> String {
    let ws = workspace(dir, id);
    let _ = std::fs::create_dir_all(&ws);
    let limits = match load(dir, id) {
        Some(p) if p.confine_writes => " You may only write inside this folder.",
        _ => "",
    };
    format!(
        "## Your workspace\nKeep your own scratch files and outputs in `{}`.{limits}\n",
        ws.display()
    )
}

/// Profiles the user set, for the agent_profile tools.
pub fn list(dir: &Path) -> Vec<(String, Profile)> {
    let Ok(entries) = std::fs::read_dir(dir.join("agents")) else {
        return Vec::new();
    };
    let mut out: Vec<(String, Profile)> = entries
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().to_string_lossy().into_owned();
            load(dir, &id).map(|p| (id, p))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_tool_lists() {
        let root = vec![PathBuf::from(r"C:\Ghost\agents\coder\workspace")];
        assert!(inside(r"C:\Ghost\agents\coder\workspace\out.txt", &root));
        assert!(inside(r"c:/ghost/agents/coder/workspace/sub/a.rs", &root));
        assert!(!inside(r"C:\Ghost\agents\coder\workspace2\x", &root));
        assert!(!inside(
            r"C:\Ghost\agents\coder\workspace\..\..\secrets",
            &root
        ));
        assert!(!inside("relative.txt", &root));
        assert!(matches(&["mcp_github_*".into()], "mcp_github_create_issue"));
        assert!(!matches(&["read_file".into()], "read_files"));
        assert_eq!(
            agent_of("[subagent:coder] fix the bug").as_deref(),
            Some("coder")
        );
        assert_eq!(agent_of("fix the bug"), None);
    }
}
