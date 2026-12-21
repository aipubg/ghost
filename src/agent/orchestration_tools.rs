//! Execution-local identities, fine-grained Shared/Exclusive resource locking,
//! and intelligent tool capability fallback & reliability tracking.
//!
//! Workspaces and browser profiles are isolated namespaces, not an OS sandbox.
//! Arbitrary shell commands retain the existing authority of the calling user.
use anyhow::{bail, Result};
use once_cell::sync::Lazy;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::coordination::{LeaseGuard, ResourceMode, ResourceRequest, RESOURCE_COORDINATOR};
use super::RunCtx;

pub struct ExecutionScope {
    pub run_id: String,
    pub agent_id: String,
    pub workspace: PathBuf,
    pub browser: Arc<crate::ghosttab::Hub>,
    pub browser_dir: PathBuf,
    pub read_only: bool,
}

tokio::task_local! {
    static EXECUTION_SCOPE: Arc<ExecutionScope>;
}

pub async fn scoped<T>(scope: Arc<ExecutionScope>, future: impl Future<Output = T>) -> T {
    EXECUTION_SCOPE.scope(scope, future).await
}

pub fn current() -> Option<Arc<ExecutionScope>> {
    EXECUTION_SCOPE.try_with(Arc::clone).ok()
}

pub fn active_owner_id() -> String {
    current()
        .map(|s| s.agent_id.clone())
        .unwrap_or_else(|| "assistant".to_owned())
}

pub fn scoped_browser() -> Option<(Arc<crate::ghosttab::Hub>, PathBuf)> {
    // A signed-in job carries a non-isolated hub: its browser is the user's shared one.
    current()
        .filter(|s| s.browser.is_isolated())
        .map(|s| (s.browser.clone(), s.browser_dir.clone()))
}

/// Use as the current directory for process tools without modifying process-wide cwd.
pub fn workspace() -> Option<PathBuf> {
    current().map(|s| s.workspace.clone())
}

fn delegation(name: &str) -> bool {
    matches!(
        name,
        "spawn_agents"
            | "orchestration_resume"
            | "team_run"
            | "a2a_call"
            | "schedule_task"
            | "autopilot_start"
            | "ghost_flow_start"
            | "ghost_flow_schedule"
    )
}

/// Conservatively treat opaque integrations as effectful. `Access::Read`'s tool
/// catalogue remains in force as well; this is a second check at execution time.
pub fn effectful(name: &str) -> bool {
    super::tools::is_side_effect(name)
        || (name.starts_with("mcp_") && !matches!(name, "mcp_resources" | "mcp_read_resource"))
        || matches!(
            name,
            "browser_attach" | "custom_tool" | "cli_anything" | "a2a_call"
        )
}

/// Calls that are repeated all the time while working. The same arguments twice mean
/// "do it again" (press Tab, scroll, reload, run the test), never "it is already done".
pub fn repeatable(name: &str) -> bool {
    name.starts_with("browser_")
        || name.starts_with("ghost_driver_")
        || matches!(
            name,
            "desktop" | "app_launch" | "app_close" | "focus_window"
                | "window_control" | "place_window" | "open" | "clipboard" | "system_volume" | "desktop_notification"
                | "run_shell" | "run_python" | "pty_terminal" | "cli_anything" | "process_cleanup" | "see_screen"
                // Writing the first version back after a second one is a change, not a repeat.
                | "write_file" | "edit_lines" | "replace_text" | "make_folder" | "copy_path" | "move_path" | "recycle_path"
                | "undo_file_change" | "update_artifact" | "page_write_section" | "page_delete_section"
        )
}

fn check_policy(scope: Option<&ExecutionScope>, name: &str) -> Result<()> {
    if let Some(scope) = scope {
        if delegation(name) {
            bail!("Worker delegation is managed by the orchestration scheduler; return missing subtasks to the manager");
        }
        if scope.read_only && effectful(name) {
            bail!("Independent verifier is read-only: tool `{name}` changes state");
        }
        // Attaching to the user's shared browser would defeat isolated profiles.
        if name == "browser_attach" {
            bail!("Orchestrated browser work uses its isolated browser profile; attaching to shared browsers is disabled");
        }
        if matches!(
            name,
            "browser_network_idle" | "browser_captcha_check" | "browser_page_info"
        ) {
            bail!("This browser probe targets a shared browser; use browser_snapshot or browser_text in the isolated session instead");
        }
    }
    Ok(())
}

static QUARANTINED_RUNS: Lazy<Mutex<HashMap<String, (String, std::time::Instant)>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
/// Processes are killed when their call is dropped and the rest ends within seconds. One
/// interrupted call must not stop a whole run from acting for good.
const QUARANTINE: Duration = Duration::from_secs(120);

pub fn quarantine_reason_for(run_id: &str) -> Option<String> {
    let mut runs = QUARANTINED_RUNS.lock().unwrap_or_else(|p| p.into_inner());
    runs.retain(|_, (_, since)| since.elapsed() < QUARANTINE);
    runs.get(run_id).map(|(why, _)| why.clone())
}

pub fn quarantine_reason() -> Option<String> {
    if let Some(sc) = current() {
        return quarantine_reason_for(&sc.run_id);
    }
    let mut runs = QUARANTINED_RUNS.lock().unwrap_or_else(|p| p.into_inner());
    runs.retain(|_, (_, since)| since.elapsed() < QUARANTINE);
    runs.values().next().map(|(why, _)| why.clone())
}

/// Canonical resource claims for deterministic concurrency control. Disjoint files,
/// isolated workspaces, and isolated per-agent browsers run in parallel; conflicting
/// paths, shared UI input, or global OS side effects serialize cleanly without deadlocks.
pub fn resolve_tool_resources(
    scope: Option<&ExecutionScope>,
    name: &str,
    input: &Value,
) -> Vec<ResourceRequest> {
    let canon = |raw: &str| -> String {
        let p = PathBuf::from(raw.trim());
        let resolved = if p.is_absolute() {
            std::fs::canonicalize(&p).unwrap_or(p)
        } else if let Some(sc) = scope {
            let joined = sc.workspace.join(&p);
            std::fs::canonicalize(&joined).unwrap_or(joined)
        } else {
            p
        };
        format!(
            "file:{}",
            resolved.to_string_lossy().replace('\\', "/").to_lowercase()
        )
    };
    let req = |resource: String, mode: ResourceMode| ResourceRequest { resource, mode };

    match name {
        "read_file" | "read_lines" => {
            if let Some(p) = input["path"].as_str().filter(|s| !s.trim().is_empty()) {
                return vec![req(canon(p), ResourceMode::Shared)];
            }
        }
        "write_file" | "edit_lines" | "replace_text" | "recycle_path" | "make_folder"
        | "undo_file_change" => {
            if let Some(p) = input["path"].as_str().filter(|s| !s.trim().is_empty()) {
                return vec![req(canon(p), ResourceMode::Exclusive)];
            }
        }
        "fill_pdf_form" => {
            let mut out = Vec::new();
            if let Some(p) = input["path"].as_str().filter(|s| !s.trim().is_empty()) {
                out.push(req(canon(p), ResourceMode::Shared));
            }
            if let Some(o) = input["output"].as_str().filter(|s| !s.trim().is_empty()) {
                out.push(req(canon(o), ResourceMode::Exclusive));
            }
            if !out.is_empty() {
                return out;
            }
        }
        "copy_path" => {
            let mut out = Vec::new();
            if let Some(f) = input["from"].as_str().filter(|s| !s.trim().is_empty()) {
                out.push(req(canon(f), ResourceMode::Shared));
            }
            if let Some(t) = input["to"].as_str().filter(|s| !s.trim().is_empty()) {
                out.push(req(canon(t), ResourceMode::Exclusive));
            }
            if !out.is_empty() {
                return out;
            }
        }
        "move_path" => {
            let mut out = Vec::new();
            if let Some(f) = input["from"].as_str().filter(|s| !s.trim().is_empty()) {
                out.push(req(canon(f), ResourceMode::Exclusive));
            }
            if let Some(t) = input["to"].as_str().filter(|s| !s.trim().is_empty()) {
                out.push(req(canon(t), ResourceMode::Exclusive));
            }
            if !out.is_empty() {
                return out;
            }
        }
        "page_read" | "page_outline" => {
            if let Some(n) = input["name"].as_str().filter(|s| !s.trim().is_empty()) {
                return vec![req(
                    format!("page:{}", n.trim().to_lowercase()),
                    ResourceMode::Shared,
                )];
            }
        }
        "page_write_section" | "page_delete_section" | "page_reorder" => {
            if let Some(n) = input["name"].as_str().filter(|s| !s.trim().is_empty()) {
                return vec![req(
                    format!("page:{}", n.trim().to_lowercase()),
                    ResourceMode::Exclusive,
                )];
            }
        }
        "update_artifact" => {
            if let Some(id) = input["id"].as_str().filter(|s| !s.trim().is_empty()) {
                return vec![req(
                    format!("artifact:{}", id.trim()),
                    ResourceMode::Exclusive,
                )];
            }
        }
        "clipboard" => return vec![req("desktop:clipboard".into(), ResourceMode::Exclusive)],
        // One hand on the mouse and keyboard at a time.
        "desktop" | "hand_to_user" => {
            return vec![req("desktop:input".into(), ResourceMode::Exclusive)];
        }
        "app_launch" | "app_close" | "focus_window" | "place_window" | "window_control"
        | "process_cleanup" => {
            return vec![req("desktop:apps".into(), ResourceMode::Exclusive)];
        }
        n if n.starts_with("browser_") => {
            let key = match scope {
                Some(sc) if sc.browser.is_isolated() => format!("browser:{}", sc.agent_id),
                _ => "browser:shared".into(),
            };
            return vec![req(key, ResourceMode::Exclusive)];
        }
        "run_python" | "run_shell" | "pty_terminal" => {
            if let Some(sc) = scope {
                return vec![req(
                    format!("workspace:{}", sc.agent_id),
                    ResourceMode::Exclusive,
                )];
            }
            return vec![req("os:shell".into(), ResourceMode::Exclusive)];
        }
        _ => {}
    }

    if !effectful(name) {
        return Vec::new();
    }
    vec![req(format!("tool:{name}"), ResourceMode::Exclusive)]
}

/// Keep this guard until the actual operation finishes, including blocking work.
/// If dropped early while running inside an orchestrated scope, a blocking OS call
/// might still be running. Quarantine is fail-closed for that run rather than granting
/// unsafe ownership to another worker on lease expiry or poisoning unrelated runs/turns.
pub struct ToolGuard {
    lease: Option<LeaseGuard>,
    complete: bool,
    effectful_op: bool,
    operation: String,
    run_id: Option<String>,
}

impl ToolGuard {
    pub fn complete(&mut self) {
        self.complete = true;
    }
}

impl Drop for ToolGuard {
    fn drop(&mut self) {
        if self.effectful_op && self.lease.is_some() && !self.complete {
            if let Some(run_id) = &self.run_id {
                let mut runs = QUARANTINED_RUNS.lock().unwrap_or_else(|p| p.into_inner());
                runs.insert(run_id.clone(), (
                    format!(
                        "`{}` was interrupted a moment ago and may still be ending. Tools that change things wait two minutes; meanwhile look at what it did. Nothing ran.",
                        self.operation
                    ),
                    std::time::Instant::now(),
                ));
            }
        }
    }
}

pub async fn guard(ctx: &RunCtx, name: &str, input: &Value) -> Result<ToolGuard> {
    let scope = current();
    check_policy(scope.as_deref(), name)?;
    let is_eff = effectful(name);
    let run_id = scope.as_ref().map(|s| s.run_id.clone());
    let mut out = ToolGuard {
        lease: None,
        complete: !is_eff,
        effectful_op: is_eff,
        operation: name.to_owned(),
        run_id: run_id.clone(),
    };
    if delegation(name) {
        return Ok(out);
    }
    if is_eff {
        if let Some(reason) = run_id.as_deref().and_then(quarantine_reason_for) {
            bail!(reason);
        }
    }
    let resources = resolve_tool_resources(scope.as_deref(), name, input);
    if resources.is_empty() {
        return Ok(out);
    }
    let owner = scope
        .as_ref()
        .map(|s| format!("{}:{}", s.run_id, s.agent_id))
        .unwrap_or_else(|| format!("legacy:{}", super::actions::run_key(&ctx.request)));

    let lease = RESOURCE_COORDINATOR
        .acquire_modes_with_lease(
            &owner,
            &resources,
            &ctx.cancel,
            Duration::from_secs(120),
            Duration::from_secs(600),
        )
        .await?;

    if is_eff {
        if let Some(reason) = run_id.as_deref().and_then(quarantine_reason_for) {
            bail!(reason);
        }
    }
    out.lease = Some(lease);
    out.complete = !is_eff;
    Ok(out)
}

// ── Intelligent Tool Health & Alternative Capability Selection ─────────────────

#[derive(Clone, Debug, Default, Serialize)]
pub struct ToolHealth {
    pub name: String,
    pub calls: u64,
    pub failures: u64,
    pub consecutive_failures: u32,
    pub avg_ms: f64,
    pub last_error: String,
    /// What kind of failure the last one was (see `failure_kind`).
    pub last_kind: String,
    /// Unix ms of the last success and the last failure (0 = none yet).
    pub last_ok_ms: i64,
    pub last_fail_ms: i64,
}

/// One word for why a tool call failed, so "the tool is frozen" is never a guess.
pub fn failure_kind(text: &str) -> &'static str {
    let t = text.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    if has(&["still running", "timed out", "timeout", "took too long"]) {
        "timeout or still running"
    } else if has(&["not confirmed", "not sent", "did not change"]) {
        "ran, but no visible effect"
    } else if has(&[
        "is missing",
        "is required",
        "unknown step",
        "invalid",
        "bad arguments",
        "expected",
        "no longer exists",
    ]) {
        "wrong arguments"
    } else if has(&[
        "401",
        "403",
        "api key",
        "unauthor",
        "rejected the",
        "forbidden",
    ]) {
        "authentication"
    } else if has(&["access is denied", "permission", "not allowed", "refused"]) {
        "permission"
    } else if has(&[
        "connection",
        "network",
        "dns",
        "could not reach",
        "unreachable",
        "offline",
    ]) {
        "network"
    } else if has(&[
        "changed since it was read",
        "not there any more",
        "not a text field",
        "covers that spot",
        "is disabled",
        "not in a text field",
    ]) {
        "app state changed"
    } else if has(&["closed", "not running", "not found", "no window"]) {
        "app or window not there"
    } else {
        "tool error"
    }
}

static TOOL_HEALTH: Lazy<Mutex<HashMap<String, ToolHealth>>> = Lazy::new(Default::default);

pub fn record_tool_outcome(name: &str, ok: bool, ms: u64, err_preview: &str) {
    let mut map = TOOL_HEALTH.lock().unwrap_or_else(|p| p.into_inner());
    let entry = map.entry(name.to_owned()).or_insert_with(|| ToolHealth {
        name: name.to_owned(),
        ..Default::default()
    });
    entry.calls += 1;
    if ok {
        // The last failure's why stays: "failed earlier for X, works now" is worth knowing.
        entry.consecutive_failures = 0;
        entry.last_ok_ms = super::text::unix_ms() as i64;
    } else {
        entry.failures += 1;
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        entry.last_fail_ms = super::text::unix_ms() as i64;
        entry.last_kind = failure_kind(err_preview).to_owned();
        if !err_preview.trim().is_empty() {
            entry.last_error = super::text::preview(err_preview, 180);
        }
    }
    entry.avg_ms = if entry.calls == 1 {
        ms as f64
    } else {
        0.75 * entry.avg_ms + 0.25 * (ms as f64)
    };
}

pub fn alternative_tools(failed_tool: &str) -> &'static [&'static str] {
    match failed_tool {
        "web_search" => &["fetch_url", "browser_navigate", "public_api_fetch"],
        "fetch_url" => &["browser_navigate", "browser_text", "web_search"],
        "browser_action" => &["browser_eval", "browser_snapshot"],
        "browser_navigate" => &["fetch_url", "web_search"],
        // There is one way to work an app; when it fails, look at what is on the screen.
        "desktop" => &["screen_capture"],
        "run_python" => &["run_shell", "pty_terminal"],
        "run_shell" => &["pty_terminal", "run_python"],
        "pty_terminal" => &["run_shell"],
        "edit_lines" => &["replace_text", "write_file"],
        "replace_text" => &["edit_lines", "write_file"],
        "read_file" => &["read_lines", "search_files"],
        "read_lines" => &["read_file", "search_files"],
        "search_files" => &["search_index", "list_dir"],
        _ => &[],
    }
}

pub fn suggest_recovery_hint(failed_tools: &[&str]) -> String {
    let health = TOOL_HEALTH.lock().unwrap_or_else(|p| p.into_inner());
    let mut hints = Vec::new();
    for tool in failed_tools {
        let alts = alternative_tools(tool);
        if !alts.is_empty() {
            let ranked: Vec<String> = alts
                .iter()
                .map(|alt| {
                    let fail_rate = health
                        .get(*alt)
                        .map(|h| {
                            if h.calls == 0 {
                                0.0
                            } else {
                                h.failures as f64 / h.calls as f64
                            }
                        })
                        .unwrap_or(0.0);
                    format!("{alt} (fail_rate={:.0}%)", fail_rate * 100.0)
                })
                .collect();
            hints.push(format!("`{tool}` alternatives -> [{}]", ranked.join(", ")));
        }
    }
    hints.join("; ")
}

/// Tools that failed lately, in words for a model: how often, why the last time, and whether
/// they worked since. Empty when nothing failed.
pub fn tool_health_text(now_ms: i64) -> String {
    let mut out = String::new();
    for h in tool_health_snapshot()
        .into_iter()
        .filter(|h| h.failures > 0)
        .take(8)
    {
        let ago = |ms: i64| {
            if ms <= 0 {
                "never".to_owned()
            } else {
                format!("{} s ago", (now_ms - ms).max(0) / 1000)
            }
        };
        let state = if h.consecutive_failures == 0 {
            "working again".to_owned()
        } else {
            format!("{} failure(s) in a row", h.consecutive_failures)
        };
        out.push_str(&format!(
            "- {}: {} of {} calls failed; {state}; last failure {} ({}): {}; last success {}; about {:.0} ms a call\n",
            h.name, h.failures, h.calls, ago(h.last_fail_ms), if h.last_kind.is_empty() { "tool error" } else { &h.last_kind }, h.last_error, ago(h.last_ok_ms), h.avg_ms
        ));
    }
    out
}

pub fn tool_health_snapshot() -> Vec<ToolHealth> {
    let map = TOOL_HEALTH.lock().unwrap_or_else(|p| p.into_inner());
    let mut list: Vec<_> = map.values().cloned().collect();
    list.sort_by(|a, b| {
        b.failures
            .cmp(&a.failures)
            .then_with(|| a.name.cmp(&b.name))
    });
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_are_named_not_guessed() {
        assert_eq!(
            failure_kind("Tool `x` is still running [task 1]"),
            "timeout or still running"
        );
        assert_eq!(failure_kind("Step 1: several controls now look like 62 in the app (it changed since it was read)"), "app state changed");
        assert_eq!(
            failure_kind("`id` (the control's number) is missing"),
            "wrong arguments"
        );
        assert_eq!(failure_kind("HTTP 401 from host"), "authentication");
        assert_eq!(failure_kind("Could not reach Google"), "network");
        record_tool_outcome(
            "health_probe_tool",
            false,
            120,
            "Step 1: control 3 is not there any more",
        );
        record_tool_outcome("health_probe_tool", true, 80, "");
        let text = tool_health_text(super::super::text::unix_ms() as i64);
        assert!(
            text.contains("health_probe_tool: 1 of 2 calls failed; working again"),
            "{text}"
        );
        assert!(text.contains("app state changed"), "{text}");
    }

    fn scope(id: &str, read_only: bool) -> Arc<ExecutionScope> {
        Arc::new(ExecutionScope {
            run_id: format!("run-{id}"),
            agent_id: id.into(),
            workspace: PathBuf::from(format!("workspace-{id}")),
            browser: Arc::new(crate::ghosttab::Hub::isolated()),
            browser_dir: PathBuf::from(format!("browser-{id}")),
            read_only,
        })
    }

    #[tokio::test]
    async fn concurrent_scopes_do_not_share_identity_or_browser() {
        let a = scope("a", false);
        let b = scope("b", true);
        assert!(!Arc::ptr_eq(&a.browser, &b.browser));
        assert!(a.browser.is_isolated());
        let check = |s: Arc<ExecutionScope>| async move {
            let expected = s.agent_id.clone();
            scoped(s, async move {
                tokio::task::yield_now().await;
                assert_eq!(current().unwrap().agent_id, expected);
                assert_eq!(
                    workspace().unwrap(),
                    PathBuf::from(format!("workspace-{expected}"))
                );
                assert_eq!(
                    scoped_browser().unwrap().1,
                    PathBuf::from(format!("browser-{expected}"))
                );
            })
            .await;
        };
        tokio::join!(check(a), check(b));
        assert!(current().is_none());
    }

    #[test]
    fn verifier_rejects_writes_and_opaque_integrations() {
        let s = scope("verifier", true);
        for name in [
            "write_file",
            "run_shell",
            "browser_eval",
            "mcp_external",
            "custom_tool",
        ] {
            assert!(check_policy(Some(&s), name).is_err(), "{name}");
        }
        for name in [
            "read_file",
            "list_dir",
            "mcp_resources",
            "mcp_read_resource",
        ] {
            assert!(check_policy(Some(&s), name).is_ok(), "{name}");
        }
    }

    #[test]
    fn workers_cannot_recurse_or_attach_shared_browser() {
        let s = scope("worker", false);
        assert!(check_policy(Some(&s), "spawn_agents").is_err());
        assert!(check_policy(Some(&s), "browser_attach").is_err());
        assert!(check_policy(Some(&s), "browser_page_info").is_err());
        assert!(check_policy(None, "spawn_agents").is_ok());
        assert!(check_policy(Some(&s), "write_file").is_ok());
    }

    #[test]
    fn disjoint_files_and_isolated_browsers_resolve_non_conflicting_resources() {
        let s1 = scope("w1", false);
        let s2 = scope("w2", false);
        let r1 = resolve_tool_resources(
            Some(&s1),
            "write_file",
            &serde_json::json!({"path": "C:\\tmp\\a.txt"}),
        );
        let r2 = resolve_tool_resources(
            Some(&s2),
            "write_file",
            &serde_json::json!({"path": "C:\\tmp\\b.txt"}),
        );
        assert_ne!(r1[0].resource, r2[0].resource);
        let b1 = resolve_tool_resources(
            Some(&s1),
            "browser_navigate",
            &serde_json::json!({"url": "https://a.com"}),
        );
        let b2 = resolve_tool_resources(
            Some(&s2),
            "browser_navigate",
            &serde_json::json!({"url": "https://b.com"}),
        );
        assert_ne!(b1[0].resource, b2[0].resource);
        assert!(suggest_recovery_hint(&["web_search"]).contains("fetch_url"));
    }
}
