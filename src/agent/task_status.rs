//! Unified task/status reconciliation across all stores.
//!
//! Queries the tasks table, board cards, orchestration runs, and run handles
//! to produce a single status answer for any task/run id. Gemini should call
//! this before answering "what is the background agent doing?".

use anyhow::Result;
use rusqlite::OptionalExtension;
use serde::Serialize;

use super::db::Db;

/// Unified view of a task/run across every store.
#[derive(Debug, Clone, Serialize)]
pub struct UnifiedStatus {
    pub id: String,
    /// Status from the tasks table (queued, running, completed, blocked, interrupted, cancelled).
    pub task_status: Option<String>,
    /// Status from the board_cards table (running, done, partial, needs_user, failed, ...).
    pub board_status: Option<String>,
    /// Status from orchestration_runs table.
    pub orchestration_status: Option<String>,
    /// Status from the runs table.
    pub run_status: Option<String>,
    /// Single best-guess status string.
    pub unified: String,
    /// Human-readable summary.
    pub summary: String,
}

/// Query all stores and return a unified status for any task or run id.
pub fn task_status(db: &Db, id: &str) -> Result<UnifiedStatus> {
    let id = id.to_owned();

    // ── tasks table ──
    let task_status: Option<String> =
        query_optional_status(db, "SELECT status FROM tasks WHERE id = ?1", &[&id])?;

    // ── board_cards table ──
    let board_status: Option<String> =
        query_optional_status(db, "SELECT status FROM board_cards WHERE id = ?1", &[&id])?;

    // ── orchestration_runs table ──
    let orchestration_status: Option<String> = query_optional_status(
        db,
        "SELECT status FROM orchestration_runs WHERE id = ?1",
        &[&id],
    )?;

    // ── runs table ──
    let run_status: Option<String> =
        query_optional_status(db, "SELECT status FROM runs WHERE id = ?1", &[&id])?;

    let unified = pick_unified(
        &task_status,
        &board_status,
        &orchestration_status,
        &run_status,
    );
    let summary = summarize(
        &task_status,
        &board_status,
        &orchestration_status,
        &run_status,
    );

    Ok(UnifiedStatus {
        id,
        task_status,
        board_status,
        orchestration_status,
        run_status,
        unified,
        summary,
    })
}

/// Run a query that may target a table that doesn't exist yet (ensure_tables not yet called).
/// Returns None if the table is missing, instead of propagating a rusqlite error.
fn query_optional_status(
    db: &Db,
    sql: &str,
    params: &[&dyn rusqlite::ToSql],
) -> Result<Option<String>> {
    db.with(|c| {
        match c
            .query_row(sql, params, |r| r.get::<_, String>(0))
            .optional()
        {
            Ok(opt) => Ok(opt),
            Err(e) if e.to_string().contains("no such table") => Ok(None),
            Err(e) => Err(e.into()),
        }
    })
}

/// Pick the most informative status from the stores.
fn pick_unified(
    task: &Option<String>,
    board: &Option<String>,
    orchestration: &Option<String>,
    run: &Option<String>,
) -> String {
    // Board cards have the most granular turn-level status.
    if let Some(b) = board {
        match b.as_str() {
            "needs_user" => return format!("waiting for user (board: {b})"),
            "done" => return format!("done (board: {b})"),
            "partial" => return format!("partial (board: {b})"),
            "running" => return format!("running (board: {b})"),
            "failed" => return format!("failed (board: {b})"),
            "interrupted" => return format!("interrupted (board: {b})"),
            "cancelled" => return format!("cancelled (board: {b})"),
            "closed" => return format!("closed (board: {b})"),
            _ => {}
        }
    }
    // Tasks table is the durable background-task record.
    if let Some(t) = task {
        match t.as_str() {
            "queued" => return format!("queued (task: {t})"),
            "running" => return format!("running (task: {t})"),
            "completed" => return format!("completed (task: {t})"),
            "blocked" => return format!("blocked (task: {t})"),
            "interrupted" => return format!("interrupted (task: {t})"),
            "cancelled" => return format!("cancelled (task: {t})"),
            _ => {}
        }
    }
    // Orchestration runs.
    if let Some(o) = orchestration {
        return format!("{o} (orchestration)");
    }
    if let Some(r) = run {
        return format!("{r} (runs)");
    }
    "unknown".to_owned()
}

fn summarize(
    task: &Option<String>,
    board: &Option<String>,
    orchestration: &Option<String>,
    run: &Option<String>,
) -> String {
    let mut parts = Vec::new();
    if let Some(t) = task {
        parts.push(format!("tasks: {t}"));
    }
    if let Some(b) = board {
        parts.push(format!("board: {b}"));
    }
    if let Some(o) = orchestration {
        parts.push(format!("orchestration: {o}"));
    }
    if let Some(r) = run {
        parts.push(format!("runs: {r}"));
    }
    if parts.is_empty() {
        "no record found in any store".to_owned()
    } else {
        parts.join("; ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_unified_prefers_board() {
        assert_eq!(
            pick_unified(&None, &Some("done".to_owned()), &None, &None),
            "done (board: done)"
        );
        assert_eq!(
            pick_unified(
                &Some("queued".to_owned()),
                &Some("running".to_owned()),
                &None,
                &None
            ),
            "running (board: running)"
        );
    }

    #[test]
    fn pick_unified_falls_back_to_task() {
        assert_eq!(
            pick_unified(&Some("queued".to_owned()), &None, &None, &None),
            "queued (task: queued)"
        );
    }

    #[test]
    fn pick_unified_unknown_when_empty() {
        assert_eq!(pick_unified(&None, &None, &None, &None), "unknown");
    }
}
