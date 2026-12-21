//! Background task queue with leases (GhostDots Store DNA) and URL monitors
//! (GhostFuse Monitor DNA).
//!
//! A worker claims one task inside a transaction and receives a random lease.
//! Every write afterwards checks the lease, so a run whose lease expired or was
//! revoked can't overwrite newer state. Expired leases are marked interrupted
//! with a note to review side effects before retrying. Recurring tasks get a
//! `next_run_at` when they finish.

use anyhow::{bail, Result};
use regex::Regex;
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use super::db::Db;
use super::text::{normalize, sha256_hex, unix_ms};

pub const DEFAULT_LEASE_MS: i64 = 15 * 60 * 1000;

/// A recurring task that fails this often in a row stops and asks the user.
pub const MAX_FAILURES: i64 = 5;

/// First pause after a failure; doubles with each further one in a row.
const FIRST_PAUSE_MS: i64 = 30_000;

/// When a recurring task runs again after `failures` in a row (0 = it just succeeded).
fn next_run(now: i64, interval_secs: i64, failures: i64) -> i64 {
    let pause = if failures == 0 {
        0
    } else {
        FIRST_PAUSE_MS << (failures - 1).clamp(0, 6)
    };
    now + (interval_secs * 1000).max(pause)
}

static WORKER_TOKEN: once_cell::sync::Lazy<String> =
    once_cell::sync::Lazy::new(|| uuid::Uuid::new_v4().simple().to_string()[..8].to_owned());

fn worker_prefix() -> String {
    format!("w:{}:{}:", std::process::id(), *WORKER_TOKEN)
}

#[cfg(windows)]
fn is_pid_alive(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
        let _ = CloseHandle(handle);
        ok
    }
}

#[cfg(not(windows))]
fn is_pid_alive(_pid: u32) -> bool {
    true
}

fn is_lease_live(lease: Option<&str>, lease_until: Option<i64>, now: i64) -> bool {
    let Some(until) = lease_until else {
        return false;
    };
    if until <= now {
        return false;
    }
    let Some(l) = lease else {
        return false;
    };
    if let Some(rest) = l.strip_prefix("w:") {
        let mut parts = rest.splitn(3, ':');
        if let (Some(pid_s), Some(tok), Some(_)) = (parts.next(), parts.next(), parts.next()) {
            if let Ok(pid) = pid_s.parse::<u32>() {
                if pid == std::process::id() {
                    return tok == *WORKER_TOKEN;
                }
                return is_pid_alive(pid);
            }
        }
    }
    // Unexpired non-prefixed leases may belong to another external test/worker; do not steal them.
    true
}

#[derive(Debug, Clone, Serialize)]
pub struct Task {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub prompt: String,
    pub status: String,
    pub interval_secs: Option<i64>,
    pub next_run_at: Option<i64>,
    /// Every run so far.
    pub attempts: i64,
    /// Failed runs in a row since the last success.
    pub failures: i64,
    pub result: Option<String>,
    pub error: Option<String>,
    pub state: String,
}

#[derive(Debug, Clone)]
pub struct Claim {
    pub task: Task,
    pub lease: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Condition {
    Change,
    Contains,
    PriceBelow,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Monitor {
    pub url: String,
    pub condition: Condition,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub last_hash: Option<String>,
    #[serde(default)]
    pub matched: bool,
}

fn row_task(r: &Row) -> rusqlite::Result<Task> {
    Ok(Task {
        id: r.get("id")?,
        kind: r.get("kind")?,
        title: r.get("title")?,
        prompt: r.get("prompt")?,
        status: r.get("status")?,
        interval_secs: r.get("interval_secs")?,
        next_run_at: r.get("next_run_at")?,
        attempts: r.get("attempts")?,
        failures: r.get("failures")?,
        result: r.get("result")?,
        error: r.get("error")?,
        state: r.get("state")?,
    })
}

pub fn create_at(
    db: &Db,
    kind: &str,
    title: &str,
    prompt: &str,
    interval_secs: Option<i64>,
    state: &str,
    next_run_at: Option<i64>,
) -> Result<Task> {
    if let Some(i) = interval_secs {
        if i < 60 {
            bail!("recurring tasks must run at most once a minute");
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = unix_ms();
    db.with(|c| {
        c.execute(
            "INSERT INTO tasks (id, kind, title, prompt, status, interval_secs, next_run_at, state, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, 'queued', ?5, ?6, ?7, ?8, ?8)",
            params![id, kind, title, prompt, interval_secs, next_run_at, state, now],
        )?;
        event(c, &id, None, "Queued.")?;
        Ok(())
    })?;
    get(db, &id)?.ok_or_else(|| anyhow::anyhow!("task vanished"))
}

pub fn create(
    db: &Db,
    kind: &str,
    title: &str,
    prompt: &str,
    interval_secs: Option<i64>,
    state: &str,
) -> Result<Task> {
    create_at(db, kind, title, prompt, interval_secs, state, None)
}

pub fn get(db: &Db, id: &str) -> Result<Option<Task>> {
    db.with(|c| {
        Ok(
            c.query_row("SELECT * FROM tasks WHERE id = ?1", [id], row_task)
                .optional()?,
        )
    })
}

pub fn list(db: &Db, limit: usize) -> Result<Vec<Task>> {
    db.with(|c| {
        let mut st = c.prepare("SELECT * FROM tasks ORDER BY created_at DESC LIMIT ?1")?;
        let rows = st.query_map([limit as i64], row_task)?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })
}

fn event(
    c: &rusqlite::Connection,
    task_id: &str,
    lease: Option<&str>,
    text: &str,
) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO task_events (task_id, lease, ts, text) VALUES (?1, ?2, ?3, ?4)",
        params![task_id, lease, unix_ms(), text],
    )?;
    Ok(())
}

#[allow(dead_code)]
pub fn events(db: &Db, task_id: &str) -> Result<Vec<String>> {
    db.with(|c| {
        let mut st = c.prepare("SELECT text FROM task_events WHERE task_id = ?1 ORDER BY id")?;
        let rows = st.query_map([task_id], |r| r.get(0))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })
}

/// Claim the oldest due task. Running tasks whose lease expired are interrupted first.
pub fn claim(db: &Db, now: i64, lease_ms: i64) -> Result<Option<Claim>> {
    db.with(|c| {
        let tx = c.transaction()?;
        let expired: Vec<(String, Option<String>, Option<i64>, i64)> = {
            let mut st = tx.prepare("SELECT id, lease, interval_secs, failures FROM tasks WHERE status = 'running' AND lease_until <= ?1")?;
            let rows = st.query_map([now], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        for (id, lease, interval, failures) in expired {
            let failures = failures + 1;
            let stop = interval.is_some() && failures >= MAX_FAILURES;
            let next = interval.filter(|_| !stop).map(|i| next_run(now, i, failures));
            tx.execute(
                "UPDATE tasks SET status = ?4, lease = NULL, lease_until = NULL, next_run_at = ?2, failures = ?5, \
                 error = 'Worker lease expired. Review completed effects before retrying.', updated_at = ?3 WHERE id = ?1",
                params![id, next, now, if stop { "blocked" } else { "interrupted" }, failures],
            )?;
            event(&tx, &id, lease.as_deref(), "Worker lease expired. Review completed effects before retrying.")?;
        }
        let task = tx
            .query_row(
                "SELECT * FROM tasks WHERE (status = 'queued' AND (next_run_at IS NULL OR next_run_at <= ?1)) \
                 OR (status IN ('completed', 'failed', 'interrupted') AND next_run_at IS NOT NULL AND next_run_at <= ?1) \
                 ORDER BY COALESCE(next_run_at, created_at) LIMIT 1",
                [now],
                row_task,
            )
            .optional()?;
        let Some(mut task) = task else {
            tx.commit()?;
            return Ok(None);
        };
        let lease = format!("{}{}", worker_prefix(), uuid::Uuid::new_v4().simple());
        tx.execute(
            "UPDATE tasks SET status = 'running', lease = ?2, lease_until = ?3, attempts = attempts + 1, \
             next_run_at = NULL, error = NULL, updated_at = ?4 WHERE id = ?1",
            params![task.id, lease, now + lease_ms, now],
        )?;
        event(&tx, &task.id, Some(&lease), "Started.")?;
        tx.commit()?;
        task.status = "running".into();
        task.attempts += 1;
        Ok(Some(Claim { task, lease }))
    })
}

pub fn owns(db: &Db, claim: &Claim) -> Result<bool> {
    db.with(|c| {
        let lease: Option<Option<String>> = c
            .query_row(
                "SELECT lease FROM tasks WHERE id = ?1 AND status = 'running' AND lease_until > ?2",
                params![claim.task.id, unix_ms()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(lease.flatten().as_deref() == Some(claim.lease.as_str()))
    })
}

/// Extend an active claim's lease deadline so long-running tasks don't expire mid-flight.
pub fn renew_lease(db: &Db, claim: &Claim, lease_ms: i64) -> Result<bool> {
    let now = unix_ms();
    db.with(|c| {
        let n = c.execute(
            "UPDATE tasks SET lease_until = ?3, updated_at = ?4 \
             WHERE id = ?1 AND lease = ?2 AND status = 'running' AND lease_until > ?4",
            params![claim.task.id, claim.lease, now + lease_ms, now],
        )?;
        Ok(n > 0)
    })
}

/// On startup, recover any `running` tasks whose lease expired or whose owning worker process died.
/// Active valid leases held by live workers are left untouched.
pub fn recover_orphaned(db: &Db, now: i64) -> Result<usize> {
    db.with(|c| {
        let tx = c.transaction()?;
        let candidates: Vec<(String, Option<String>, Option<i64>, Option<i64>)> = {
            let mut st = tx.prepare(
                "SELECT id, lease, lease_until, interval_secs FROM tasks WHERE status = 'running'",
            )?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        let mut recovered = 0usize;
        for (id, lease, lease_until, interval) in candidates {
            if is_lease_live(lease.as_deref(), lease_until, now) {
                continue;
            }
            let next = interval.map(|i| now + i * 1000);
            tx.execute(
                "UPDATE tasks SET status = 'interrupted', lease = NULL, lease_until = NULL, next_run_at = ?2, \
                 error = 'Interrupted by previous shutdown. Review completed effects before retrying.', updated_at = ?3 WHERE id = ?1",
                params![id, next, now],
            )?;
            event(&tx, &id, lease.as_deref(), "Recovered orphaned running task on startup.")?;
            recovered += 1;
        }
        tx.commit()?;
        Ok(recovered)
    })
}

/// Mark running tasks owned by THIS worker `interrupted` during graceful app shutdown.
pub fn interrupt_all_running(db: &Db) -> Result<usize> {
    let now = unix_ms();
    let own_pattern = format!("{}%", worker_prefix());
    db.with(|c| {
        let tx = c.transaction()?;
        let own: Vec<(String, Option<String>, Option<i64>)> = {
            let mut st = tx.prepare(
                "SELECT id, lease, interval_secs FROM tasks WHERE status = 'running' AND lease LIKE ?1",
            )?;
            let rows = st.query_map([&own_pattern], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        let count = own.len();
        for (id, lease, interval) in own {
            let next = interval.map(|i| now + i * 1000);
            tx.execute(
                "UPDATE tasks SET status = 'interrupted', lease = NULL, lease_until = NULL, next_run_at = ?2, \
                 error = 'Interrupted by graceful shutdown. Review completed effects before retrying.', updated_at = ?3 WHERE id = ?1",
                params![id, next, now],
            )?;
            event(&tx, &id, lease.as_deref(), "Interrupted by graceful shutdown.")?;
        }
        tx.commit()?;
        Ok(count)
    })
}

fn settle(
    db: &Db,
    claim: &Claim,
    status: &str,
    result: Option<&str>,
    error: Option<&str>,
    state: Option<&str>,
) -> Result<bool> {
    settle_with(db, claim, status, result, error, state, |_| Ok(()))
}

/// Finish a run and, in the same transaction, do `also` (e.g. save its notice),
/// so a crash can never keep one without the other.
pub fn finish_and(
    db: &Db,
    claim: &Claim,
    result: &str,
    state: Option<&str>,
    also: impl FnOnce(&rusqlite::Connection) -> Result<()>,
) -> Result<bool> {
    settle_with(db, claim, "completed", Some(result), None, state, also)
}

fn settle_with(
    db: &Db,
    claim: &Claim,
    status: &str,
    result: Option<&str>,
    error: Option<&str>,
    state: Option<&str>,
    also: impl FnOnce(&rusqlite::Connection) -> Result<()>,
) -> Result<bool> {
    let now = unix_ms();
    db.with(|c| {
        let tx = c.transaction()?;
        let row: Option<(i64, Option<i64>)> = tx
            .query_row("SELECT failures, interval_secs FROM tasks WHERE id = ?1", [&claim.task.id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let Some((before, interval)) = row else { return Ok(false) };
        // Being stopped is nobody's failure; running out of time is.
        let counted = matches!(status, "failed" | "timed_out");
        let failures = match status {
            "completed" => 0,
            _ if counted => before + 1,
            _ => before,
        };
        let stop = counted && interval.is_some() && failures >= MAX_FAILURES;
        let stored = match status {
            _ if stop => "blocked",
            "timed_out" => "interrupted",
            s => s,
        };
        let error = match error {
            Some(e) if stop => Some(format!("Stopped after {failures} failures in a row. Last one: {e}")),
            e => e.map(str::to_owned),
        };
        // The schedule and the task's own state are kept, so it can simply go on later.
        let next = interval.filter(|_| !stop).map(|i| next_run(now, i, if counted { failures } else { 0 }));
        let changed = tx.execute(
            "UPDATE tasks SET status = ?3, lease = NULL, lease_until = NULL, result = COALESCE(?4, result), error = ?5, \
             state = COALESCE(?6, state), next_run_at = ?8, failures = ?9, \
             updated_at = ?7 WHERE id = ?1 AND lease = ?2 AND status = 'running' AND lease_until > ?7",
            params![claim.task.id, claim.lease, stored, result, error, state, now, next, failures],
        )?;
        if changed > 0 {
            let note = match stored {
                "completed" => "Run completed.".to_owned(),
                _ => format!("Run {stored}: {}", error.as_deref().unwrap_or("")),
            };
            event(&tx, &claim.task.id, Some(&claim.lease), &note)?;
            also(&*tx)?;
        }
        tx.commit()?;
        Ok(changed > 0)
    })
}

pub fn finish(db: &Db, claim: &Claim, result: &str, state: Option<&str>) -> Result<bool> {
    settle(db, claim, "completed", Some(result), None, state)
}

pub fn finish_final(db: &Db, claim: &Claim, result: &str, state: Option<&str>) -> Result<bool> {
    stop_final(db, claim, "completed", result, state)
}

pub fn stop_final(
    db: &Db,
    claim: &Claim,
    status: &str,
    result: &str,
    state: Option<&str>,
) -> Result<bool> {
    if !matches!(status, "completed" | "blocked" | "interrupted") {
        bail!("invalid terminal task status");
    }
    let now = unix_ms();
    db.with(|c| {
        let tx = c.transaction()?;
        let changed = tx.execute(
            "UPDATE tasks SET status = ?6, lease = NULL, lease_until = NULL, interval_secs = NULL, \
             next_run_at = NULL, result = COALESCE(?3, result), error = NULL, \
             state = COALESCE(?4, state), updated_at = ?5 WHERE id = ?1 AND lease = ?2 AND status = 'running' AND lease_until > ?5",
            params![claim.task.id, claim.lease, result, state, now, status],
        )?;
        if changed > 0 {
            event(&tx, &claim.task.id, Some(&claim.lease), &format!("Run {status}."))?;
        }
        tx.commit()?;
        Ok(changed > 0)
    })
}

pub fn fail(db: &Db, claim: &Claim, error: &str) -> Result<bool> {
    settle(db, claim, "failed", None, Some(error), None)
}

pub fn fail_with_state(db: &Db, claim: &Claim, error: &str, state: Option<&str>) -> Result<bool> {
    settle(db, claim, "failed", None, Some(error), state)
}

/// It did not reach its goal, but what it did get is worth keeping.
pub fn fail_with_result(db: &Db, claim: &Claim, error: &str, result: &str) -> Result<bool> {
    settle(db, claim, "failed", Some(result), Some(error), None)
}

/// Stopped from outside (the user, or Ghost closing).
pub fn interrupt(db: &Db, claim: &Claim, reason: &str) -> Result<bool> {
    settle(db, claim, "interrupted", None, Some(reason), None)
}

/// Ran out of time: a failure like any other.
pub fn time_out(db: &Db, claim: &Claim, reason: &str) -> Result<bool> {
    settle(db, claim, "timed_out", None, Some(reason), None)
}

pub fn cancel(db: &Db, id_prefix: &str) -> Result<Option<Task>> {
    let prefix = id_prefix.trim();
    if prefix.len() < 4 {
        bail!("give at least the first 4 characters of the task id");
    }
    let matches: Vec<String> = db.with(|c| {
        let mut st =
            c.prepare("SELECT id FROM tasks WHERE id LIKE ?1 AND status != 'cancelled'")?;
        let rows = st.query_map([format!("{prefix}%")], |r| r.get(0))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })?;
    match matches.as_slice() {
        [] => Ok(None),
        [id] => {
            db.with(|c| {
                c.execute(
                    "UPDATE tasks SET status = 'cancelled', lease = NULL, lease_until = NULL, next_run_at = NULL, updated_at = ?2 WHERE id = ?1",
                    params![id, unix_ms()],
                )?;
                event(c, id, None, "Cancelled.")?;
                Ok(())
            })?;
            super::questions::close_for(db, id);
            get(db, id)
        }
        _ => bail!(
            "{} tasks start with {prefix:?}; give more characters",
            matches.len()
        ),
    }
}

// ── Monitors ─────────────────────────────────────────────────────────────────

#[derive(Debug, PartialEq)]
pub struct Check {
    pub matched: bool,
    /// True only when the condition newly became true (edge-triggered).
    pub notify: bool,
    pub summary: String,
}

/// How pages are turned into text. A stored fingerprint of another kind is not compared: the page
/// did not change, Ghost's reading of it did.
const READER: &str = "r2:";

/// "₹50,000", "Rs. 1,299" or "1299" as a number.
pub fn amount(s: &str) -> Option<f64> {
    let digits: String = s
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit() || matches!(c, '.' | ','))
        .filter(|c| *c != ',')
        .collect();
    digits.trim_end_matches('.').parse().ok()
}

/// Evaluate a monitor against freshly fetched page text and update its state.
pub fn evaluate(monitor: &mut Monitor, page_text: &str) -> Check {
    let text = normalize(page_text);
    let hash = format!(
        "{READER}{}",
        sha256_hex(without_relative_times(&text).as_bytes())
    );
    let before = monitor.last_hash.take().filter(|h| h.starts_with(READER));
    let wanted = normalize(&monitor.value);
    let matched = match monitor.condition {
        Condition::Change => before.as_ref().is_some_and(|h| *h != hash),
        Condition::Contains => !wanted.is_empty() && text.contains(&wanted),
        Condition::PriceBelow => monitor
            .value
            .trim()
            .parse::<f64>()
            .ok()
            .is_some_and(|limit| item_prices(&text, limit).into_iter().any(|p| p < limit)),
    };
    let notify = match monitor.condition {
        Condition::Change => matched,
        _ => matched && !monitor.matched,
    };
    let summary = match (&monitor.condition, matched) {
        (Condition::Change, true) => format!("{} changed.", monitor.url),
        (Condition::Change, false) if before.is_none() => {
            format!("Started watching {}.", monitor.url)
        }
        (Condition::Change, false) => format!("No change on {}.", monitor.url),
        (Condition::Contains, true) => {
            format!("{} now contains \"{}\".", monitor.url, monitor.value)
        }
        (Condition::Contains, false) => format!(
            "{} does not contain \"{}\" yet.",
            monitor.url, monitor.value
        ),
        (Condition::PriceBelow, true) => {
            let limit = monitor.value.trim().parse().unwrap_or(f64::MAX);
            let low = item_prices(&text, limit)
                .into_iter()
                .fold(f64::MAX, f64::min);
            format!(
                "Price below {} on {} (lowest seen {low}).",
                monitor.value, monitor.url
            )
        }
        (Condition::PriceBelow, false) => {
            format!("No price below {} on {} yet.", monitor.value, monitor.url)
        }
    };
    monitor.last_hash = Some(hash);
    monitor.matched = matched;
    Check {
        matched,
        notify,
        summary,
    }
}

/// Prices written with a currency marker: ₹1,299 / Rs. 499 / $12.50 / 12.50 USD.
#[cfg(test)]
pub fn prices(text: &str) -> Vec<f64> {
    price_re()
        .captures_iter(text)
        .filter_map(|c| c.get(1).or_else(|| c.get(2)))
        .filter_map(|m| m.as_str().replace(',', "").parse::<f64>().ok())
        .collect()
}

fn price_re() -> Regex {
    Regex::new(
        r"(?i)(?:₹|rs\.?|inr|\$|usd|€|eur|£|gbp)\s*([0-9][0-9,]*(?:\.[0-9]+)?)|([0-9][0-9,]*(?:\.[0-9]+)?)\s*(?:₹|rs\.?|inr|usd|eur|gbp)\b",
    )
    .expect("price regex")
}

/// The prices that can be the item's own. Delivery, instalments, savings and cashback are written
/// the same way, and "₹99 delivery" is not a phone for less than 50,000.
fn item_prices(text: &str, limit: f64) -> Vec<f64> {
    // Whole words: "48,999 offers available" and "48,999 delivery by tomorrow" are the price itself.
    const AFTER: [&str; 11] = [
        "/mo",
        "/month",
        "/ month",
        "per month",
        "a month",
        "p.m",
        "off",
        "cashback",
        "discount",
        "delivery fee",
        "shipping",
    ];
    const BEFORE: [&str; 15] = [
        "save",
        "save:",
        "emi",
        "emi:",
        "emi from",
        "emi starts at",
        "cashback of",
        "discount of",
        "delivery:",
        "delivery fee",
        "delivery charge",
        "shipping:",
        "up to",
        "upto",
        "+",
    ];
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let re = price_re();
    re.captures_iter(text)
        .filter_map(|c| {
            let whole = c.get(0)?;
            let value = amount(c.get(1).or_else(|| c.get(2))?.as_str())?;
            let after = text[whole.end()..].trim_start();
            let before = text[..whole.start()].trim_end();
            let other = AFTER.iter().any(|w| {
                after
                    .strip_prefix(w)
                    .is_some_and(|rest| !word(rest.chars().next()))
            }) || BEFORE.iter().any(|w| {
                before
                    .strip_suffix(w)
                    .is_some_and(|rest| !word(rest.chars().next_back()))
            });
            // Three quarters off in one step is another thing's price, not this one's.
            (!other && (limit == f64::MAX || value >= limit * 0.25)).then_some(value)
        })
        .collect()
}

/// Strip "5 minutes ago"-style fragments so they don't count as a change.
fn without_relative_times(text: &str) -> String {
    let re =
        Regex::new(r"(?i)\b\d+\s*(?:sec|second|min|minute|hour|hr|day)s?\s+ago\b|\bjust now\b")
            .expect("time regex");
    re.replace_all(text, "").into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lease_lifecycle() {
        let db = Db::in_memory().unwrap();
        let t = create(&db, "agent", "Digest", "Summarize news", Some(3600), "{}").unwrap();
        let now = unix_ms();
        let claim = claim(&db, now, 1000)
            .unwrap()
            .expect("queued task is claimable");
        assert_eq!(claim.task.id, t.id);
        assert!(owns(&db, &claim).unwrap());
        assert!(
            super::claim(&db, now, 1000).unwrap().is_none(),
            "running task is not claimed twice"
        );

        // Lease expires: next claim interrupts it and a stale finish is rejected.
        let later = now + 5_000;
        assert!(super::claim(&db, later, 1000).unwrap().is_none());
        let after = get(&db, &t.id).unwrap().unwrap();
        assert_eq!(after.status, "interrupted");
        assert!(after.error.unwrap().contains("Review completed effects"));
        assert!(
            !finish(&db, &claim, "late result", None).unwrap(),
            "stale lease cannot finish"
        );

        // Recurring: interrupted task is due again after its interval.
        let due = super::claim(&db, later + 3_600_000 + 1, 1000)
            .unwrap()
            .expect("recurring task due");
        assert!(finish(&db, &due, "done", None).unwrap());
        let done = get(&db, &t.id).unwrap().unwrap();
        assert_eq!(done.status, "completed");
        assert!(done.next_run_at.is_some());
        assert_eq!(done.attempts, 2);
        assert!(events(&db, &t.id)
            .unwrap()
            .iter()
            .any(|e| e == "Run completed."));
    }

    fn due(db: &Db, id: &str) -> Claim {
        db.with(|c| {
            Ok(c.execute(
                "UPDATE tasks SET next_run_at = 0 WHERE id = ?1 AND next_run_at IS NOT NULL",
                [id],
            )?)
        })
        .unwrap();
        super::claim(db, unix_ms(), 60_000).unwrap().expect("due")
    }

    #[test]
    fn success_never_slows_a_task_and_only_failures_in_a_row_stop_it() {
        let db = Db::in_memory().unwrap();
        let state = r#"{"seen":[1]}"#;
        let t = create(&db, "feed", "News", "u", Some(60), state).unwrap();
        let pause = |db: &Db| {
            let t = get(db, &t.id).unwrap().unwrap();
            t.next_run_at.map(|n| (n - unix_ms() + 500) / 1000)
        };
        for _ in 0..12 {
            assert!(finish(&db, &due(&db, &t.id), "ok", None).unwrap());
        }
        assert_eq!(pause(&db), Some(60), "a task that works keeps its pace");
        for _ in 0..4 {
            fail(&db, &due(&db, &t.id), "down").unwrap();
        }
        let four = get(&db, &t.id).unwrap().unwrap();
        assert_eq!(
            (four.status.as_str(), four.failures),
            ("failed", 4),
            "twelve good runs do not count against it"
        );
        assert_eq!(pause(&db), Some(240), "30, 60, 120, 240 seconds");
        finish(&db, &due(&db, &t.id), "ok again", None).unwrap();
        assert_eq!(get(&db, &t.id).unwrap().unwrap().failures, 0);
        interrupt(&db, &due(&db, &t.id), "Ghost closed").unwrap();
        assert_eq!(
            get(&db, &t.id).unwrap().unwrap().failures,
            0,
            "being stopped is not failing"
        );
        // Every way of failing counts the same.
        fail(&db, &due(&db, &t.id), "a").unwrap();
        fail_with_state(&db, &due(&db, &t.id), "b", None).unwrap();
        time_out(&db, &due(&db, &t.id), "c").unwrap();
        fail_with_result(&db, &due(&db, &t.id), "d", "half").unwrap();
        fail(&db, &due(&db, &t.id), "e").unwrap();
        let end = get(&db, &t.id).unwrap().unwrap();
        assert_eq!(end.status, "blocked");
        assert!(
            end.next_run_at.is_none()
                && end
                    .error
                    .unwrap()
                    .contains("5 failures in a row. Last one: e")
        );
        assert_eq!(
            (end.interval_secs, end.state.as_str(), end.result.as_deref()),
            (Some(60), state, Some("half")),
            "nothing of the task is lost"
        );
        assert!(super::claim(&db, unix_ms() + 10_000_000, 1000)
            .unwrap()
            .is_none());
        // The user says to go on.
        let q = super::super::questions::park(&db, &t.id, "It failed 5 times. Try again?").unwrap();
        super::super::questions::answer(&db, &q, "yes").unwrap();
        let again = get(&db, &t.id).unwrap().unwrap();
        assert_eq!((again.status.as_str(), again.failures), ("queued", 0));
    }

    #[test]
    fn cancel_by_prefix() {
        let db = Db::in_memory().unwrap();
        let t = create(&db, "agent", "x", "y", None, "{}").unwrap();
        assert!(cancel(&db, "ab").is_err());
        let c = cancel(&db, &t.id[..8]).unwrap().unwrap();
        assert_eq!(c.status, "cancelled");
        assert!(claim(&db, unix_ms(), 1000).unwrap().is_none());
    }

    #[test]
    fn expired_lease_and_blocked_autopilot_are_not_success() {
        let db = Db::in_memory().unwrap();
        let task = create(&db, "autopilot", "test", "objective", Some(60), "{}").unwrap();
        let claim = claim(&db, unix_ms(), 60_000).unwrap().unwrap();
        assert!(owns(&db, &claim).unwrap());
        assert!(stop_final(&db, &claim, "blocked", "needs input", Some("{}")).unwrap());
        let stopped = get(&db, &task.id).unwrap().unwrap();
        assert_eq!(stopped.status, "blocked");
        assert!(stopped.next_run_at.is_none());
        assert!(!finish_final(&db, &claim, "late success", None).unwrap());
        let task = create(&db, "agent", "expired", "objective", None, "{}").unwrap();
        let expired = super::claim(&db, unix_ms() - 1000, 1).unwrap().unwrap();
        assert_eq!(expired.task.id, task.id);
        assert!(!owns(&db, &expired).unwrap());
        assert!(!finish_final(&db, &expired, "stale completion", None).unwrap());
    }

    #[test]
    fn monitors_are_edge_triggered() {
        let mut m = Monitor {
            url: "https://shop.example/x".into(),
            condition: Condition::Contains,
            value: "In  Stock".into(),
            last_hash: None,
            matched: false,
        };
        assert!(!evaluate(&mut m, "Sold out").notify);
        assert!(evaluate(&mut m, "Now in stock!").notify);
        assert!(
            !evaluate(&mut m, "Now in stock!").notify,
            "already matched: no repeat alert"
        );

        let mut c = Monitor {
            url: "u".into(),
            condition: Condition::Change,
            value: String::new(),
            last_hash: None,
            matched: false,
        };
        assert!(
            !evaluate(&mut c, "Hello, updated 5 minutes ago").matched,
            "first check is a baseline"
        );
        assert!(
            !evaluate(&mut c, "Hello, updated 7 minutes ago").matched,
            "relative times ignored"
        );
        assert!(evaluate(&mut c, "Hello there").matched);

        let mut p = Monitor {
            url: "u".into(),
            condition: Condition::PriceBelow,
            value: "1000".into(),
            last_hash: None,
            matched: false,
        };
        assert!(!evaluate(&mut p, "Now ₹1,299 only").matched);
        assert!(evaluate(&mut p, "Deal: Rs. 899").notify);
        assert_eq!(prices("$12.50 and 40 USD"), vec![12.5, 40.0]);
    }

    #[test]
    fn a_watch_does_not_cry_wolf() {
        let mut p = Monitor {
            url: "u".into(),
            condition: Condition::PriceBelow,
            value: "50000".into(),
            last_hash: None,
            matched: false,
        };
        let page = "Phone X ₹54,999 Save ₹5,000 EMI from ₹2,667/month ₹99 delivery ₹20,000 off on exchange case ₹499";
        assert!(
            !evaluate(&mut p, page).matched,
            "delivery, instalments, savings and accessories are not the phone's price"
        );
        let check = evaluate(&mut p, &page.replace("₹54,999", "₹48,999 offers available"));
        assert!(
            check.notify && check.summary.contains("48999"),
            "{}",
            check.summary
        );
        assert_eq!(
            (amount("₹50,000"), amount("Rs. 1,299.50"), amount("cheap")),
            (Some(50000.0), Some(1299.5), None)
        );

        // A fingerprint from an older way of reading pages is a new baseline, not a change.
        let mut c = Monitor {
            url: "u".into(),
            condition: Condition::Change,
            value: String::new(),
            last_hash: Some("ab12".into()),
            matched: false,
        };
        assert!(!evaluate(&mut c, "Hello").notify && !evaluate(&mut c, "Hello").notify);
        assert!(evaluate(&mut c, "Bye").notify);
    }

    #[test]
    fn lease_renewal_and_orphan_recovery_work() {
        let db = Db::in_memory().unwrap();
        let t1 = create(&db, "agent", "long job", "run", None, "{}").unwrap();
        let t2 = create(&db, "agent", "recurring job", "poll", Some(60), "{}").unwrap();
        let now = unix_ms();
        let c1 = super::claim(&db, now, 10_000).unwrap().unwrap();
        let c2 = super::claim(&db, now, 10_000).unwrap().unwrap();
        assert_eq!(c1.task.id, t1.id);
        assert_eq!(c2.task.id, t2.id);

        // Renew active lease extends deadline.
        assert!(renew_lease(&db, &c1, 60_000).unwrap());
        let lease_until: i64 = db
            .with(|c| {
                Ok(c.query_row(
                    "SELECT lease_until FROM tasks WHERE id = ?1",
                    [&t1.id],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert!(lease_until > now + 20_000);
        assert!(owns(&db, &c1).unwrap());

        // Orphan recovery must NOT touch live leases (our own or another worker's future lease),
        // only expired leases or dead worker PIDs.
        let t_other = create(&db, "agent", "other live worker", "run", None, "{}").unwrap();
        let t_dead = create(&db, "agent", "dead orphan", "poll", Some(60), "{}").unwrap();
        db.with(|c| {
            c.execute(
                "UPDATE tasks SET status = 'running', lease = 'other-live-lease', lease_until = ?2 WHERE id = ?1",
                params![&t_other.id, now + 120_000],
            )?;
            c.execute(
                "UPDATE tasks SET status = 'running', lease = 'expired-lease', lease_until = ?2 WHERE id = ?1",
                params![&t_dead.id, now - 100],
            )?;
            Ok(())
        })
        .unwrap();

        let recovered = recover_orphaned(&db, now + 500).unwrap();
        assert_eq!(recovered, 1);
        assert_eq!(get(&db, &t_dead.id).unwrap().unwrap().status, "interrupted");
        assert!(get(&db, &t_dead.id).unwrap().unwrap().next_run_at.is_some());
        assert_eq!(get(&db, &t_other.id).unwrap().unwrap().status, "running");
        assert_eq!(get(&db, &t1.id).unwrap().unwrap().status, "running");

        // Graceful shutdown interrupts only this worker's running leases, leaving other live workers untouched.
        let interrupted = interrupt_all_running(&db).unwrap();
        assert_eq!(interrupted, 2);
        let a1 = get(&db, &t1.id).unwrap().unwrap();
        let a2 = get(&db, &t2.id).unwrap().unwrap();
        assert_eq!(a1.status, "interrupted");
        assert!(a1.next_run_at.is_none());
        assert_eq!(a2.status, "interrupted");
        assert!(a2.next_run_at.is_some());
        assert_eq!(get(&db, &t_other.id).unwrap().unwrap().status, "running");

        // Stale claim cannot renew or finish after interruption.
        assert!(!renew_lease(&db, &c1, 60_000).unwrap());
        assert!(!finish(&db, &c1, "late", None).unwrap());
    }
}
