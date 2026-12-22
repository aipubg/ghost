//! Durable orchestration checkpoints, at-least-once inter-agent communication bus,
//! structured agent execution records, idempotency journal, and verified strategy memory.
//!
//! An operation intent is committed BEFORE an external effect. If the process dies
//! between the effect and its receipt, recovery marks the intent uncertain. Such
//! operations must be reconciled using the external system's idempotency key or
//! evidence; this module deliberately does not claim exactly-once external effects.
use super::db::Db;
use anyhow::{bail, Context, Result};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};

pub const MAX_BUS_HOPS: u32 = 8;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunSnapshot {
    pub id: String,
    pub objective: String,
    pub status: String,
    pub plan_json: String,
    pub revision: i64,
    pub created_ms: i64,
    pub updated_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub id: String,
    pub run_id: String,
    pub node_id: String,
    pub sender: String,
    pub recipient: String,
    pub correlation_id: String,
    pub kind: String,
    pub payload_json: String,
    pub created_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentExecutionRecord {
    pub id: String,
    pub run_id: String,
    pub job_id: String,
    pub manager_id: Option<String>,
    pub role: String,
    pub objective: String,
    pub model: String,
    pub status: String, // "verified" | "rejected" | "uncertain" | "failed" | "running"
    pub provenance: String, // "verified" | "unverified_assumption"
    pub findings_summary: String,
    pub actions_json: String,
    pub artifacts_json: String,
    pub evidence_json: String,
    pub error: String,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub duration_ms: u64,
    pub updated_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StrategyRecord {
    pub id: String,
    pub signature: String,
    pub complexity: String,
    pub domain: String,
    pub job_count: usize,
    pub manager_count: usize,
    pub winning_models_json: String,
    pub tools_json: String,
    pub summary: String,
    pub success: bool,
    pub duration_ms: u64,
    pub updated_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperationDecision {
    Execute,
    Completed(String),
    /// Already in flight or interrupted: reconcile, never blindly execute again.
    Uncertain,
}

pub fn ensure_tables(db: &Db) -> Result<()> {
    db.with(|c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS orchestration_runs (
                id TEXT PRIMARY KEY, objective TEXT NOT NULL, status TEXT NOT NULL,
                plan_json TEXT NOT NULL, revision INTEGER NOT NULL DEFAULT 0,
                created_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS orchestration_events (
                id TEXT PRIMARY KEY, run_id TEXT NOT NULL, node_id TEXT NOT NULL,
                sender TEXT NOT NULL, recipient TEXT NOT NULL, correlation_id TEXT NOT NULL,
                kind TEXT NOT NULL, payload_json TEXT NOT NULL, created_ms INTEGER NOT NULL,
                acknowledged_ms INTEGER
             );
             CREATE INDEX IF NOT EXISTS orchestration_events_pending
                ON orchestration_events(run_id, recipient, acknowledged_ms, created_ms);
             CREATE TABLE IF NOT EXISTS orchestration_operations (
                run_id TEXT NOT NULL, op_id TEXT NOT NULL, input_json TEXT NOT NULL,
                status TEXT NOT NULL CHECK(status IN ('pending','completed','uncertain')),
                result_json TEXT, created_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL,
                PRIMARY KEY(run_id, op_id)
             );
             CREATE TABLE IF NOT EXISTS orchestration_agent_records (
                id TEXT PRIMARY KEY,
                run_id TEXT NOT NULL,
                job_id TEXT NOT NULL,
                manager_id TEXT,
                role TEXT NOT NULL,
                objective TEXT NOT NULL,
                model TEXT NOT NULL,
                status TEXT NOT NULL,
                provenance TEXT NOT NULL,
                findings_summary TEXT NOT NULL,
                actions_json TEXT NOT NULL,
                artifacts_json TEXT NOT NULL,
                evidence_json TEXT NOT NULL,
                error TEXT NOT NULL,
                tokens_in INTEGER NOT NULL DEFAULT 0,
                tokens_out INTEGER NOT NULL DEFAULT 0,
                duration_ms INTEGER NOT NULL DEFAULT 0,
                updated_ms INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS orchestration_agent_records_run
                ON orchestration_agent_records(run_id, updated_ms);
             CREATE TABLE IF NOT EXISTS orchestration_strategies (
                id TEXT PRIMARY KEY,
                signature TEXT NOT NULL,
                complexity TEXT NOT NULL,
                domain TEXT NOT NULL,
                job_count INTEGER NOT NULL,
                manager_count INTEGER NOT NULL,
                winning_models_json TEXT NOT NULL,
                tools_json TEXT NOT NULL,
                summary TEXT NOT NULL,
                success INTEGER NOT NULL,
                duration_ms INTEGER NOT NULL,
                updated_ms INTEGER NOT NULL
             );",
        )?;
        Ok(())
    })
}

fn validate_json(value: &str) -> Result<()> {
    serde_json::from_str::<serde_json::Value>(value).context("invalid orchestration JSON")?;
    Ok(())
}

pub fn create_run(db: &Db, id: &str, objective: &str, plan_json: &str) -> Result<RunSnapshot> {
    ensure_tables(db)?;
    if id.trim().is_empty() || objective.trim().is_empty() {
        bail!("run ID and objective are required");
    }
    validate_json(plan_json)?;
    let now = chrono::Utc::now().timestamp_millis();
    db.with(|c| {
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("INSERT INTO orchestration_runs (id,objective,status,plan_json,revision,created_ms,updated_ms)
            VALUES (?1,?2,'queued',?3,0,?4,?4)", params![id, objective, plan_json, now])?;
        tx.execute("INSERT INTO orchestration_events
            (id,run_id,node_id,sender,recipient,correlation_id,kind,payload_json,created_ms)
            VALUES (?1,?2,'','orchestrator','monitor',?2,'run_created',?3,?4)",
            params![format!("{id}:revision:0"), id, serde_json::json!({"status":"queued","revision":0}).to_string(), now])?;
        tx.commit()?;
        Ok(())
    })?;
    Ok(RunSnapshot {
        id: id.into(),
        objective: objective.into(),
        status: "queued".into(),
        plan_json: plan_json.into(),
        revision: 0,
        created_ms: now,
        updated_ms: now,
    })
}

/// Leave nothing of a run behind (a private conversation that is finished).
pub fn forget_run(db: &Db, id: &str) -> Result<()> {
    ensure_tables(db)?;
    db.with(|c| {
        let tx = c.transaction()?;
        for (table, column) in [
            ("orchestration_runs", "id"),
            ("orchestration_events", "run_id"),
            ("orchestration_operations", "run_id"),
            ("orchestration_agent_records", "run_id"),
            ("orchestration_strategies", "id"),
        ] {
            tx.execute(&format!("DELETE FROM {table} WHERE {column} = ?1"), [id])?;
        }
        tx.commit()?;
        Ok(())
    })
}

pub fn load_run(db: &Db, id: &str) -> Result<Option<RunSnapshot>> {
    ensure_tables(db)?;
    db.with(|c| Ok(c.query_row(
        "SELECT id,objective,status,plan_json,revision,created_ms,updated_ms FROM orchestration_runs WHERE id=?1",
        [id], snapshot_row).optional()?))
}

fn snapshot_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RunSnapshot> {
    Ok(RunSnapshot {
        id: row.get(0)?,
        objective: row.get(1)?,
        status: row.get(2)?,
        plan_json: row.get(3)?,
        revision: row.get(4)?,
        created_ms: row.get(5)?,
        updated_ms: row.get(6)?,
    })
}

/// Compare-and-swap the full graph snapshot and publish its state event atomically.
/// A stale manager cannot overwrite a newer checkpoint.
pub fn save_run(
    db: &Db,
    id: &str,
    expected_revision: i64,
    status: &str,
    plan_json: &str,
) -> Result<i64> {
    ensure_tables(db)?;
    validate_json(plan_json)?;
    if status.trim().is_empty() {
        bail!("run status is required");
    }
    let next = expected_revision
        .checked_add(1)
        .context("revision overflow")?;
    let now = chrono::Utc::now().timestamp_millis();
    db.with(|c| {
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE orchestration_runs SET status=?1,plan_json=?2,revision=?3,updated_ms=?4
            WHERE id=?5 AND revision=?6",
            params![status, plan_json, next, now, id, expected_revision],
        )?;
        if changed != 1 {
            bail!("orchestration revision conflict or missing run: {id}");
        }
        tx.execute(
            "INSERT INTO orchestration_events
            (id,run_id,node_id,sender,recipient,correlation_id,kind,payload_json,created_ms)
            VALUES (?1,?2,'','orchestrator','monitor',?2,'checkpoint',?3,?4)",
            params![
                format!("{id}:revision:{next}"),
                id,
                serde_json::json!({"status":status,"revision":next}).to_string(),
                now
            ],
        )?;
        tx.commit()?;
        Ok(next)
    })
}

/// Return false for an identical redelivery; reject reuse of an ID for new content.
pub fn append_event(db: &Db, event: &Event) -> Result<bool> {
    ensure_tables(db)?;
    validate_json(&event.payload_json)?;
    if [
        &event.id,
        &event.run_id,
        &event.sender,
        &event.recipient,
        &event.correlation_id,
        &event.kind,
    ]
    .iter()
    .any(|v| v.trim().is_empty())
    {
        bail!("event identity, routing and correlation fields are required");
    }
    // Check optional hop limit encoded in payload_json to prevent communication loops.
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&event.payload_json) {
        if let Some(hops) = v.get("hop_count").and_then(|x| x.as_u64()) {
            if hops > MAX_BUS_HOPS as u64 {
                bail!(
                    "communication bus hop limit ({MAX_BUS_HOPS}) exceeded for correlation {}",
                    event.correlation_id
                );
            }
        }
    }
    let now = if event.created_ms == 0 {
        chrono::Utc::now().timestamp_millis()
    } else {
        event.created_ms
    };
    db.with(|c| {
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM orchestration_runs WHERE id=?1)", [&event.run_id], |r| r.get(0))?;
        if !exists { bail!("event references missing run {}", event.run_id); }
        let inserted = tx.execute("INSERT INTO orchestration_events
            (id,run_id,node_id,sender,recipient,correlation_id,kind,payload_json,created_ms)
            VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9) ON CONFLICT(id) DO NOTHING",
            params![event.id,event.run_id,event.node_id,event.sender,event.recipient,event.correlation_id,event.kind,event.payload_json,now])?;
        if inserted == 0 {
            let same: bool = tx.query_row("SELECT run_id=?2 AND node_id=?3 AND sender=?4 AND recipient=?5
                AND correlation_id=?6 AND kind=?7 AND payload_json=?8 FROM orchestration_events WHERE id=?1",
                params![event.id,event.run_id,event.node_id,event.sender,event.recipient,event.correlation_id,event.kind,event.payload_json], |r| r.get(0))?;
            if !same { bail!("event ID reused for different content: {}", event.id); }
        }
        tx.commit()?;
        Ok(inserted == 1)
    })
}

/// Publish a typed inter-agent communication message on the bus safely.
pub fn publish_message(
    db: &Db,
    run_id: &str,
    node_id: &str,
    sender: &str,
    recipient: &str,
    correlation_id: &str,
    kind: &str,
    payload: &serde_json::Value,
    msg_id_suffix: &str,
) -> Result<bool> {
    let e = Event {
        id: format!("{run_id}:{kind}:{msg_id_suffix}"),
        run_id: run_id.to_owned(),
        node_id: node_id.to_owned(),
        sender: sender.to_owned(),
        recipient: recipient.to_owned(),
        correlation_id: correlation_id.to_owned(),
        kind: kind.to_owned(),
        payload_json: payload.to_string(),
        created_ms: chrono::Utc::now().timestamp_millis(),
    };
    append_event(db, &e)
}

/// Messages remain available after delivery until the addressed recipient acknowledges.
pub fn pending_events(db: &Db, run_id: &str, recipient: &str, limit: usize) -> Result<Vec<Event>> {
    ensure_tables(db)?;
    db.with(|c| {
        let mut stmt = c.prepare(
            "SELECT id,run_id,node_id,sender,recipient,correlation_id,kind,payload_json,created_ms
            FROM orchestration_events WHERE run_id=?1 AND recipient=?2 AND acknowledged_ms IS NULL
            ORDER BY created_ms,rowid LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![run_id, recipient, limit.min(1000) as i64], |r| {
            Ok(Event {
                id: r.get(0)?,
                run_id: r.get(1)?,
                node_id: r.get(2)?,
                sender: r.get(3)?,
                recipient: r.get(4)?,
                correlation_id: r.get(5)?,
                kind: r.get(6)?,
                payload_json: r.get(7)?,
                created_ms: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    })
}

pub fn list_run_events(db: &Db, run_id: &str, limit: usize) -> Result<Vec<Event>> {
    ensure_tables(db)?;
    db.with(|c| {
        let mut stmt = c.prepare(
            "SELECT id,run_id,node_id,sender,recipient,correlation_id,kind,payload_json,created_ms
            FROM orchestration_events WHERE run_id=?1 ORDER BY created_ms DESC, rowid DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![run_id, limit.min(200) as i64], |r| {
            Ok(Event {
                id: r.get(0)?,
                run_id: r.get(1)?,
                node_id: r.get(2)?,
                sender: r.get(3)?,
                recipient: r.get(4)?,
                correlation_id: r.get(5)?,
                kind: r.get(6)?,
                payload_json: r.get(7)?,
                created_ms: r.get(8)?,
            })
        })?;
        let mut v = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        v.reverse();
        Ok(v)
    })
}

pub fn ack_event(db: &Db, id: &str, recipient: &str) -> Result<bool> {
    ensure_tables(db)?;
    db.with(|c| {
        Ok(c.execute(
            "UPDATE orchestration_events SET acknowledged_ms=?1
        WHERE id=?2 AND recipient=?3 AND acknowledged_ms IS NULL",
            params![chrono::Utc::now().timestamp_millis(), id, recipient],
        )? == 1)
    })
}

/// Consume and acknowledge pending messages targeted to `recipient` within `run_id`,
/// returning a compact scoped summary without forwarding the entire global bus.
pub fn consume_for_recipient(
    db: &Db,
    run_id: &str,
    recipient: &str,
    max_chars: usize,
) -> Result<String> {
    let msgs = pending_events(db, run_id, recipient, 20)?;
    if msgs.is_empty() {
        return Ok(String::new());
    }
    let mut lines = Vec::new();
    let mut chars = 0usize;
    for m in msgs {
        let body = if m.payload_json.len() > 400 {
            format!("{}…", super::text::truncate_chars(&m.payload_json, 400))
        } else {
            m.payload_json.clone()
        };
        let line = format!(
            "[{} from {} | node={} | corr={}] {}",
            m.kind, m.sender, m.node_id, m.correlation_id, body
        );
        if chars + line.len() > max_chars {
            break;
        }
        chars += line.len();
        lines.push(line);
        let _ = ack_event(db, &m.id, recipient);
    }
    Ok(lines.join("\n"))
}

pub fn upsert_agent_record(db: &Db, rec: &AgentExecutionRecord) -> Result<()> {
    ensure_tables(db)?;
    db.with(|c| {
        c.execute(
            "INSERT INTO orchestration_agent_records
            (id,run_id,job_id,manager_id,role,objective,model,status,provenance,findings_summary,
             actions_json,artifacts_json,evidence_json,error,tokens_in,tokens_out,duration_ms,updated_ms)
            VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)
            ON CONFLICT(id) DO UPDATE SET
                model=excluded.model, status=excluded.status, provenance=excluded.provenance,
                findings_summary=excluded.findings_summary, actions_json=excluded.actions_json,
                artifacts_json=excluded.artifacts_json, evidence_json=excluded.evidence_json,
                error=excluded.error, tokens_in=excluded.tokens_in, tokens_out=excluded.tokens_out,
                duration_ms=excluded.duration_ms, updated_ms=excluded.updated_ms",
            params![
                rec.id, rec.run_id, rec.job_id, rec.manager_id,
                super::shield::redact(&rec.role),
                super::shield::redact(&rec.objective),
                rec.model, rec.status, rec.provenance,
                super::text::preview(&super::shield::redact(&rec.findings_summary), 2500),
                rec.actions_json, rec.artifacts_json, rec.evidence_json,
                super::text::preview(&super::shield::redact(&rec.error), 500),
                rec.tokens_in as i64, rec.tokens_out as i64, rec.duration_ms as i64,
                rec.updated_ms
            ],
        )?;
        Ok(())
    })
}

pub fn list_agent_records(db: &Db, run_id: &str) -> Result<Vec<AgentExecutionRecord>> {
    ensure_tables(db)?;
    db.with(|c| {
        let mut st = c.prepare(
            "SELECT id,run_id,job_id,manager_id,role,objective,model,status,provenance,findings_summary,
                    actions_json,artifacts_json,evidence_json,error,tokens_in,tokens_out,duration_ms,updated_ms
             FROM orchestration_agent_records WHERE run_id=?1 ORDER BY updated_ms DESC",
        )?;
        let rows = st.query_map([run_id], |r| {
            Ok(AgentExecutionRecord {
                id: r.get(0)?,
                run_id: r.get(1)?,
                job_id: r.get(2)?,
                manager_id: r.get(3)?,
                role: r.get(4)?,
                objective: r.get(5)?,
                model: r.get(6)?,
                status: r.get(7)?,
                provenance: r.get(8)?,
                findings_summary: r.get(9)?,
                actions_json: r.get(10)?,
                artifacts_json: r.get(11)?,
                evidence_json: r.get(12)?,
                error: r.get(13)?,
                tokens_in: r.get::<_, i64>(14)? as u64,
                tokens_out: r.get::<_, i64>(15)? as u64,
                duration_ms: r.get::<_, i64>(16)? as u64,
                updated_ms: r.get(17)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    })
}

/// Record verified or unsuccessful orchestration strategy metadata for future planning reuse
/// (never auto-modifies system code).
pub fn record_strategy_outcome(db: &Db, s: &StrategyRecord) -> Result<()> {
    ensure_tables(db)?;
    db.with(|c| {
        c.execute(
            "INSERT OR REPLACE INTO orchestration_strategies
            (id,signature,complexity,domain,job_count,manager_count,winning_models_json,tools_json,summary,success,duration_ms,updated_ms)
            VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![
                s.id,
                super::text::preview(&s.signature, 200),
                s.complexity,
                s.domain,
                s.job_count as i64,
                s.manager_count as i64,
                s.winning_models_json,
                s.tools_json,
                super::text::preview(&super::shield::redact(&s.summary), 600),
                i64::from(s.success),
                s.duration_ms as i64,
                s.updated_ms,
            ],
        )?;
        c.execute(
            "DELETE FROM orchestration_strategies WHERE id NOT IN (SELECT id FROM orchestration_strategies ORDER BY updated_ms DESC LIMIT 200)",
            [],
        )?;
        Ok(())
    })
}

pub fn relevant_strategy_hints(db: &Db, objective: &str, limit: usize) -> String {
    if ensure_tables(db).is_err() {
        return String::new();
    }
    let terms: std::collections::HashSet<String> =
        super::memory::query_terms(objective).into_iter().collect();
    if terms.is_empty() {
        return String::new();
    }
    let rows = db.with(|c| {
        let mut st = c.prepare(
            "SELECT signature,complexity,domain,job_count,winning_models_json,tools_json,summary,success,duration_ms
             FROM orchestration_strategies ORDER BY updated_ms DESC LIMIT 80",
        )?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, i64>(7)? != 0,
                r.get::<_, i64>(8)?,
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }).unwrap_or_default();

    let mut scored: Vec<(usize, String)> = rows
        .into_iter()
        .filter_map(|(sig, comp, dom, jobs, models, tools, sum, ok, ms)| {
            let sig_terms: std::collections::HashSet<String> = super::memory::query_terms(&sig).into_iter().collect();
            let overlap = terms.intersection(&sig_terms).count();
            if overlap == 0 {
                return None;
            }
            let tag = if ok { "PROVEN" } else { "AVOID_PITFALL" };
            Some((
                overlap * 10 + usize::from(ok),
                format!(
                    "- [{tag}] ({comp}/{dom}, {jobs} jobs, {ms}ms) models={models} tools={tools}: {sum}"
                ),
            ))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    let picked: Vec<String> = scored.into_iter().take(limit).map(|(_, s)| s).collect();
    if picked.is_empty() {
        String::new()
    } else {
        format!(
            "## Prior Verified Orchestration Strategies\n{}\n",
            picked.join("\n")
        )
    }
}

/// Atomically reserve an effect. Use a stable operation ID and pass it to external
/// APIs that support idempotency. A changed input with the same ID is an error.
pub fn begin_operation(
    db: &Db,
    run_id: &str,
    op_id: &str,
    input_json: &str,
) -> Result<OperationDecision> {
    ensure_tables(db)?;
    validate_json(input_json)?;
    if op_id.trim().is_empty() {
        bail!("operation ID is required");
    }
    let now = chrono::Utc::now().timestamp_millis();
    db.with(|c| {
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM orchestration_runs WHERE id=?1)", [run_id], |r| r.get(0))?;
        if !exists { bail!("operation references missing run {run_id}"); }
        let inserted = tx.execute("INSERT INTO orchestration_operations
            (run_id,op_id,input_json,status,created_ms,updated_ms) VALUES (?1,?2,?3,'pending',?4,?4)
            ON CONFLICT(run_id,op_id) DO NOTHING",params![run_id,op_id,input_json,now])?;
        let decision = if inserted == 1 { OperationDecision::Execute } else {
            let (original,status,result): (String,String,Option<String>) = tx.query_row(
                "SELECT input_json,status,result_json FROM orchestration_operations WHERE run_id=?1 AND op_id=?2",
                params![run_id,op_id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
            if original != input_json { bail!("operation ID reused for different input: {op_id}"); }
            if status == "completed" { OperationDecision::Completed(result.context("completed operation has no receipt")?) }
            else { OperationDecision::Uncertain }
        };
        tx.commit()?;
        Ok(decision)
    })
}

/// Persist a known receipt (also usable after explicit reconciliation of uncertainty).
pub fn finish_operation(db: &Db, run_id: &str, op_id: &str, result_json: &str) -> Result<()> {
    ensure_tables(db)?;
    validate_json(result_json)?;
    db.with(|c| {
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let prior: Option<(String,Option<String>)> = tx.query_row(
            "SELECT status,result_json FROM orchestration_operations WHERE run_id=?1 AND op_id=?2",
            params![run_id,op_id], |r| Ok((r.get(0)?,r.get(1)?))).optional()?;
        match prior {
            None => bail!("operation has no committed intent: {op_id}"),
            Some((status,result)) if status == "completed" => {
                if result.as_deref() != Some(result_json) { bail!("operation receipt conflict: {op_id}"); }
            }
            Some(_) => {
                tx.execute("UPDATE orchestration_operations SET status='completed',result_json=?1,updated_ms=?2
                    WHERE run_id=?3 AND op_id=?4",params![result_json,chrono::Utc::now().timestamp_millis(),run_id,op_id])?;
            }
        }
        tx.commit()?;
        Ok(())
    })
}

/// Drop the intent of an operation that failed without taking effect, so that it may be
/// tried again. One that was already left unresolved stays.
pub fn abandon_operation(db: &Db, run_id: &str, op_id: &str) -> Result<()> {
    ensure_tables(db)?;
    db.with(|c| {
        c.execute(
            "DELETE FROM orchestration_operations WHERE run_id=?1 AND op_id=?2 AND status='pending'",
            params![run_id, op_id],
        )?;
        Ok(())
    })
}

/// Call only after taking exclusive run ownership and establishing that the old
/// worker is stopped. Preserves completed work and quarantines ambiguous effects.
pub fn recover_run(db: &Db, run_id: &str) -> Result<usize> {
    ensure_tables(db)?;
    db.with(|c| {
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = chrono::Utc::now().timestamp_millis();
        let count = tx.execute(
            "UPDATE orchestration_operations SET status='uncertain',updated_ms=?1
            WHERE run_id=?2 AND status='pending'",
            params![now, run_id],
        )?;
        tx.commit()?;
        Ok(count)
    })
}

#[cfg(test)]
pub fn list_recoverable(db: &Db, limit: usize) -> Result<Vec<RunSnapshot>> {
    ensure_tables(db)?;
    db.with(|c| {
        let mut stmt = c.prepare(
            "SELECT id,objective,status,plan_json,revision,created_ms,updated_ms
            FROM orchestration_runs WHERE status NOT IN ('complete','completed','failed','cancelled')
            ORDER BY updated_ms DESC, id LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit.min(1000) as i64], snapshot_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    })
}

pub fn list_recent_runs(db: &Db, limit: usize) -> Result<Vec<RunSnapshot>> {
    ensure_tables(db)?;
    db.with(|c| {
        let mut stmt = c.prepare(
            "SELECT id,objective,status,plan_json,revision,created_ms,updated_ms
            FROM orchestration_runs ORDER BY updated_ms DESC, id LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit.min(200) as i64], snapshot_row)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn db() -> Db {
        let db = Db::in_memory().unwrap();
        create_run(&db, "run", "objective", r#"{"nodes":[]}"#).unwrap();
        db
    }
    #[test]
    fn stale_manager_cannot_overwrite_checkpoint_or_publish_event() {
        let db = db();
        assert_eq!(
            save_run(
                &db,
                "run",
                0,
                "running",
                r#"{"nodes":[{"id":"a","state":"verified"}]}"#
            )
            .unwrap(),
            1
        );
        assert!(save_run(&db, "run", 0, "completed", "{}").is_err());
        let saved = load_run(&db, "run").unwrap().unwrap();
        assert_eq!(saved.revision, 1);
        assert_eq!(saved.status, "running");
        assert!(saved.plan_json.contains("verified"));
        assert_eq!(pending_events(&db, "run", "monitor", 100).unwrap().len(), 2);
        assert!(create_run(&db, "run", "overwrite", "{}").is_err());
    }
    #[test]
    fn outbox_redelivers_until_ack_and_rejects_conflicting_duplicate() {
        let db = db();
        let mut e = Event {
            id: "assignment-1".into(),
            run_id: "run".into(),
            node_id: "a".into(),
            sender: "manager".into(),
            recipient: "worker".into(),
            correlation_id: "run:a:1".into(),
            kind: "assignment".into(),
            payload_json: "{}".into(),
            created_ms: 0,
        };
        assert!(append_event(&db, &e).unwrap());
        assert!(!append_event(&db, &e).unwrap());
        assert_eq!(pending_events(&db, "run", "worker", 5).unwrap().len(), 1);
        assert_eq!(pending_events(&db, "run", "worker", 5).unwrap().len(), 1);
        assert!(!ack_event(&db, &e.id, "wrong-worker").unwrap());
        assert!(ack_event(&db, &e.id, "worker").unwrap());
        assert!(pending_events(&db, "run", "worker", 5).unwrap().is_empty());
        e.payload_json = "[]".into();
        assert!(append_event(&db, &e).is_err());
    }
    #[test]
    fn hop_guard_prevents_communication_loops_and_strategy_memory_filters() {
        let db = db();
        let e = Event {
            id: "loop-1".into(),
            run_id: "run".into(),
            node_id: "a".into(),
            sender: "worker".into(),
            recipient: "manager".into(),
            correlation_id: "corr".into(),
            kind: "error_notice".into(),
            payload_json: serde_json::json!({"hop_count": MAX_BUS_HOPS + 1}).to_string(),
            created_ms: 0,
        };
        assert!(append_event(&db, &e).is_err());
        record_strategy_outcome(
            &db,
            &StrategyRecord {
                id: "s1".into(),
                signature: "build rust microservice api tests".into(),
                complexity: "moderate".into(),
                domain: "coding".into(),
                job_count: 3,
                manager_count: 1,
                winning_models_json: "[\"nvidia:nemotron\"]".into(),
                tools_json: "[\"read_file\",\"run_shell\"]".into(),
                summary: "Parallel coder + cargo test verifier succeeded".into(),
                success: true,
                duration_ms: 1200,
                updated_ms: 1000,
            },
        )
        .unwrap();
        let hints = relevant_strategy_hints(&db, "build rust api server", 3);
        assert!(hints.contains("PROVEN"));
    }
    #[test]
    fn duplicate_effects_are_not_reissued_and_recovery_preserves_receipts() {
        let db = db();
        assert_eq!(
            begin_operation(&db, "run", "write", "{}").unwrap(),
            OperationDecision::Execute
        );
        assert_eq!(
            begin_operation(&db, "run", "write", "{}").unwrap(),
            OperationDecision::Uncertain
        );
        finish_operation(&db, "run", "write", r#"{"version":1}"#).unwrap();
        assert_eq!(
            begin_operation(&db, "run", "write", "{}").unwrap(),
            OperationDecision::Completed(r#"{"version":1}"#.into())
        );
        assert!(begin_operation(&db, "run", "write", "[]").is_err());
        assert!(finish_operation(&db, "run", "write", "{}").is_err());
        begin_operation(&db, "run", "email", "{}").unwrap();
        assert_eq!(recover_run(&db, "run").unwrap(), 1);
        assert_eq!(recover_run(&db, "run").unwrap(), 0);
        assert_eq!(
            begin_operation(&db, "run", "email", "{}").unwrap(),
            OperationDecision::Uncertain
        );
        finish_operation(&db, "run", "email", r#"{"reconciled":true}"#).unwrap();
    }
    #[test]
    fn competing_managers_only_one_revision_commits() {
        let db = std::sync::Arc::new(db());
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
        let handles: Vec<_> = (0..2)
            .map(|i| {
                let db = db.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    save_run(&db, "run", 0, "running", &format!("{{\"manager\":{i}}}")).is_ok()
                })
            })
            .collect();
        barrier.wait();
        let count = handles
            .into_iter()
            .filter_map(|h| h.join().ok())
            .filter(|ok| *ok)
            .count();
        assert_eq!(count, 1);
    }
    #[test]
    fn checkpoints_outbox_and_uncertain_effects_survive_reopen() {
        let path = std::env::temp_dir().join(format!(
            "ghost-orchestration-{}.sqlite",
            uuid::Uuid::new_v4()
        ));
        {
            let db = Db::open(&path).unwrap();
            create_run(&db, "run", "objective", "{}").unwrap();
            save_run(&db, "run", 0, "running", r#"{"verified":["a"]}"#).unwrap();
            begin_operation(&db, "run", "send", "{}").unwrap();
        }
        {
            let db = Db::open(&path).unwrap();
            assert_eq!(load_run(&db, "run").unwrap().unwrap().revision, 1);
            assert_eq!(pending_events(&db, "run", "monitor", 100).unwrap().len(), 2);
            assert_eq!(recover_run(&db, "run").unwrap(), 1);
            assert_eq!(
                begin_operation(&db, "run", "send", "{}").unwrap(),
                OperationDecision::Uncertain
            );
            assert_eq!(list_recoverable(&db, 10).unwrap().len(), 1);
            save_run(&db, "run", 1, "completed", "{}").unwrap();
            assert!(list_recoverable(&db, 10).unwrap().is_empty());
        }
        let _ = std::fs::remove_file(path);
    }
}
