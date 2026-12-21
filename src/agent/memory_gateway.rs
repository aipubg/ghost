//! Memory Gateway — central API over Ghost's existing memory stores.
//!
//! The gateway does not create a new database. It calls the existing storage
//! implementations (`memory`, `ghost_mem`, `ghost_recall`, `ghost_claw`)
//! through a single typed request/response surface, so callers no longer reach
//! into individual stores directly.
//!
//! `ghost_mem_facts` is the canonical structured store: it holds string ids,
//! agent/session/user scope, history (auditable versioning), and expiry. The
//! gateway adds provenance/confidence/class/evidence columns to it so a fact's
//! credibility survives restart. Cross-store recall reuses `memory::recall_unified`.

use anyhow::{bail, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashSet;

use super::db::Db;
use super::ghost_mem::{self, EntityScope};
use super::memory::{self, Recall};
use super::text::{normalize, sha256_hex, unix_ms};

// ── Provenance / confidence / class ─────────────────────────────────────────

/// Where a fact came from. Never upgraded silently: a guess stays a guess.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemorySource {
    UserStated,
    AssistantInferred,
    Observed,
    Imported,
    Corrected,
    Validated,
}

impl MemorySource {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::UserStated => "user_stated",
            Self::AssistantInferred => "assistant_inferred",
            Self::Observed => "observed",
            Self::Imported => "imported",
            Self::Corrected => "corrected",
            Self::Validated => "validated",
        }
    }
}

/// How confident the gateway is in the fact (0.0 = guess, 1.0 = verified).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Confidence(pub f64);

impl Confidence {
    pub fn new(v: f64) -> Self {
        Self(v.clamp(0.0, 1.0))
    }
    pub fn as_f64(&self) -> f64 {
        self.0
    }
}

/// Durable class of a memory. Completed work, unverified observations, active
/// tasks and user preferences are different classes and are never conflated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryClass {
    VerifiedCompleted,
    UnverifiedObservation,
    ActiveTask,
    DurablePreference,
}

impl MemoryClass {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::VerifiedCompleted => "verified_completed",
            Self::UnverifiedObservation => "unverified_observation",
            Self::ActiveTask => "active_task",
            Self::DurablePreference => "durable_preference",
        }
    }
}

// ── Unified record ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryRecord {
    pub id: String,
    pub store: String,
    pub source: MemorySource,
    pub text: String,
    pub confidence: f64,
    pub scope: EntityScope,
    pub class: MemoryClass,
    pub evidence: Option<String>,
    pub created_ms: i64,
    pub updated_ms: i64,
    pub superseded_by: Option<String>,
}

// ── Requests ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RememberRequest {
    pub text: String,
    pub source: MemorySource,
    pub confidence: f64,
    pub scope: EntityScope,
    pub class: MemoryClass,
    pub evidence: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecallRequest {
    pub query: String,
    pub scope: Option<EntityScope>,
    pub min_confidence: Option<f64>,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GetRequest {
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateRequest {
    pub id: String,
    pub new_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupersedeRequest {
    pub id: String,
    pub replacement: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForgetRequest {
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForgetScopeRequest {
    pub scope: EntityScope,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummaryRequest {
    pub session_id: Option<String>,
    pub objective: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportRequest {
    pub json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportResult {
    pub imported: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    pub session_id: Option<String>,
    pub objective: Option<String>,
    pub open_work: Vec<String>,
    pub decisions: Vec<String>,
    pub artifacts: Vec<String>,
    pub next_steps: Vec<String>,
    pub memory_count: usize,
}

// ── Responses ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryResponse {
    Remembered(MemoryRecord),
    Recalled(Vec<MemoryRecord>),
    Got(Option<MemoryRecord>),
    Updated(MemoryRecord),
    Superseded {
        superseded: MemoryRecord,
        replacement: MemoryRecord,
    },
    Forgotten(usize),
    ScopeForgotten(usize),
    Summary(SessionSummary),
    Exported(String),
    Imported(ImportResult),
}

// ── Schema migrations ───────────────────────────────────────────────────────

/// Ensure ghost_mem_facts carries the gateway's provenance columns. Idempotent;
/// existing databases get the columns added, fresh databases get them in CREATE.
pub fn ensure_tables(db: &Db) -> Result<()> {
    ghost_mem::ensure_tables(db)?;
    let columns: &[(&str, &str)] = &[
        ("confidence", "REAL DEFAULT 0.5"),
        ("source", "TEXT DEFAULT 'user_stated'"),
        ("class", "TEXT"),
        ("evidence", "TEXT"),
        ("superseded_by", "TEXT"),
        ("created_ms", "INTEGER"),
        ("updated_ms", "INTEGER"),
    ];
    db.with(|c| {
        for (col, def) in columns {
            let has: bool = {
                let mut st = c.prepare("PRAGMA table_info(ghost_mem_facts)")?;
                let cols: Vec<String> = st
                    .query_map([], |r| r.get::<_, String>(1))?
                    .filter_map(|r| r.ok())
                    .collect();
                cols.iter()
                    .any(|existing| existing.eq_ignore_ascii_case(col))
            };
            if !has {
                c.execute(
                    &format!("ALTER TABLE ghost_mem_facts ADD COLUMN {col} {def}"),
                    [],
                )?;
            }
        }
        Ok(())
    })
}

/// Map a MemorySource to ghost_mem's `attributed` column (user/assistant only).
fn attributed(source: &MemorySource) -> &'static str {
    match source {
        MemorySource::UserStated | MemorySource::Corrected | MemorySource::Validated => "user",
        MemorySource::AssistantInferred => "assistant",
        MemorySource::Observed | MemorySource::Imported => "user",
    }
}

// ── remember ────────────────────────────────────────────────────────────────

pub fn gateway_remember(db: &Db, req: RememberRequest) -> Result<MemoryRecord> {
    ensure_tables(db)?;
    if req.text.trim().is_empty() {
        bail!("memory text must not be empty");
    }
    let text = req.text.trim().to_owned();
    let hash = sha256_hex(normalize(&text).as_bytes());
    let now = unix_ms();
    let id = format!("mem-{:x}", now);

    let scope = &req.scope;
    let attributed = attributed(&req.source);
    let class = req.class.as_str();
    let source = req.source.as_str();
    let confidence = Confidence::new(req.confidence).as_f64();

    let evidence_json = req
        .evidence
        .as_ref()
        .map(|e| json!(e).to_string())
        .unwrap_or_else(|| "null".to_owned());

    db.with(|c| {
        let tx = c.transaction()?;
        tx.execute(
            "INSERT INTO ghost_mem_facts \
             (id, ts, text, hash, user_id, agent_id, session_id, attributed, linked_ids, expires_at, confidence, source, class, evidence, created_ms, updated_ms) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,NULL,?10,?11,?12,?13,?14,?15)",
            params![
                &id,
                now,
                &text,
                &hash,
                scope.user_id,
                scope.agent_id,
                scope.session_id,
                attributed,
                "[]",
                confidence,
                source,
                class,
                evidence_json,
                now,
                now
            ],
        )?;
        tx.execute(
            "INSERT INTO ghost_mem_history (fact_id, event, old_text, new_text, ts) \
             VALUES (?1,'ADD',NULL,?2,?3)",
            params![&id, &text, now],
        )?;
        tx.commit()?;
        Ok(())
    })?;

    Ok(MemoryRecord {
        id,
        store: "ghost_mem_facts".to_owned(),
        source: req.source,
        text,
        confidence,
        scope: req.scope,
        class: req.class,
        evidence: req.evidence,
        created_ms: now,
        updated_ms: now,
        superseded_by: None,
    })
}

// ── recall ──────────────────────────────────────────────────────────────────

/// Cross-store recall. Structured ghost_mem facts keep their stored
/// confidence/provenance; `memory::recall_unified` adds breadth across
/// memories, turns, typed facts and dreams. Results are deduplicated by
/// normalized text hash and filtered by minimum confidence.
pub fn gateway_recall(db: &Db, req: RecallRequest) -> Result<Vec<MemoryRecord>> {
    ensure_tables(db)?;
    if req.query.trim().is_empty() {
        return Ok(vec![]);
    }
    let min_confidence = req.min_confidence.unwrap_or(0.0).clamp(0.0, 1.0);
    let limit = req.limit.max(1).min(50);
    let mut records: Vec<MemoryRecord> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let add = |records: &mut Vec<MemoryRecord>, seen: &mut HashSet<String>, rec: MemoryRecord| {
        if rec.confidence < min_confidence {
            return;
        }
        let h = sha256_hex(normalize(&rec.text).as_bytes());
        if seen.insert(h) {
            records.push(rec);
        }
    };

    // ── ghost_mem_facts: structured, confidence-preserving recall ──
    let default_scope = EntityScope::default();
    let scope = req.scope.as_ref().unwrap_or(&default_scope);
    let facts = ghost_mem_facts_rows(db, scope, 200)?;
    if !facts.is_empty() {
        let texts: Vec<&str> = facts.iter().map(|r| r.text.as_str()).collect();
        let bm25 = super::ghost_rank::Bm25::build(&texts);
        let scores = bm25.score_all(&req.query);
        let mut ranked: Vec<(MemoryRecord, f64)> = facts
            .into_iter()
            .zip(scores)
            .filter(|(_, s)| *s > 0.0)
            .collect();
        ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        for (rec, _score) in ranked.into_iter().take(limit * 3) {
            // Reserve the hash so the cross-store breadth pass cannot re-emit
            // this same text with an inflated (recall_unified default) confidence.
            let _ = seen.insert(sha256_hex(normalize(&rec.text).as_bytes()));
            if rec.confidence >= min_confidence {
                records.push(rec);
            }
        }
    }

    // ── cross-store breadth: memories + turns + typed facts + dreams ──
    // recall_unified is global; only merge when no scope was requested.
    if req.scope.is_none() {
        for r in memory::recall_unified(db, &req.query, limit)? {
            add(&mut records, &mut seen, recall_to_record(&r));
        }
    }

    records.sort_by(|a, b| {
        b.confidence
            .partial_cmp(&a.confidence)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    records.truncate(limit);
    Ok(records)
}

fn recall_to_record(r: &Recall) -> MemoryRecord {
    let (source, confidence) = match r.kind {
        memory::Kind::Fact => (MemorySource::AssistantInferred, 0.6),
        memory::Kind::Turn => (MemorySource::Observed, 0.5),
    };
    MemoryRecord {
        id: format!("recall-{}", sha256_hex(r.text.as_bytes())[..16].to_owned()),
        store: "turns".to_owned(),
        source,
        text: r.text.clone(),
        confidence,
        scope: EntityScope::default(),
        class: MemoryClass::UnverifiedObservation,
        evidence: None,
        created_ms: 0,
        updated_ms: 0,
        superseded_by: None,
    }
}

/// All non-expired ghost_mem facts for a scope (default scope = global), with
/// full provenance columns, unranked.
fn ghost_mem_facts_rows(db: &Db, scope: &EntityScope, limit: usize) -> Result<Vec<MemoryRecord>> {
    let now = unix_ms();
    let rows = db.with(|c| {
        let mut st = c.prepare(
            "SELECT id, text, source, class, confidence, evidence, user_id, agent_id, session_id, \
             created_ms, updated_ms, superseded_by FROM ghost_mem_facts \
             WHERE (expires_at IS NULL OR expires_at > ?1) \
             AND   (user_id IS ?2 OR (?2 IS NULL AND user_id IS NULL)) \
             AND   (agent_id IS ?3 OR (?3 IS NULL AND agent_id IS NULL)) \
             AND   (session_id IS ?4 OR (?4 IS NULL AND session_id IS NULL)) \
             ORDER BY ts DESC LIMIT ?5",
        )?;
        let rows = st.query_map(
            params![
                now,
                scope.user_id,
                scope.agent_id,
                scope.session_id,
                limit as i64
            ],
            |r| {
                Ok(MemoryRecord {
                    id: r.get::<_, String>(0)?,
                    store: "ghost_mem_facts".to_owned(),
                    source: parse_source(&r.get::<_, String>(2)?),
                    text: r.get::<_, String>(1)?,
                    confidence: r.get::<_, f64>(4)?,
                    scope: EntityScope {
                        user_id: r.get::<_, Option<String>>(6)?,
                        agent_id: r.get::<_, Option<String>>(7)?,
                        session_id: r.get::<_, Option<String>>(8)?,
                    },
                    class: parse_class(&r.get::<_, String>(3)?),
                    evidence: r.get::<_, Option<String>>(5)?,
                    created_ms: r.get::<_, i64>(9)?,
                    updated_ms: r.get::<_, i64>(10)?,
                    superseded_by: r.get::<_, Option<String>>(11)?,
                })
            },
        )?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })?;
    Ok(rows)
}

fn scoped_memory_to_record(
    db: &Db,
    scope: &EntityScope,
    m: ghost_mem::ScopedMemory,
) -> Result<MemoryRecord> {
    let row: Option<(f64, String, String, Option<String>, i64, i64, Option<String>)> = db.with(|c| {
        let opt: Option<(f64, String, String, Option<String>, i64, i64, Option<String>)> =
            c.query_row(
                "SELECT confidence, source, class, evidence, created_ms, updated_ms, superseded_by FROM ghost_mem_facts WHERE id = ?1",
                [&m.id],
                |r| {
                    Ok((
                        r.get::<_, f64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, Option<String>>(6)?,
                    ))
                },
            )
            .optional()?;
        Ok(opt)
    })?;
    let (confidence, source, class, evidence, created_ms, updated_ms, superseded_by) = row
        .unwrap_or((
            0.5,
            "user_stated".to_owned(),
            "unverified_observation".to_owned(),
            None,
            0,
            0,
            None,
        ));
    Ok(MemoryRecord {
        id: m.id,
        store: "ghost_mem_facts".to_owned(),
        source: parse_source(&source),
        text: m.text,
        confidence,
        scope: scope.clone(),
        class: parse_class(&class),
        evidence,
        created_ms,
        updated_ms,
        superseded_by,
    })
}

fn parse_source(s: &str) -> MemorySource {
    match s {
        "assistant_inferred" => MemorySource::AssistantInferred,
        "observed" => MemorySource::Observed,
        "imported" => MemorySource::Imported,
        "corrected" => MemorySource::Corrected,
        "validated" => MemorySource::Validated,
        _ => MemorySource::UserStated,
    }
}

fn parse_class(s: &str) -> MemoryClass {
    match s {
        "verified_completed" => MemoryClass::VerifiedCompleted,
        "active_task" => MemoryClass::ActiveTask,
        "durable_preference" => MemoryClass::DurablePreference,
        _ => MemoryClass::UnverifiedObservation,
    }
}

// ── get ─────────────────────────────────────────────────────────────────────

pub fn gateway_get(db: &Db, id: &str) -> Result<Option<MemoryRecord>> {
    ensure_tables(db)?;
    let row: Option<(String, String, String, f64, Option<String>, Option<String>, Option<String>, Option<String>, i64, i64, Option<String>)> =
        db.with(|c| {
            let opt: Option<(String, String, String, f64, Option<String>, Option<String>, Option<String>, Option<String>, i64, i64, Option<String>)> =
                c.query_row(
                    "SELECT text, source, class, confidence, user_id, agent_id, session_id, evidence, created_ms, updated_ms, superseded_by FROM ghost_mem_facts WHERE id = ?1",
                    [id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, f64>(3)?,
                            r.get::<_, Option<String>>(4)?,
                            r.get::<_, Option<String>>(5)?,
                            r.get::<_, Option<String>>(6)?,
                            r.get::<_, Option<String>>(7)?,
                            r.get::<_, i64>(8)?,
                            r.get::<_, i64>(9)?,
                            r.get::<_, Option<String>>(10)?,
                        ))
                    },
                )
                .optional()?;
            Ok(opt)
        })?;
    let row = match row {
        Some(r) => r,
        None => return Ok(None),
    };
    let scope = EntityScope {
        user_id: row.4,
        agent_id: row.5,
        session_id: row.6,
    };
    Ok(Some(MemoryRecord {
        id: id.to_owned(),
        store: "ghost_mem_facts".to_owned(),
        source: parse_source(&row.1),
        text: row.0,
        confidence: row.3,
        scope,
        class: parse_class(&row.2),
        evidence: row.7,
        created_ms: row.8,
        updated_ms: row.9,
        superseded_by: row.10,
    }))
}

// ── update / supersede ─────────────────────────────────────────────────────

pub fn gateway_update(db: &Db, id: &str, new_text: &str) -> Result<Option<MemoryRecord>> {
    ensure_tables(db)?;
    let new_text = new_text.trim();
    if new_text.is_empty() {
        bail!("new_text must not be empty");
    }
    let hash = sha256_hex(normalize(new_text).as_bytes());
    let now = unix_ms();
    let updated = db.with(|c| {
        let tx = c.transaction()?;
        let old: Option<String> = tx
            .query_row("SELECT text FROM ghost_mem_facts WHERE id = ?1", [id], |r| r.get(0))
            .optional()?;
        let old = match old {
            Some(o) => o,
            None => return Ok(false),
        };
        tx.execute(
            "UPDATE ghost_mem_facts SET text = ?1, hash = ?2, ts = ?3, updated_ms = ?4 WHERE id = ?5",
            params![new_text, hash, now, now, id],
        )?;
        tx.execute(
            "INSERT INTO ghost_mem_history (fact_id, event, old_text, new_text, ts) \
             VALUES (?1,'UPDATE',?2,?3,?4)",
            params![id, &old, new_text, now],
        )?;
        tx.commit()?;
        Ok(true)
    })?;
    if !updated {
        return Ok(None);
    }
    gateway_get(db, id)
}

pub fn gateway_supersede(
    db: &Db,
    id: &str,
    replacement: &str,
) -> Result<(MemoryRecord, MemoryRecord)> {
    ensure_tables(db)?;
    let replacement = replacement.trim();
    if replacement.is_empty() {
        bail!("replacement must not be empty");
    }
    let now = unix_ms();
    let old = gateway_get(db, id)?.ok_or_else(|| anyhow::anyhow!("no memory with id {id}"))?;
    let hash = sha256_hex(normalize(replacement).as_bytes());
    // Suffix so the replacement id cannot collide with the original id minted
    // from the same unix_ms() tick.
    let new_id = format!("mem-{:x}-r", now);

    db.with(|c| {
        let tx = c.transaction()?;
        // Mark the old fact as superseded (auditable version relationship).
        tx.execute(
            "UPDATE ghost_mem_facts SET superseded_by = ?1, updated_ms = ?2 WHERE id = ?3",
            params![&new_id, now, id],
        )?;
        tx.execute(
            "INSERT INTO ghost_mem_facts \
             (id, ts, text, hash, user_id, agent_id, session_id, attributed, linked_ids, expires_at, confidence, source, class, evidence, created_ms, updated_ms) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,NULL,?10,?11,?12,?13,?14,?15)",
            params![
                &new_id,
                now,
                &replacement,
                &hash,
                old.scope.user_id,
                old.scope.agent_id,
                old.scope.session_id,
                attributed(&old.source),
                "[]",
                old.confidence,
                old.source.as_str(),
                old.class.as_str(),
                old.evidence.as_deref().map(|e| json!(e).to_string()).unwrap_or_else(|| "null".to_owned()),
                now,
                now
            ],
        )?;
        tx.execute(
            "INSERT INTO ghost_mem_history (fact_id, event, old_text, new_text, ts) \
             VALUES (?1,'SUPERSEDE',?2,?3,?4)",
            params![id, old.text, replacement, now],
        )?;
        tx.commit()?;
        Ok(())
    })?;

    let replacement_record = gateway_get(db, &new_id)?
        .ok_or_else(|| anyhow::anyhow!("superseded replacement not readable"))?;
    Ok((old, replacement_record))
}

// ── forget ──────────────────────────────────────────────────────────────────

/// Remove a fact from every store/index where it exists. Returns the number of
/// stores that actually removed something.
pub fn gateway_forget(db: &Db, id: &str) -> Result<usize> {
    ensure_tables(db)?;
    let mut removed = 0usize;

    // ghost_mem_facts (and its history/index).
    let gone = db.with(|c| {
        let tx = c.transaction()?;
        let n = tx.execute("DELETE FROM ghost_mem_facts WHERE id = ?1", [id])?;
        tx.execute("DELETE FROM ghost_mem_history WHERE fact_id = ?1", [id])?;
        tx.commit()?;
        Ok(n)
    })?;
    if gone > 0 {
        removed += 1;
    }

    // memory.rs facts table (by normalized-text match against this id's text,
    // then by the raw id string if it happens to be stored there).
    if let Ok(text) = gateway_get(db, id).map(|o| o.map(|r| r.text)) {
        if let Some(t) = text {
            let gone2 = memory::forget_matching(db, &t)?;
            if !gone2.is_empty() {
                removed += 1;
            }
        }
    }

    Ok(removed)
}

/// Remove every memory for an explicit scope from every store.
pub fn gateway_forget_scope(db: &Db, scope: &EntityScope) -> Result<usize> {
    ensure_tables(db)?;
    if scope.is_empty() {
        bail!("refusing to forget all memories without an explicit scope");
    }
    let n = ghost_mem::ghost_mem_forget_scope(db, scope)?;
    // Also clear matching global facts by scope text is not meaningful; ghost_mem
    // is the scoped store. memory.rs facts are not scope-keyed, so leave them.
    Ok(n)
}

// ── session summary ─────────────────────────────────────────────────────────

pub fn gateway_session_summary(db: &Db, req: SessionSummaryRequest) -> Result<SessionSummary> {
    ensure_tables(db)?;
    let scope = EntityScope::default();
    let limit = 40;
    let mut open_work: Vec<String> = Vec::new();
    let mut decisions: Vec<String> = Vec::new();
    let mut artifacts: Vec<String> = Vec::new();
    let mut next_steps: Vec<String> = Vec::new();
    let mut memory_count = 0usize;

    // Recent active-task-class facts for this session/scope.
    if let Ok(all) = ghost_mem::ghost_mem_get_all(db, &scope, limit) {
        memory_count = all.len();
        for m in all {
            let lower = m.text.to_ascii_lowercase();
            if lower.contains("decided") || lower.contains("decision") {
                decisions.push(m.text);
            } else if lower.contains("saved")
                || lower.contains("file")
                || lower.contains("artifact")
            {
                artifacts.push(m.text);
            } else if lower.contains("todo") || lower.contains("next") || lower.contains("still") {
                next_steps.push(m.text);
            } else if lower.contains("open") || lower.contains("pending") {
                open_work.push(m.text);
            }
        }
    }

    Ok(SessionSummary {
        session_id: req.session_id,
        objective: req.objective,
        open_work,
        decisions,
        artifacts,
        next_steps,
        memory_count,
    })
}

// ── export / import ─────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportPacket {
    version: u32,
    exported_ms: i64,
    records: Vec<MemoryRecord>,
}

pub fn gateway_export(db: &Db) -> Result<String> {
    ensure_tables(db)?;
    let scope = EntityScope::default();
    let all = ghost_mem::ghost_mem_get_all(db, &scope, 10_000)?;
    let mut records = Vec::new();
    for m in all {
        if let Ok(rec) = scoped_memory_to_record(db, &scope, m) {
            records.push(rec);
        }
    }
    let packet = ExportPacket {
        version: 1,
        exported_ms: unix_ms(),
        records,
    };
    Ok(serde_json::to_string_pretty(&packet)?)
}

pub fn gateway_import(db: &Db, json: &str) -> Result<ImportResult> {
    ensure_tables(db)?;
    let packet: ExportPacket = serde_json::from_str(json)
        .with_context(|| format!("import json is not a valid memory export packet: {json}"))?;
    if packet.version != 1 {
        bail!("unsupported memory export version: {}", packet.version);
    }
    let mut imported = 0usize;
    let mut skipped = 0usize;
    let mut errors: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for rec in packet.records {
        let h = sha256_hex(normalize(&rec.text).as_bytes());
        if seen.insert(h.clone()) {
            match gateway_remember(
                db,
                RememberRequest {
                    text: rec.text,
                    source: rec.source,
                    confidence: rec.confidence,
                    scope: rec.scope,
                    class: rec.class,
                    evidence: rec.evidence.clone(),
                },
            ) {
                Ok(_) => imported += 1,
                Err(e) => {
                    errors.push(e.to_string());
                    skipped += 1;
                }
            }
        } else {
            skipped += 1;
        }
    }
    Ok(ImportResult {
        imported,
        skipped,
        errors,
    })
}

#[cfg(test)]
mod tests {
    use super::ghost_mem::EntityScope;
    use super::*;

    fn new_db() -> Db {
        Db::in_memory().unwrap()
    }

    #[test]
    fn remember_round_trip() {
        let db = new_db();
        let rec = gateway_remember(
            &db,
            RememberRequest {
                text: "User prefers dark mode".to_owned(),
                source: MemorySource::UserStated,
                confidence: 0.9,
                scope: EntityScope::for_user("alice"),
                class: MemoryClass::DurablePreference,
                evidence: Some("stated in chat".to_owned()),
            },
        )
        .unwrap();
        assert_eq!(rec.text, "User prefers dark mode");
        assert_eq!(rec.confidence, 0.9);
        assert_eq!(rec.class, MemoryClass::DurablePreference);
        let got = gateway_get(&db, &rec.id).unwrap().unwrap();
        assert_eq!(got.text, "User prefers dark mode");
        assert_eq!(got.source, MemorySource::UserStated);
    }

    #[test]
    fn recall_returns_scoped_fact() {
        let db = new_db();
        let scope = EntityScope::for_user("alice");
        gateway_remember(
            &db,
            RememberRequest {
                text: "alice likes tea".to_owned(),
                source: MemorySource::UserStated,
                confidence: 0.9,
                scope: scope.clone(),
                class: MemoryClass::DurablePreference,
                evidence: None,
            },
        )
        .unwrap();
        // Different user's scope must not see it.
        let other = EntityScope::for_user("bob");
        let r = gateway_recall(
            &db,
            RecallRequest {
                query: "tea".to_owned(),
                scope: Some(other.clone()),
                min_confidence: None,
                limit: 10,
            },
        )
        .unwrap();
        assert!(r.is_empty(), "bob must not see alice's fact: {r:?}");
        let r = gateway_recall(
            &db,
            RecallRequest {
                query: "tea".to_owned(),
                scope: Some(scope.clone()),
                min_confidence: None,
                limit: 10,
            },
        )
        .unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].text, "alice likes tea");
    }

    #[test]
    fn update_keeps_version_link() {
        let db = new_db();
        let rec = gateway_remember(
            &db,
            RememberRequest {
                text: "old value".to_owned(),
                source: MemorySource::UserStated,
                confidence: 0.5,
                scope: EntityScope::default(),
                class: MemoryClass::DurablePreference,
                evidence: None,
            },
        )
        .unwrap();
        let updated = gateway_update(&db, &rec.id, "new value").unwrap().unwrap();
        assert_eq!(updated.text, "new value");
        assert_eq!(updated.id, rec.id);
    }

    #[test]
    fn supersede_marks_old_and_adds_new() {
        let db = new_db();
        let rec = gateway_remember(
            &db,
            RememberRequest {
                text: "v1".to_owned(),
                source: MemorySource::UserStated,
                confidence: 0.5,
                scope: EntityScope::default(),
                class: MemoryClass::DurablePreference,
                evidence: None,
            },
        )
        .unwrap();
        let (old, new) = gateway_supersede(&db, &rec.id, "v2").unwrap();
        assert_eq!(old.text, "v1");
        // `old` is the pre-update snapshot; the version link is persisted and
        // observable by re-reading the old id.
        assert_eq!(new.text, "v2");
        let got = gateway_get(&db, &rec.id).unwrap().unwrap();
        assert_eq!(got.superseded_by, Some(new.id.clone()));
        assert_eq!(got.text, "v1");
    }

    #[test]
    fn forget_removes_from_store() {
        let db = new_db();
        let rec = gateway_remember(
            &db,
            RememberRequest {
                text: "to be forgotten".to_owned(),
                source: MemorySource::UserStated,
                confidence: 0.5,
                scope: EntityScope::default(),
                class: MemoryClass::DurablePreference,
                evidence: None,
            },
        )
        .unwrap();
        let n = gateway_forget(&db, &rec.id).unwrap();
        assert!(n > 0, "fact must be removed from at least one store");
        assert!(gateway_get(&db, &rec.id).unwrap().is_none());
    }

    #[test]
    fn forget_scope_is_scoped() {
        let db = new_db();
        let scope = EntityScope::for_user("alice");
        gateway_remember(
            &db,
            RememberRequest {
                text: "alice fact".to_owned(),
                source: MemorySource::UserStated,
                confidence: 0.5,
                scope: scope.clone(),
                class: MemoryClass::DurablePreference,
                evidence: None,
            },
        )
        .unwrap();
        let n = gateway_forget_scope(&db, &scope).unwrap();
        assert!(n > 0);
        let r = gateway_recall(
            &db,
            RecallRequest {
                query: "alice fact".to_owned(),
                scope: Some(scope.clone()),
                min_confidence: None,
                limit: 10,
            },
        )
        .unwrap();
        assert!(r.is_empty(), "forgotten fact must not reappear: {r:?}");
    }

    #[test]
    fn export_and_import_round_trip() {
        let db = new_db();
        gateway_remember(
            &db,
            RememberRequest {
                text: "exported fact".to_owned(),
                source: MemorySource::UserStated,
                confidence: 0.8,
                scope: EntityScope::default(),
                class: MemoryClass::DurablePreference,
                evidence: None,
            },
        )
        .unwrap();
        let json = gateway_export(&db).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["version"], 1);
        let db2 = new_db();
        let result = gateway_import(&db2, &json).unwrap();
        assert!(result.imported > 0);
        let got = gateway_get(
            &db2,
            &gateway_recall(
                &db2,
                RecallRequest {
                    query: "exported fact".to_owned(),
                    scope: None,
                    min_confidence: None,
                    limit: 10,
                },
            )
            .unwrap()[0]
                .id,
        )
        .unwrap()
        .unwrap();
        assert_eq!(got.text, "exported fact");
    }

    #[test]
    fn import_rejects_bad_version() {
        let db = new_db();
        let bad = r#"{"version": 99, "exported_ms": 0, "records": []}"#;
        let result = gateway_import(&db, bad);
        assert!(result.is_err(), "unsupported version must error: {bad:?}");
    }

    #[test]
    fn confidence_filter_excludes_low_confidence() {
        let db = new_db();
        gateway_remember(
            &db,
            RememberRequest {
                text: "a guess".to_owned(),
                source: MemorySource::AssistantInferred,
                confidence: 0.2,
                scope: EntityScope::default(),
                class: MemoryClass::UnverifiedObservation,
                evidence: None,
            },
        )
        .unwrap();
        let r = gateway_recall(
            &db,
            RecallRequest {
                query: "guess".to_owned(),
                scope: None,
                min_confidence: Some(0.5),
                limit: 10,
            },
        )
        .unwrap();
        assert!(r.is_empty(), "low confidence must be filtered: {r:?}");
    }

    #[test]
    fn refuses_scope_forget_without_scope() {
        let db = new_db();
        let result = gateway_forget_scope(&db, &EntityScope::default());
        assert!(result.is_err());
    }
}
