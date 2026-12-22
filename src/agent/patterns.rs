//! Learned approaches (Ghost reasoning bank: RETRIEVE → JUDGE → DISTILL →
//! CONSOLIDATE, made local and model-free).
//!
//! Tool runs produce pending observations, never self-awarded success. Explicit
//! user feedback supplies a binary reward for a task/approach pair. Confirmed
//! counts update a Bayesian success estimate used to rank similar approaches.
//! This is local feedback-driven policy selection, not neural weight training.
//! Legacy unverified patterns remain in storage but are excluded from retrieval.

use anyhow::{bail, Context, Result};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

use super::db::Db;
use super::memory::query_terms;
use super::text::{preview, unix_ms};

const MAX_PATTERNS: i64 = 500;
/// Term overlap at which two requests count as "the same kind of task".
const SAME_TASK: f64 = 0.34;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub tool: String,
    pub hint: String,
    pub ok: bool,
    /// How long the tool call took (for traces).
    pub ms: u64,
    /// What went wrong, in short; empty when it worked.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

/// The start of a tool's error, without secrets, for the list of steps the user can look at.
pub fn why(error: &str) -> String {
    let lines: Vec<&str> = error
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(2)
        .collect();
    preview(&super::shield::redact(&lines.join(" · ")), 200)
}

/// A short, secret-free hint about what a tool call touched.
pub fn hint(tool: &str, input: &Value) -> String {
    let host = |k: &str| {
        input[k]
            .as_str()
            .and_then(|u| reqwest::Url::parse(u).ok())
            .and_then(|u| {
                u.host_str()
                    .map(|h| h.trim_start_matches("www.").to_owned())
            })
            .unwrap_or_default()
    };
    match tool {
        "browser_navigate" | "browser_new_tab" | "fetch_url" | "watch_url" | "watch_feed"
        | "public_api_fetch" => host("url"),
        "open" => input["target"]
            .as_str()
            .map(|t| {
                reqwest::Url::parse(t)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_owned))
                    .unwrap_or_else(|| preview(t, 30))
            })
            .unwrap_or_default(),
        "browser_action" => input["kind"].as_str().unwrap_or("").to_owned(),
        "desktop" => {
            let action = input["action"].as_str().unwrap_or("read");
            let on = input["window"]
                .as_str()
                .filter(|w| !w.is_empty() && *w != "front")
                .map(|w| format!(" {}", preview(w, 30)))
                .unwrap_or_default();
            let did: Vec<&str> = input["steps"]
                .as_array()
                .map(|s| {
                    s.iter()
                        .filter_map(|st| st["do"].as_str())
                        .take(4)
                        .collect()
                })
                .unwrap_or_default();
            if did.is_empty() {
                format!("{action}{on}")
            } else {
                format!("{action}{on}: {}", did.join(","))
            }
        }
        "app_launch" | "focus_window" | "app_close" => input["name"]
            .as_str()
            .or(input["query"].as_str())
            .or(input["app"].as_str())
            .map(|s| preview(s, 30))
            .unwrap_or_default(),
        "cli_anything" => {
            let action = input["action"].as_str().unwrap_or("");
            let on = input["app"]
                .as_str()
                .or(input["query"].as_str())
                .or(input["cli_name"].as_str())
                .unwrap_or("");
            if on.is_empty() {
                action.to_owned()
            } else {
                format!("{action} {}", preview(on, 30))
            }
        }
        "run_shell" => input["command"]
            .as_str()
            .and_then(|c| c.split_whitespace().next())
            .map(|w| preview(w, 24))
            .unwrap_or_default(),
        "social_post" | "social_schedule" | "social_check" => input["platforms"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("+")
            })
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// Eligibility for positive feedback, not a verdict about task success.
pub fn judge(trail: &[Step], answered: bool) -> bool {
    let failed = trail.iter().filter(|s| !s.ok).count();
    answered && !trail.is_empty() && failed == 0
}

/// DISTILL: collapse repeats into `tool×n`, keep the first hint of each group.
pub fn distill(trail: &[Step]) -> String {
    let mut groups: Vec<(String, String, usize)> = vec![];
    for s in trail {
        match groups.last_mut() {
            Some((t, _, n)) if *t == s.tool => *n += 1,
            _ => groups.push((s.tool.clone(), s.hint.clone(), 1)),
        }
    }
    groups
        .into_iter()
        .take(12)
        .map(|(t, h, n)| {
            let mut s = if h.is_empty() { t } else { format!("{t}({h})") };
            if n > 1 {
                s.push_str(&format!("×{n}"));
            }
            s
        })
        .collect::<Vec<_>>()
        .join(" → ")
}

fn jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    a.intersection(b).count() as f64 / a.union(b).count() as f64
}

fn confidence(success: i64, failure: i64) -> f64 {
    (success as f64 + 1.0) / ((success + failure) as f64 + 2.0)
}

/// JUDGE + DISTILL + CONSOLIDATE one finished run.
fn learn(tx: &rusqlite::Transaction, request: &str, trail: &[Step], confirmed: bool) -> Result<()> {
    if trail.is_empty() {
        return Ok(());
    }
    let ok = confirmed;
    let chain = distill(trail);
    let request = super::shield::redact(request);
    let terms: HashSet<String> = query_terms(&request).into_iter().collect();
    if terms.is_empty() {
        return Ok(());
    }
    let now = unix_ms();
    {
        let same: Option<i64> = {
            let mut st = tx.prepare("SELECT id, terms FROM verified_patterns WHERE chain = ?1")?;
            let rows = st.query_map([&chain], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?;
            rows.filter_map(|r| r.ok())
                .map(|(id, t)| {
                    (
                        id,
                        jaccard(&terms, &t.split(' ').map(str::to_owned).collect()),
                    )
                })
                .filter(|(_, j)| *j >= SAME_TASK)
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(id, _)| id)
        };
        match same {
            Some(id) => {
                tx.execute(
                    "UPDATE verified_patterns SET success = success + ?2, failure = failure + ?3, last_ts = ?4 WHERE id = ?1",
                    params![id, ok as i64, (!ok) as i64, now],
                )?;
            }
            None => {
                let mut sorted: Vec<&String> = terms.iter().collect();
                sorted.sort();
                tx.execute(
                    "INSERT INTO verified_patterns (ts, last_ts, request, terms, chain, success, failure) VALUES (?1, ?1, ?2, ?3, ?4, ?5, ?6)",
                    params![now, preview(&request, 200), sorted.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" "), chain, ok as i64, (!ok) as i64],
                )?;
            }
        }
        // Keep the bank small: drop the weakest, oldest patterns.
        tx.execute(
            "DELETE FROM verified_patterns WHERE id IN (SELECT id FROM verified_patterns ORDER BY (success + 1.0) / (success + failure + 2.0), last_ts LIMIT \
             MAX(0, (SELECT COUNT(*) FROM verified_patterns) - ?1))",
            [MAX_PATTERNS],
        )?;
        Ok(())
    }
}

/// Observations carry no reward until a user confirms the outcome.
pub fn observe(db: &Db, request: &str, trail: &[Step], completed: bool) -> Result<Option<String>> {
    if trail.is_empty() {
        return Ok(None);
    }
    let id = uuid::Uuid::new_v4().to_string();
    let clean: Vec<Step> = trail
        .iter()
        .map(|s| Step {
            tool: s.tool.clone(),
            hint: super::shield::redact(&s.hint),
            ok: s.ok,
            ms: s.ms,
            why: String::new(),
        })
        .collect();
    let eligible = judge(trail, completed)
        && assess_verification(trail, completed, false) == VerificationLevel::Verified;
    db.with(|c| {
        c.execute("INSERT INTO learning_observations (id, ts, request, trail, eligible) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, unix_ms(), super::shield::redact(request), serde_json::to_string(&clean)?, eligible])?;
        c.execute("DELETE FROM learning_observations WHERE id IN (SELECT id FROM learning_observations ORDER BY ts DESC, rowid DESC LIMIT -1 OFFSET 500)", [])?;
        Ok(())
    })?;
    Ok(Some(id))
}

/// User command only; never exposed as a model-callable tool. Atomic and idempotent.
pub fn feedback(db: &Db, id: &str, success: bool) -> Result<String> {
    db.with(|c| {
        let tx = c.transaction()?;
        let (request, trail, eligible, reviewed): (String, String, bool, Option<bool>) = tx
            .query_row(
                "SELECT request, trail, eligible, reward FROM learning_observations WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .context("No retained learning observation with this ID")?;
        if let Some(previous) = reviewed {
            if previous != success {
                bail!("This observation already has different feedback");
            }
            return Ok("Feedback already recorded; reward was not counted twice.".into());
        }
        if success && !eligible {
            bail!("Cannot learn success from an incomplete run or a trail containing tool errors");
        }
        let trail: Vec<Step> = serde_json::from_str(&trail)?;
        learn(&tx, &request, &trail, success)?;
        tx.execute(
            "UPDATE learning_observations SET reward = ?2 WHERE id = ?1",
            params![id, success],
        )?;
        tx.commit()?;
        Ok(if success {
            "Confirmed approach learned."
        } else {
            "Failure feedback recorded; this approach will be ranked lower."
        }
        .into())
    })
}

/// Handle feedback without an LLM or credentials. Background prompts never use this path.
pub fn command(db: &Db, request: &str) -> Option<Result<String>> {
    if let Some(result) = super::learning::command(db, request) {
        return Some(result);
    }
    let words: Vec<_> = request.split_whitespace().collect();
    if words.first().copied() != Some("/feedback") {
        return None;
    }
    Some(match words.as_slice() {
        [_, "list"] => db.with(|c| {
            let mut stmt = c.prepare("SELECT id,request,trail,eligible FROM learning_observations WHERE reward IS NULL ORDER BY ts DESC LIMIT 20")?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?, r.get::<_,String>(2)?, r.get::<_,bool>(3)?)))?;
            let mut lines = Vec::new();
            for row in rows {
                let (id,request,trail,eligible) = row?;
                let steps: Vec<Step> = serde_json::from_str(&trail)?;
                lines.push(format!("{id} [{}] {}\n  {}", if eligible { "awaiting outcome confirmation" } else { "incomplete/errors; failure feedback only" }, preview(&request,160), distill(&steps)));
            }
            Ok(if lines.is_empty() { "No pending learning observations.".into() } else { lines.join("\n") })
        }),
        [_, id, "success"] => feedback(db, id, true),
        [_, id, "failure"] => feedback(db, id, false),
        _ => Err(anyhow::anyhow!("Use /feedback list or /feedback <observation-id> success|failure")),
    })
}

#[derive(Debug, Clone)]
pub struct Learned {
    pub request: String,
    pub chain: String,
    pub success: i64,
    pub failure: i64,
    pub score: f64,
}

/// RETRIEVE: patterns for similar requests, best first.
pub fn retrieve(db: &Db, request: &str, limit: usize) -> Result<Vec<Learned>> {
    let terms: HashSet<String> = query_terms(request).into_iter().collect();
    if terms.is_empty() {
        return Ok(vec![]);
    }
    let rows: Vec<(String, String, String, i64, i64)> = db.with(|c| {
        let mut st =
            c.prepare("SELECT request, terms, chain, success, failure FROM verified_patterns")?;
        let rows = st.query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })?;
    let mut out: Vec<Learned> = rows
        .into_iter()
        .filter_map(|(request, t, chain, success, failure)| {
            let j = jaccard(&terms, &t.split(' ').map(str::to_owned).collect());
            (j >= 0.2).then(|| Learned {
                request,
                chain,
                success,
                failure,
                score: j * confidence(success, failure),
            })
        })
        .collect();
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    out.truncate(limit);
    Ok(out)
}

/// Context block for the model (empty when nothing relevant was learned).
pub fn context_block(db: &Db, request: &str) -> String {
    let found = match retrieve(db, request, 3) {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!("pattern retrieval failed: {e:#}");
            return String::new();
        }
    };
    let worked: Vec<&Learned> = found
        .iter()
        .filter(|l| confidence(l.success, l.failure) >= 0.6)
        .collect();
    let failed: Vec<&Learned> = found
        .iter()
        .filter(|l| l.failure >= 2 && confidence(l.success, l.failure) < 0.34)
        .collect();
    if worked.is_empty() && failed.is_empty() {
        return String::new();
    }
    let mut s = String::from(
        "## Learned from earlier tasks (hints; adapt them, the situation may differ)\n",
    );
    for l in worked.iter().take(2) {
        s.push_str(&format!(
            "- Worked {} of {} times for \"{}\": {}\n",
            l.success,
            l.success + l.failure,
            preview(&l.request, 90),
            l.chain
        ));
    }
    for l in failed.iter().take(1) {
        s.push_str(&format!(
            "- Failed {} of {} times for \"{}\", try another way: {}\n",
            l.failure,
            l.success + l.failure,
            preview(&l.request, 90),
            l.chain
        ));
    }
    s
}

/// Text for the `learned_patterns` tool.
pub fn list(db: &Db, query: &str) -> Result<String> {
    let items: Vec<(String, String, i64, i64)> = if query.trim().is_empty() {
        db.with(|c| {
            let mut st = c.prepare("SELECT request, chain, success, failure FROM verified_patterns ORDER BY last_ts DESC LIMIT 20")?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            Ok(rows.filter_map(|r| r.ok()).collect())
        })?
    } else {
        retrieve(db, query, 20)?
            .into_iter()
            .map(|l| (l.request, l.chain, l.success, l.failure))
            .collect()
    };
    let mut lines: Vec<String> = items
        .iter()
        .map(|(r, ch, s, f)| format!("{s}✓ {f}✗  \"{}\": {ch}", preview(r, 80)))
        .collect();

    if let Ok(rl_top) = db.with(|c| {
        let mut st = c.prepare(
            "SELECT intent_key, tool, q_value, successes, failures, avg_ms FROM rl_policy \
             WHERE visits >= 1 ORDER BY q_value DESC, successes DESC LIMIT 12",
        )?;
        let rows = st.query_map([], |r| {
            Ok(format!(
                "[rl:{}] {}  Q={:.2}  ({}✓/{}✗, {:.0}ms)",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, f64>(5)?,
            ))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect::<Vec<_>>())
    }) {
        if !rl_top.is_empty() {
            lines.push(String::new());
            lines.push("## RL Tool Policy".into());
            lines.extend(rl_top);
        }
    }

    if lines.is_empty() {
        return Ok(
            "Nothing learned yet (patterns and RL policy are learned from verified tool tasks)."
                .into(),
        );
    }
    Ok(lines.join("\n"))
}

// ── Verification-gated Continuous Reinforcement Learning ─────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationLevel {
    Verified,
    Unverified,
    Failed,
    Tainted,
}

fn is_verification_tool(tool: &str) -> bool {
    matches!(
        tool,
        "read_file"
            | "read_lines"
            | "list_dir"
            | "search_files"
            | "window_verify"
            | "list_windows"
            | "browser_snapshot"
            | "browser_text"
            | "browser_page_info"
            | "list_tasks"
            | "ghost_ecc_eval"
            | "ghost_probe_resource_snapshot"
            | "ghost_probe_find_process"
            | "run_shell"
            | "run_python"
    )
}

/// Assess whether a run produced verified execution evidence, failed, was tainted,
/// or ended unverified (so unverified/failed runs never receive positive RL reward).
pub fn assess_verification(trail: &[Step], completed: bool, tainted: bool) -> VerificationLevel {
    if tainted {
        return VerificationLevel::Tainted;
    }
    if !completed || trail.iter().any(|s| !s.ok) {
        return VerificationLevel::Failed;
    }
    if trail.is_empty() {
        return VerificationLevel::Unverified;
    }
    let last_side_effect = trail
        .iter()
        .rposition(|s| super::tools::is_side_effect(&s.tool));
    match last_side_effect {
        None => VerificationLevel::Verified, // Pure read-only verified tool steps
        Some(idx) => {
            // Side effects require a succeeding verification/readback step at or after the mutation,
            // or a verification tool like run_shell/run_python/ghost_ecc_eval succeeding.
            let verified = trail[idx..]
                .iter()
                .any(|s| s.ok && is_verification_tool(&s.tool));
            if verified {
                VerificationLevel::Verified
            } else {
                VerificationLevel::Unverified
            }
        }
    }
}

pub fn classify_intent(request: &str) -> &'static str {
    let q = request.to_lowercase();
    if [
        "browser",
        "website",
        "url",
        "page",
        "http",
        "wikipedia",
        "click",
        "tab",
    ]
    .iter()
    .any(|k| q.contains(k))
    {
        return "browser";
    }
    if [
        "window", "app", "open ", "close ", "launch", "notepad", "calc", "desktop", "uia", "mouse",
        "key",
    ]
    .iter()
    .any(|k| q.contains(k))
    {
        return "desktop";
    }
    if [
        "file", "folder", "dir", "read", "edit", "write", "search", "code", "rust", "python",
        "cargo",
    ]
    .iter()
    .any(|k| q.contains(k))
    {
        return "files";
    }
    if [
        "shell",
        "powershell",
        "terminal",
        "pty",
        "cmd",
        "process",
        "cpu",
        "memory usage",
    ]
    .iter()
    .any(|k| q.contains(k))
    {
        return "shell";
    }
    if ["remember", "recall", "memory", "forget", "fact"]
        .iter()
        .any(|k| q.contains(k))
    {
        return "memory";
    }
    if [
        "schedule",
        "task",
        "cron",
        "watch",
        "autopilot",
        "background",
    ]
    .iter()
    .any(|k| q.contains(k))
    {
        return "tasks";
    }
    if q.contains("mcp") {
        return "mcp";
    }
    if [
        "post", "social", "bluesky", "mastodon", "discord", "telegram", "feed",
    ]
    .iter()
    .any(|k| q.contains(k))
    {
        return "social";
    }
    "general"
}

/// Continuously update contextual Q-values and pitfall isolation from verified
/// or failed tool runs. Unverified and tainted runs NEVER reinforce positive policy.
pub fn rl_record_turn(
    db: &Db,
    request: &str,
    trail: &[Step],
    completed: bool,
    tainted: bool,
    _total_ms: u64,
) -> Result<VerificationLevel> {
    let verdict = assess_verification(trail, completed, tainted);
    if trail.is_empty()
        || matches!(
            verdict,
            VerificationLevel::Unverified | VerificationLevel::Tainted
        )
    {
        return Ok(verdict);
    }

    let intent = classify_intent(request);
    let now = unix_ms();
    const ALPHA: f64 = 0.25;

    db.with(|c| {
        let tx = c.transaction()?;
        match verdict {
            VerificationLevel::Verified => {
                for s in trail {
                    let reward = (1.0 - (s.ms as f64 / 15_000.0).min(0.35)).clamp(0.1, 1.0);
                    for scope in [intent, "global"] {
                        upsert_rl_step(&tx, scope, &s.tool, reward, true, s.ms, now, ALPHA)?;
                    }
                }
            }
            VerificationLevel::Failed => {
                // Only penalize the failing steps; never reward or blame earlier verified steps.
                let mut had_step_fail = false;
                for s in trail.iter().filter(|s| !s.ok) {
                    had_step_fail = true;
                    for scope in [intent, "global"] {
                        upsert_rl_step(&tx, scope, &s.tool, -0.75, false, s.ms, now, ALPHA)?;
                    }
                }
                if had_step_fail {
                    // Isolate pitfall to the trailing failure window instead of blaming earlier valid steps.
                    let last_fail = trail.iter().rposition(|s| !s.ok).unwrap_or(0);
                    let start = last_fail.saturating_sub(3);
                    let tail = &trail[start..=last_fail];
                    record_pitfall(&tx, request, tail, "tool execution failed", now)?;
                }
            }
            VerificationLevel::Unverified | VerificationLevel::Tainted => {}
        }
        tx.commit()?;
        Ok(())
    })?;

    Ok(verdict)
}

#[allow(clippy::too_many_arguments)]
fn upsert_rl_step(
    tx: &rusqlite::Transaction,
    intent_key: &str,
    tool: &str,
    reward: f64,
    ok: bool,
    ms: u64,
    now: i64,
    alpha: f64,
) -> Result<()> {
    let existing: Option<(f64, i64, i64, i64, f64)> = tx
        .query_row(
            "SELECT q_value, visits, successes, failures, avg_ms FROM rl_policy WHERE intent_key = ?1 AND tool = ?2",
            params![intent_key, tool],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .ok();
    match existing {
        Some((q_old, visits, _succ, _fail, avg_ms)) => {
            let q_new = (q_old + alpha * (reward - q_old)).clamp(-1.0, 1.0);
            let new_avg = if visits <= 0 {
                ms as f64
            } else {
                0.8 * avg_ms + 0.2 * (ms as f64)
            };
            tx.execute(
                "UPDATE rl_policy SET q_value = ?3, visits = visits + 1, successes = successes + ?4, \
                 failures = failures + ?5, avg_ms = ?6, last_ts = ?7 WHERE intent_key = ?1 AND tool = ?2",
                params![intent_key, tool, q_new, i64::from(ok), i64::from(!ok), new_avg, now],
            )?;
        }
        None => {
            let q_init = (alpha * reward).clamp(-1.0, 1.0);
            tx.execute(
                "INSERT INTO rl_policy (intent_key, tool, q_value, visits, successes, failures, avg_ms, last_ts) \
                 VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?7)",
                params![intent_key, tool, q_init, i64::from(ok), i64::from(!ok), ms as f64, now],
            )?;
        }
    }
    Ok(())
}

fn record_pitfall(
    tx: &rusqlite::Transaction,
    request: &str,
    trail: &[Step],
    reason: &str,
    now: i64,
) -> Result<()> {
    let clean_req = super::shield::redact(request);
    let terms: HashSet<String> = query_terms(&clean_req).into_iter().collect();
    if terms.is_empty() {
        return Ok(());
    }
    let chain = distill(trail);
    let existing: Option<i64> = {
        let mut st = tx.prepare("SELECT id, terms FROM rl_pitfalls WHERE chain = ?1")?;
        let rows = st.query_map([&chain], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        rows.filter_map(|r| r.ok())
            .map(|(id, t)| {
                (
                    id,
                    jaccard(&terms, &t.split(' ').map(str::to_owned).collect()),
                )
            })
            .filter(|(_, j)| *j >= SAME_TASK)
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id)
    };
    match existing {
        Some(id) => {
            tx.execute(
                "UPDATE rl_pitfalls SET failures = failures + 1, last_ts = ?2, reason = ?3 WHERE id = ?1",
                params![id, now, reason],
            )?;
        }
        None => {
            let mut sorted: Vec<&String> = terms.iter().collect();
            sorted.sort();
            tx.execute(
                "INSERT INTO rl_pitfalls (ts, last_ts, request, terms, chain, reason, failures) VALUES (?1, ?1, ?2, ?3, ?4, ?5, 1)",
                params![
                    now,
                    preview(&clean_req, 200),
                    sorted.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" "),
                    chain,
                    reason
                ],
            )?;
        }
    }
    tx.execute(
        "DELETE FROM rl_pitfalls WHERE id IN (SELECT id FROM rl_pitfalls ORDER BY last_ts DESC LIMIT -1 OFFSET 300)",
        [],
    )?;
    Ok(())
}

/// Return learned RL priors per tool for `request` (used by `catalog` to rank/boost tools),
/// with exponential recency decay on stale penalties so updated models/tools can recover.
pub fn rl_tool_priors(db: &Db, request: &str) -> std::collections::HashMap<String, f64> {
    let intent = classify_intent(request);
    let now = unix_ms();
    let mut out = std::collections::HashMap::new();
    let Ok(rows) = db.with(|c| {
        let mut st = c.prepare(
            "SELECT intent_key, tool, q_value, successes, failures, last_ts FROM rl_policy WHERE intent_key IN (?1, 'global')",
        )?;
        let rows = st.query_map([intent], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect::<Vec<_>>())
    }) else {
        return out;
    };
    for (scope, tool, q_val, succ, fail, last_ts) in rows {
        let age_days = ((now - last_ts).max(0) as f64) / 86_400_000.0;
        let decay = 0.5f64.powf(age_days / 30.0);
        let conf = confidence(succ, fail) - 0.5;
        let combined = ((q_val * decay) * 0.7 + conf * 0.6).clamp(-0.6, 0.9);
        let weight = if scope == intent {
            combined
        } else {
            combined * 0.45
        };
        out.entry(tool)
            .and_modify(|v: &mut f64| *v = (*v + weight).clamp(-0.6, 0.9))
            .or_insert(weight);
    }
    out
}

/// Closed-loop RL tracking per model capability (stored inside `rl_policy` under `intent_key = "model:<cap>"`).
pub fn rl_record_model_outcome(
    db: &Db,
    capability: &str,
    provider: &str,
    model: &str,
    ok: bool,
    ms: u64,
) -> Result<()> {
    let intent_key = format!("model:{}", capability.trim().to_ascii_lowercase());
    let tool = format!("{}:{}", provider.trim(), model.trim());
    let reward = if ok {
        (1.0 - (ms as f64 / 30_000.0).min(0.35)).clamp(0.2, 1.0)
    } else {
        -0.70
    };
    let now = unix_ms();
    db.with(|c| {
        let tx = c.transaction()?;
        upsert_rl_step(&tx, &intent_key, &tool, reward, ok, ms, now, 0.25)?;
        tx.commit()?;
        Ok(())
    })
}

/// Return learned RL model Q-scores keyed by `"provider:model"` for `capability`.
pub fn rl_model_priors(db: &Db, capability: &str) -> std::collections::HashMap<String, f64> {
    let intent_key = format!("model:{}", capability.trim().to_ascii_lowercase());
    let mut out = std::collections::HashMap::new();
    let Ok(rows) = db.with(|c| {
        let mut st = c.prepare(
            "SELECT tool, q_value, successes, failures FROM rl_policy WHERE intent_key = ?1",
        )?;
        let rows = st.query_map([&intent_key], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, f64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect::<Vec<_>>())
    }) else {
        return out;
    };
    for (tool, q_val, succ, fail) in rows {
        let conf = confidence(succ, fail) - 0.5;
        out.insert(tool, (q_val * 0.7 + conf * 0.5).clamp(-0.8, 0.9));
    }
    out
}

/// What a short message says about the answer before it: worked, did not, or nothing.
/// A question ("has the upload worked?") or a request that happens to contain such a
/// word ("delete the failed downloads") says nothing.
pub fn feedback_signal(text: &str) -> Option<bool> {
    let q = text.trim().to_lowercase().replace('’', "'");
    if q.is_empty() || q.contains(['?', '？']) {
        return None;
    }
    let w = super::workmethod::words(&q);
    const ASKS: &[&str] = &[
        "has",
        "have",
        "did",
        "does",
        "do",
        "is",
        "are",
        "was",
        "were",
        "can",
        "could",
        "what",
        "why",
        "how",
        "when",
        "where",
        "which",
        "who",
        "kya",
        "kyun",
        "kyu",
        "kaise",
        "kab",
        "kaun",
        "क्या",
        "क्यों",
        "कैसे",
        "कब",
        "कौन",
    ];
    if w.is_empty()
        || w.len() > 12
        || ASKS.contains(&w[0].as_str())
        || matches!(w[w.len() - 1].as_str(), "kya" | "क्या" | "na" | "ना")
    {
        return None;
    }
    let padded = format!(" {} ", w.join(" "));
    let says = |phrase: &str| padded.contains(&format!(" {phrase} "));
    // One word only counts when it is the message, or said about "it".
    let about_it = |word: &str| {
        w.iter().enumerate().any(|(i, x)| {
            x == word
                && (w.len() <= 2
                    || i.checked_sub(1).is_some_and(|p| {
                        matches!(
                            w[p].as_str(),
                            "it" | "that"
                                | "that's"
                                | "this"
                                | "it's"
                                | "is"
                                | "was"
                                | "went"
                                | "has"
                                | "ye"
                                | "yeh"
                                | "ये"
                                | "यह"
                                | "वो"
                        )
                    }))
        })
    };
    let negative = [
        "didn't work",
        "did not work",
        "doesn't work",
        "not working",
        "not worked",
        "still broken",
        "didn't open",
        "nahi hua",
        "nahin hua",
        "kaam nahi kiya",
        "nahi chala",
        "नहीं हुआ",
        "नहीं चला",
        "काम नहीं किया",
        "सही नहीं",
        "sahi nahi",
    ]
    .iter()
    .any(|p| says(p))
        || ["wrong", "failed", "galat", "गलत"]
            .iter()
            .any(|x| about_it(x));
    if negative {
        return Some(false);
    }
    let first = w[0].as_str();
    let positive = [
        "thanks",
        "thank you",
        "great job",
        "good job",
        "it worked",
        "that worked",
        "this worked",
        "works now",
        "sahi hai",
        "kaam ho gaya",
        "ho gaya kaam",
        "shukriya",
        "धन्यवाद",
        "शुक्रिया",
        "थैंक्यू",
        "सही है",
        "काम हो गया",
        "हो गया काम",
    ]
    .iter()
    .any(|p| says(p))
        || [
            "perfect",
            "nice",
            "awesome",
            "mast",
            "badiya",
            "badhiya",
            "बढ़िया",
            "मस्त",
            "worked",
        ]
        .iter()
        .any(|x| first == *x || about_it(x));
    positive.then_some(true)
}

/// The user's next short reaction in this conversation is about this answer. None when
/// the answer used no tools, so there is nothing to learn from.
pub fn note_reply(db: &Db, channel: &str, observation: Option<&str>) {
    let r = db.with(|c| {
        c.execute(
            "INSERT INTO last_replies (channel, observation, ts) VALUES (?1, ?2, ?3)
             ON CONFLICT(channel) DO UPDATE SET observation = ?2, ts = ?3",
            params![channel, observation, unix_ms()],
        )?;
        Ok(())
    });
    if let Err(e) = r {
        tracing::warn!("last reply not noted: {e:#}");
    }
}

/// The run behind the newest answer the user was given, in any conversation.
pub fn last_replied_run(db: &Db, max_age_ms: i64) -> Option<String> {
    db.with(|c| {
        Ok(c.query_row(
            "SELECT observation FROM last_replies WHERE observation IS NOT NULL AND ts >= ?1 ORDER BY ts DESC LIMIT 1",
            [unix_ms() - max_age_ms],
            |r| r.get(0),
        )
        .ok())
    })
    .ok()
    .flatten()
}

/// Learn from the user's reaction to the answer just before it in the same
/// conversation. Work that ran elsewhere in the meantime is never credited or blamed.
/// Returns which run it was and how the user took it.
pub fn rl_apply_user_signal(
    db: &Db,
    channel: &str,
    request: &str,
) -> Result<Option<(String, bool)>> {
    let Some(is_positive) = feedback_signal(request) else {
        return Ok(None);
    };
    let cutoff = unix_ms() - 15 * 60_000;
    let now = unix_ms();
    db.with(|c| {
        let tx = c.transaction()?;
        let row: Option<(String, String, String, bool)> = tx
            .query_row(
                "SELECT o.id, o.request, o.trail, o.eligible FROM last_replies r
                 JOIN learning_observations o ON o.id = r.observation
                 WHERE r.channel = ?1 AND r.ts >= ?2 AND o.reward IS NULL",
                params![channel, cutoff],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .ok();
        let Some((id, prev_req, trail_json, eligible)) = row else {
            return Ok(None);
        };
        let trail: Vec<Step> = serde_json::from_str(&trail_json).unwrap_or_default();
        if trail.is_empty() {
            return Ok(None);
        }
        let intent = classify_intent(&prev_req);
        if is_positive {
            // Only learn full positive chain if eligible; otherwise apply modest Q-reinforcement
            // to tools that executed without error.
            if eligible {
                let _ = learn(&tx, &prev_req, &trail, true);
            }
            for s in trail.iter().filter(|s| s.ok) {
                for scope in [intent, "global"] {
                    upsert_rl_step(&tx, scope, &s.tool, 0.85, true, s.ms, now, 0.25)?;
                }
            }
            tx.execute(
                "UPDATE learning_observations SET reward = 1 WHERE id = ?1",
                [&id],
            )?;
            tx.commit()?;
            Ok(Some((id, true)))
        } else {
            let _ = learn(&tx, &prev_req, &trail, false);
            for s in &trail {
                for scope in [intent, "global"] {
                    upsert_rl_step(&tx, scope, &s.tool, -0.65, false, s.ms, now, 0.25)?;
                }
            }
            let tail_start = trail.len().saturating_sub(3);
            let _ = record_pitfall(
                &tx,
                &prev_req,
                &trail[tail_start..],
                "user reported failure on follow-up",
                now,
            );
            tx.execute(
                "UPDATE learning_observations SET reward = 0 WHERE id = ?1",
                [&id],
            )?;
            tx.commit()?;
            Ok(Some((id, false)))
        }
    })
}

/// RL-derived positive tool priors and isolated AVOID pitfalls for prompt injection.
pub fn rl_context_hints(db: &Db, request: &str) -> String {
    let intent = classify_intent(request);
    let top_tools: Vec<String> = db
        .with(|c| {
            let mut st = c.prepare(
                "SELECT tool FROM rl_policy \
                 WHERE intent_key = ?1 AND visits >= 2 AND q_value >= 0.35 AND successes > failures \
                 ORDER BY q_value DESC, successes DESC LIMIT 4",
            )?;
            let rows = st.query_map([intent], |r| r.get(0))?;
            Ok(rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();

    let terms: HashSet<String> = query_terms(request).into_iter().collect();
    let pitfalls: Vec<(String, String, i64)> = if terms.is_empty() {
        vec![]
    } else {
        db.with(|c| {
            let mut st = c.prepare("SELECT request, terms, chain, failures FROM rl_pitfalls WHERE failures >= 2 ORDER BY last_ts DESC LIMIT 50")?;
            let rows = st.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?))
            })?;
            Ok(rows
                .filter_map(|r| r.ok())
                .filter(|(_, t, _, _)| jaccard(&terms, &t.split(' ').map(str::to_owned).collect()) >= 0.25)
                .map(|(req, _, chain, f)| (req, chain, f))
                .take(2)
                .collect())
        })
        .unwrap_or_default()
    };

    if top_tools.is_empty() && pitfalls.is_empty() {
        return String::new();
    }
    let mut s = String::from("## From earlier runs\n");
    if !top_tools.is_empty() {
        s.push_str(&format!(
            "- Tools that worked for this kind of request: {}\n",
            top_tools.join(", ")
        ));
    }
    for (req, chain, fails) in pitfalls {
        s.push_str(&format!(
            "- AVOID ({fails} failures on \"{}\"): {chain}\n",
            preview(&req, 70)
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_requires_evidence_and_is_idempotent() {
        let db = Db::in_memory().unwrap();
        let trail = vec![step("read_lines", "", true)];
        let id = observe(&db, "inspect report file", &trail, true)
            .unwrap()
            .unwrap();
        assert!(context_block(&db, "inspect report file").is_empty());
        feedback(&db, &id, true).unwrap();
        feedback(&db, &id, true).unwrap();
        let learned = retrieve(&db, "inspect report file", 3).unwrap();
        assert_eq!(learned[0].success, 1);
        assert!(feedback(&db, &id, false).is_err());
        let incomplete = observe(&db, "inspect report file", &trail, false)
            .unwrap()
            .unwrap();
        assert!(feedback(&db, &incomplete, true).is_err());
        let bad = vec![step("run_shell", "", false), step("read_lines", "", true)];
        let failed = observe(&db, "inspect report file", &bad, true)
            .unwrap()
            .unwrap();
        assert!(feedback(&db, &failed, true).is_err());
        feedback(&db, &failed, false).unwrap();
        // Historical self-awarded success is deliberately not trusted.
        db.with(|c| { c.execute("INSERT INTO patterns (ts,last_ts,request,terms,chain,success,failure) VALUES (0,0,'legacy task','legacy task','unsafe',100,0)", [])?; Ok(()) }).unwrap();
        assert!(context_block(&db, "legacy task").is_empty());
    }

    fn step(tool: &str, hint: &str, ok: bool) -> Step {
        Step {
            tool: tool.into(),
            hint: hint.into(),
            ok,
            ms: 0,
            why: String::new(),
        }
    }

    #[test]
    fn a_failed_step_says_why_in_short() {
        assert_eq!(
            why("\n  exit code 1\n\nAccess is denied.\nat line 3"),
            "exit code 1 · Access is denied."
        );
        let key = format!("sk-ant-{}", "a1B2".repeat(12));
        assert!(!why(&format!("401 for {key}")).contains(&key));
        assert!(why(&"long ".repeat(200)).chars().count() <= 201);
        // Steps written down before there was a reason are still read.
        let old: Step =
            serde_json::from_str(r#"{"tool":"open","hint":"","ok":true,"ms":3}"#).unwrap();
        assert_eq!(old.why, "");
    }

    fn learn(db: &Db, request: &str, trail: &[Step], confirmed: bool) -> Result<()> {
        let id = observe(db, request, trail, true)?.unwrap();
        feedback(db, &id, confirmed && judge(trail, true))?;
        Ok(())
    }

    #[test]
    fn learns_consolidates_and_retrieves() {
        let db = Db::in_memory().unwrap();
        let trail = vec![
            step("browser_navigate", "en.wikipedia.org", true),
            step("browser_snapshot", "", true),
            step("browser_action", "fill", true),
            step("browser_action", "click", true),
            step("browser_text", "", true),
        ];
        assert_eq!(distill(&trail), "browser_navigate(en.wikipedia.org) → browser_snapshot → browser_action(fill)×2 → browser_text");
        learn(
            &db,
            "search wikipedia for the rust language article",
            &trail,
            true,
        )
        .unwrap();
        learn(
            &db,
            "search wikipedia for the python language article",
            &trail,
            true,
        )
        .unwrap();
        let n: i64 = db
            .with(|c| Ok(c.query_row("SELECT COUNT(*) FROM verified_patterns", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(n, 1, "same chain for a similar request is consolidated");
        let block = context_block(&db, "find the wikipedia article about go language");
        assert!(
            block.contains("Worked 2 of 2 times")
                && block.contains("browser_navigate(en.wikipedia.org)"),
            "{block}"
        );
        assert!(context_block(&db, "what is the weather in pune").is_empty());

        let bad = vec![
            step("fetch_url", "example.com", false),
            step("fetch_url", "example.com", false),
        ];
        assert!(!judge(&bad, true));
        let key = format!("ghp_{}", "a1B2".repeat(10));
        learn(
            &db,
            &format!("download the example report with token {key}"),
            &bad,
            true,
        )
        .unwrap();
        learn(&db, "download the example report", &bad, true).unwrap();
        let block = context_block(&db, "download example report");
        assert!(block.contains("try another way"), "{block}");
        let stored: String = db
            .with(|c| {
                Ok(c.query_row(
                    "SELECT group_concat(request) FROM verified_patterns",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert!(!stored.contains("ghp_"), "secrets never stored");

        // Continuous RL + verification gating:
        // 1) Mutating success without read-back verification is Unverified (does not train positive Q).
        let unverified_trail = vec![step("write_file", "foo.txt", true)];
        assert_eq!(
            assess_verification(&unverified_trail, true, false),
            VerificationLevel::Unverified
        );
        let lvl_u = rl_record_turn(
            &db,
            "write notes to foo.txt",
            &unverified_trail,
            true,
            false,
            250,
        )
        .unwrap();
        assert_eq!(lvl_u, VerificationLevel::Unverified);
        assert!(rl_tool_priors(&db, "write notes to foo.txt").is_empty());

        // 2) Tainted execution never trains positive RL policy.
        let verified_trail = vec![
            step("write_file", "foo.txt", true),
            step("read_file", "foo.txt", true),
        ];
        assert_eq!(
            assess_verification(&verified_trail, true, true),
            VerificationLevel::Tainted
        );
        rl_record_turn(
            &db,
            "write notes to foo.txt",
            &verified_trail,
            true,
            true,
            200,
        )
        .unwrap();
        assert!(rl_tool_priors(&db, "write notes to foo.txt").is_empty());

        // 3) Verified execution raises Q-values (visits >= 2 surfaces positive hints),
        //    and repeated failures (>= 2) isolate AVOID pitfall hints.
        assert_eq!(
            assess_verification(&verified_trail, true, false),
            VerificationLevel::Verified
        );
        rl_record_turn(
            &db,
            "write notes to foo.txt",
            &verified_trail,
            true,
            false,
            180,
        )
        .unwrap();
        rl_record_turn(
            &db,
            "write notes to foo.txt",
            &verified_trail,
            true,
            false,
            160,
        )
        .unwrap();
        let priors = rl_tool_priors(&db, "write notes to foo.txt");
        assert!(
            priors.get("write_file").copied().unwrap_or(0.0) > 0.0,
            "verified execution trains positive RL prior: {priors:?}"
        );
        let bad_trail = vec![step("app_close", "MissingApp", false)];
        let lvl_f =
            rl_record_turn(&db, "write notes to foo.txt", &bad_trail, false, false, 90).unwrap();
        assert_eq!(lvl_f, VerificationLevel::Failed);
        // Second failure surfaces AVOID pitfall warning.
        rl_record_turn(&db, "write notes to foo.txt", &bad_trail, false, false, 85).unwrap();
        let hints = rl_context_hints(&db, "write notes to foo.txt");
        assert!(
            hints.contains("## From earlier runs")
                && hints.contains("write_file")
                && hints.contains("AVOID")
                && hints.contains("app_close"),
            "expected RL policy & pitfall hints: {hints}"
        );

        // Partial failure isolates pitfall to failing tail without blaming earlier verified steps.
        let mixed_trail = vec![
            step("app_launch", "WhatsApp", true),
            step("list_windows", "", true),
            step("focus_window", "WhatsApp", true),
            step("desktop", "act WhatsApp: fill", true),
            step("desktop", "act WhatsApp: key", true),
            step("browser_action", "missing", false),
        ];
        rl_record_turn(
            &db,
            "open whatsapp and click missing",
            &mixed_trail,
            false,
            false,
            300,
        )
        .unwrap();
        let last_chain: String = db
            .with(|c| {
                Ok(c.query_row(
                    "SELECT chain FROM rl_pitfalls ORDER BY id DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert!(
            !last_chain.contains("app_launch") && last_chain.contains("browser_action"),
            "pitfall should isolate failing tail, got: {last_chain}"
        );

        // Delayed closed-loop user signal updates Q-values & pitfalls on preceding observation.
        let obs_trail = vec![step("open", "F:\\", true)];
        let obs_id = observe(&db, "open f drive", &obs_trail, true)
            .unwrap()
            .unwrap();
        note_reply(&db, "chat", Some(&obs_id));
        // Something else finishes in between; the thanks are still for the answer given.
        let other = observe(
            &db,
            "background sweep",
            &[step("run_shell", "x", true)],
            true,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            rl_apply_user_signal(&db, "voice", "thanks").unwrap(),
            None,
            "another conversation"
        );
        assert_eq!(
            rl_apply_user_signal(&db, "chat", "Has the upload worked?").unwrap(),
            None,
            "a question is not praise"
        );
        assert_eq!(
            rl_apply_user_signal(&db, "chat", "thanks, that worked!").unwrap(),
            Some((obs_id.clone(), true))
        );
        let reward = |id: &str| -> Option<bool> {
            db.with(|c| {
                Ok(c.query_row(
                    "SELECT reward FROM learning_observations WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )?)
            })
            .unwrap()
        };
        assert_eq!((reward(&obs_id), reward(&other)), (Some(true), None));
        let updated_q: f64 = db
            .with(|c| {
                Ok(c.query_row(
                    "SELECT q_value FROM rl_policy WHERE intent_key = 'desktop' AND tool = 'open'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert!(
            updated_q > 0.0,
            "delayed positive feedback should raise Q: {updated_q}"
        );
        // Re-applying on already reviewed observation is idempotent (returns None).
        assert_eq!(
            rl_apply_user_signal(&db, "chat", "thanks again").unwrap(),
            None
        );
        note_reply(&db, "chat", None);
        assert_eq!(
            rl_apply_user_signal(&db, "chat", "that's wrong").unwrap(),
            None,
            "an answer without tools teaches nothing"
        );
    }

    #[test]
    fn only_a_statement_about_the_result_is_feedback() {
        for t in [
            "thanks",
            "Thanks, that worked!",
            "perfect",
            "it worked",
            "ye sahi hai",
            "काम हो गया",
            "धन्यवाद भाई",
            "nice",
            "thank you so much",
        ] {
            assert_eq!(feedback_signal(t), Some(true), "{t}");
        }
        for t in [
            "it didn't work",
            "that's wrong",
            "wrong",
            "ye galat hai",
            "नहीं हुआ",
            "काम नहीं किया",
            "it failed",
            "still broken",
            "not working",
        ] {
            assert_eq!(feedback_signal(t), Some(false), "{t}");
        }
        for t in [
            "Has the upload worked?",
            "has it worked",
            "did that work",
            "काम हो गया क्या",
            "kaam ho gaya kya",
            "क्या सही है",
            "what went wrong",
            "delete the failed downloads",
            "find a nice restaurant near me",
            "open the wrong answers list",
            "",
            "fix the upload",
        ] {
            assert_eq!(feedback_signal(t), None, "{t}");
        }
    }
}
