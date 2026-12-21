//! ghost_mem DNA — LLM-driven memory extraction + entity scoping + history,
//! hybridized with Ghost's existing BM25/FTS5 retrieval backbone.
//!
//! Abilities:
//!   ADDITIVE_EXTRACTION_PROMPT  — extracts rich, contextual facts from both
//!                                  user AND assistant messages via a single LLM call
//!   EntityScope                  — user_id / agent_id / session_id scoping on memories
//!   ADD / UPDATE / DELETE / NONE — LLM decides what to do with existing memories
//!   Memory linking               — linked_ids connects related facts
//!   Attribution                  — who the memory is about (user vs. assistant)
//!   History / changelog          — every mutation recorded in ghost_mem_history
//!   Expiration                   — optional expires_at field on each fact
//!
//! Hybrid architecture:
//!   Ghost's recall()   → FTS5-BM25-RRF on `memories` + `turns`  (keyword backbone)
//!   ghost_mem_recall()      → scope-filtered facts from `ghost_mem_facts` + BM25 rerank
//!   ghost_mem_context_block → merges both layers for LLM context injection

use anyhow::{bail, Result};
use rusqlite::params;
use serde::{Deserialize, Serialize};

use super::db::Db;
use super::text::{sha256_hex, unix_ms};

// ── Entity scope ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EntityScope {
    pub user_id: Option<String>,
    pub agent_id: Option<String>,
    pub session_id: Option<String>,
}

impl EntityScope {
    #[cfg(test)]
    pub fn for_user(user_id: impl Into<String>) -> Self {
        Self {
            user_id: Some(user_id.into()),
            ..Default::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.user_id.is_none() && self.agent_id.is_none() && self.session_id.is_none()
    }

    /// Human-readable label for history/display.
    pub fn label(&self) -> String {
        let mut parts = Vec::new();
        if let Some(u) = &self.user_id {
            parts.push(format!("user:{u}"))
        }
        if let Some(a) = &self.agent_id {
            parts.push(format!("agent:{a}"))
        }
        if let Some(s) = &self.session_id {
            parts.push(format!("session:{s}"))
        }
        if parts.is_empty() {
            "global".into()
        } else {
            parts.join("+")
        }
    }
}

// ── DB schema (new tables alongside Ghost's existing ones) ────────────────────

/// Create ghost_mem tables if they don't exist. Call once after Db::open().
pub fn ensure_tables(db: &Db) -> Result<()> {
    db.with(|c| {
        c.execute_batch(GHOST_MEM_SCHEMA)?;
        Ok(())
    })
}

const GHOST_MEM_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS ghost_mem_facts (
    id           TEXT PRIMARY KEY,
    ts           INTEGER NOT NULL,
    text         TEXT NOT NULL,
    hash         TEXT NOT NULL,
    user_id      TEXT,
    agent_id     TEXT,
    session_id   TEXT,
    attributed   TEXT NOT NULL DEFAULT 'user',
    linked_ids   TEXT NOT NULL DEFAULT '[]',
    expires_at   INTEGER,
    UNIQUE(hash, user_id, agent_id, session_id)
);
CREATE TABLE IF NOT EXISTS ghost_mem_history (
    id           INTEGER PRIMARY KEY,
    fact_id      TEXT NOT NULL,
    event        TEXT NOT NULL,
    old_text     TEXT,
    new_text     TEXT,
    ts           INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS ghost_mem_facts_scope
    ON ghost_mem_facts(user_id, agent_id, session_id);
CREATE INDEX IF NOT EXISTS ghost_mem_facts_ts
    ON ghost_mem_facts(ts DESC);
"#;

// ── Extracted fact from LLM ───────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractedFact {
    pub text: String,
    /// "user" or "assistant"
    pub attributed: String,
    /// UUIDs of related existing ghost_mem_facts (from linked_memory_ids in ghost_mem DNA)
    pub linked_ids: Vec<String>,
}

/// Memory event returned after learning — mirrors ghost_mem's ADD/UPDATE/DELETE/NONE.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryEvent {
    pub event: MemoryEventKind,
    pub fact_id: String,
    pub text: String,
    pub old_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum MemoryEventKind {
    Add,
    Update,
    Delete,
    None,
}

impl MemoryEventKind {}

// ── LLM prompts (ghost_mem ADDITIVE_EXTRACTION_PROMPT DNA) ─────────────────────────

/// System prompt for the LLM extraction call.
pub fn extraction_system_prompt() -> &'static str {
    "You are a Memory Extractor. Your sole operation is ADD: identify every piece of \
memorable information from the conversation and produce self-contained, contextually \
rich factual statements.\n\
\n\
Extract from BOTH user and assistant messages:\n\
- User messages: personal facts, preferences, plans, experiences, opinions\n\
- Assistant messages: specific recommendations given, plans created, solutions provided\n\
\n\
Rules:\n\
- Each memory must be self-contained (replace pronouns with 'User' or names)\n\
- Capture full context — fact AND surrounding details in one unified memory\n\
- Preserve specific details: proper nouns, numbers, dates, titles (never generalize)\n\
- For ghost_flow references, resolve to absolute dates using the conversation date\n\
- Do NOT extract: vague acknowledgments, greetings, filler\n\
- Do NOT fabricate details not in the messages\n\
- When in doubt, extract — a redundant memory costs less than a missing one\n\
\n\
Return ONLY valid JSON:\n\
{\"memory\": [\n\
  {\"text\": \"...\", \"attributed_to\": \"user\", \"linked_memory_ids\": []},\n\
  ...\n\
]}\n\
\n\
If nothing is extractable: {\"memory\": []}"
}

/// Build the user-side prompt: existing memories + new messages.
pub fn extraction_user_msg(
    messages: &str,
    existing: &[(String, String)], // (id, text) of recent scope-filtered facts
    custom_instructions: Option<&str>,
) -> String {
    let mut s = String::new();

    if !existing.is_empty() {
        s.push_str("## Existing Memories\n");
        for (id, text) in existing {
            // Truncate UUID to first 8 chars for readability
            let short_id = &id[..id.len().min(8)];
            s.push_str(&format!("- [{short_id}]: {text}\n"));
        }
        s.push('\n');
    }

    s.push_str("## New Messages\n");
    s.push_str(messages);
    s.push('\n');

    if let Some(instr) = custom_instructions {
        s.push_str("\n## Custom Instructions\n");
        s.push_str(instr);
        s.push('\n');
    }

    s.push_str("\n# Output:");
    s
}

/// Parse the JSON extraction response from the LLM.
pub fn parse_extraction_response(raw: &str) -> Result<Vec<ExtractedFact>> {
    // Strip markdown fences
    let cleaned = raw
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();

    // Find JSON object bounds
    let start = cleaned.find('{').unwrap_or(0);
    let end = cleaned.rfind('}').map(|i| i + 1).unwrap_or(cleaned.len());
    let json_str = &cleaned[start..end];

    let v: serde_json::Value = serde_json::from_str(json_str)?;
    let arr = match v.get("memory").and_then(|m| m.as_array()) {
        Some(a) => a.clone(),
        Option::None => return Ok(vec![]),
    };

    let mut facts = Vec::new();
    for item in arr {
        let text = item["text"].as_str().unwrap_or("").trim().to_owned();
        if text.is_empty() {
            continue;
        }
        let attributed = item["attributed_to"].as_str().unwrap_or("user").to_owned();
        let linked_ids: Vec<String> = item["linked_memory_ids"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        facts.push(ExtractedFact {
            text,
            attributed,
            linked_ids,
        });
    }
    Ok(facts)
}

// ── Core DB operations ────────────────────────────────────────────────────────

/// Learn: persist extracted facts into ghost_mem_facts, deduplicating by content hash + scope.
/// Returns one MemoryEvent per fact.
pub fn ghost_mem_learn(
    db: &Db,
    facts: &[ExtractedFact],
    scope: &EntityScope,
) -> Result<Vec<MemoryEvent>> {
    let mut events = Vec::new();
    let now = unix_ms();

    db.with(|c| {
        let tx = c.transaction()?;
        for fact in facts {
            let text = super::shield::redact(&fact.text);
            let text = text.trim();
            if text.is_empty()
                || !super::shield::injection(text).is_empty()
                || super::ghost_recall::is_injection(text)
            {
                continue;
            }

            // Hash = sha256 of lowercase-normalized text (same approach as memory.rs)
            let hash = sha256_hex(text.to_lowercase().as_bytes());
            let linked_json =
                serde_json::to_string(&fact.linked_ids).unwrap_or_else(|_| "[]".into());

            // Check for existing fact with same hash in this scope
            let existing_id: Option<String> = tx
                .query_row(
                    "SELECT id FROM ghost_mem_facts WHERE hash = ?1 AND \
                 (user_id IS ?2 OR (?2 IS NULL AND user_id IS NULL)) AND \
                 (agent_id IS ?3 OR (?3 IS NULL AND agent_id IS NULL)) AND \
                 (session_id IS ?4 OR (?4 IS NULL AND session_id IS NULL))",
                    params![hash, scope.user_id, scope.agent_id, scope.session_id],
                    |r| r.get(0),
                )
                .ok();

            if existing_id.is_some() {
                // NONE — already captured, skip
                events.push(MemoryEvent {
                    event: MemoryEventKind::None,
                    fact_id: existing_id.unwrap(),
                    text: text.to_owned(),
                    old_text: None,
                });
                continue;
            }

            // ADD
            let fact_id = new_uuid(now);
            tx.execute(
                "INSERT INTO ghost_mem_facts \
                 (id, ts, text, hash, user_id, agent_id, session_id, attributed, linked_ids) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![
                    fact_id,
                    now,
                    text,
                    hash,
                    scope.user_id,
                    scope.agent_id,
                    scope.session_id,
                    fact.attributed,
                    linked_json,
                ],
            )?;
            tx.execute(
                "INSERT INTO ghost_mem_history (fact_id, event, old_text, new_text, ts) \
                 VALUES (?1,'ADD',NULL,?2,?3)",
                params![fact_id, text, now],
            )?;
            events.push(MemoryEvent {
                event: MemoryEventKind::Add,
                fact_id: fact_id,
                text: text.to_owned(),
                old_text: None,
            });
        }
        tx.commit()?;
        Ok(())
    })?;
    Ok(events)
}

/// Recall: fetch scope-filtered facts, BM25-reranked, limit results.
pub fn ghost_mem_recall(
    db: &Db,
    query: &str,
    scope: &EntityScope,
    limit: usize,
) -> Result<Vec<ScopedMemory>> {
    if query.trim().is_empty() {
        return Ok(vec![]);
    }
    let now = unix_ms();

    // Fetch all non-expired facts for this scope (up to 200 candidates)
    let candidates: Vec<ScopedMemory> = db.with(|c| {
        let mut st = c.prepare(
            "SELECT id, text, attributed, ts FROM ghost_mem_facts \
             WHERE (user_id IS ?1 OR (?1 IS NULL AND user_id IS NULL)) \
             AND   (agent_id IS ?2 OR (?2 IS NULL AND agent_id IS NULL)) \
             AND   (session_id IS ?3 OR (?3 IS NULL AND session_id IS NULL)) \
             AND   (expires_at IS NULL OR expires_at > ?4) \
             ORDER BY ts DESC LIMIT 200",
        )?;
        let rows = st.query_map(
            params![scope.user_id, scope.agent_id, scope.session_id, now],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )?;
        Ok(rows
            .filter_map(|r| r.ok())
            .map(|(id, text, attributed, ts)| ScopedMemory {
                id,
                text,
                attributed,
                score: 0.0,
                ts,
            })
            .collect())
    })?;

    if candidates.is_empty() {
        return Ok(vec![]);
    }

    // BM25 rerank using Ghost's existing bm25 module
    let doc_texts: Vec<&str> = candidates.iter().map(|m| m.text.as_str()).collect();
    let bm25 = super::ghost_rank::Bm25::build(&doc_texts);
    let scores = bm25.score_all(query);

    let mut scored: Vec<ScopedMemory> = candidates
        .into_iter()
        .enumerate()
        .map(|(i, mut m)| {
            // Combine BM25 score with recency decay (same formula as memory.rs)
            let age_days = ((now - m.ts).max(0) as f64) / 86_400_000.0;
            let recency = 0.5f64.powf(age_days / 14.0);
            m.score = 0.85 * scores[i] + 0.15 * recency;
            m
        })
        .collect();

    scored.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    scored.truncate(limit);
    Ok(scored)
}

/// Get all facts for a scope (paginated, most recent first).
pub fn ghost_mem_get_all(db: &Db, scope: &EntityScope, limit: usize) -> Result<Vec<ScopedMemory>> {
    let now = unix_ms();
    db.with(|c| {
        let mut st = c.prepare(
            "SELECT id, text, attributed, ts FROM ghost_mem_facts \
             WHERE (user_id IS ?1 OR (?1 IS NULL AND user_id IS NULL)) \
             AND   (agent_id IS ?2 OR (?2 IS NULL AND agent_id IS NULL)) \
             AND   (session_id IS ?3 OR (?3 IS NULL AND session_id IS NULL)) \
             AND   (expires_at IS NULL OR expires_at > ?4) \
             ORDER BY ts DESC LIMIT ?5",
        )?;
        let rows = st.query_map(
            params![
                scope.user_id,
                scope.agent_id,
                scope.session_id,
                now,
                limit as i64
            ],
            |r| {
                Ok(ScopedMemory {
                    id: r.get(0)?,
                    text: r.get(1)?,
                    attributed: r.get(2)?,
                    score: 1.0,
                    ts: r.get(3)?,
                })
            },
        )?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })
}

/// Delete a specific fact by ID.
pub fn ghost_mem_delete(db: &Db, fact_id: &str) -> Result<bool> {
    let now = unix_ms();
    db.with(|c| {
        let tx = c.transaction()?;
        let old: Option<String> = tx
            .query_row(
                "SELECT text FROM ghost_mem_facts WHERE id = ?1",
                [fact_id],
                |r| r.get(0),
            )
            .ok();
        if old.is_none() {
            return Ok(false);
        }
        tx.execute("DELETE FROM ghost_mem_facts WHERE id = ?1", [fact_id])?;
        tx.execute(
            "INSERT INTO ghost_mem_history (fact_id, event, old_text, new_text, ts) \
             VALUES (?1,'DELETE',?2,NULL,?3)",
            params![fact_id, old, now],
        )?;
        tx.commit()?;
        Ok(true)
    })
}

/// Update the text of a fact (UPDATE event).
pub fn ghost_mem_update(db: &Db, fact_id: &str, new_text: &str) -> Result<bool> {
    let new_text = super::shield::redact(new_text);
    let new_text = new_text.trim();
    if new_text.is_empty() {
        bail!("new_text must not be empty");
    }
    let new_hash = sha256_hex(new_text.to_lowercase().as_bytes());
    let now = unix_ms();
    db.with(|c| {
        let tx = c.transaction()?;
        let old: Option<String> = tx
            .query_row(
                "SELECT text FROM ghost_mem_facts WHERE id = ?1",
                [fact_id],
                |r| r.get(0),
            )
            .ok();
        if old.is_none() {
            return Ok(false);
        }
        tx.execute(
            "UPDATE ghost_mem_facts SET text = ?1, hash = ?2, ts = ?3 WHERE id = ?4",
            params![new_text, new_hash, now, fact_id],
        )?;
        tx.execute(
            "INSERT INTO ghost_mem_history (fact_id, event, old_text, new_text, ts) \
             VALUES (?1,'UPDATE',?2,?3,?4)",
            params![fact_id, old, new_text, now],
        )?;
        tx.commit()?;
        Ok(true)
    })
}

/// Forget all facts for a given scope.
pub fn ghost_mem_forget_scope(db: &Db, scope: &EntityScope) -> Result<usize> {
    if scope.is_empty() {
        bail!("refusing to delete all ghost_mem facts without a scope");
    }
    let now = unix_ms();
    db.with(|c| {
        let tx = c.transaction()?;
        // Record DELETE history for each
        let ids: Vec<(String, String)> = {
            let mut st = tx.prepare(
                "SELECT id, text FROM ghost_mem_facts \
                 WHERE (user_id IS ?1 OR (?1 IS NULL AND user_id IS NULL)) \
                 AND   (agent_id IS ?2 OR (?2 IS NULL AND agent_id IS NULL)) \
                 AND   (session_id IS ?3 OR (?3 IS NULL AND session_id IS NULL))",
            )?;
            let rows = st.query_map(
                params![scope.user_id, scope.agent_id, scope.session_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )?;
            rows.filter_map(|r| r.ok()).collect()
        };
        for (id, text) in &ids {
            tx.execute(
                "INSERT INTO ghost_mem_history (fact_id, event, old_text, new_text, ts) \
                 VALUES (?1,'DELETE',?2,NULL,?3)",
                params![id, text, now],
            )?;
        }
        let n = tx.execute(
            "DELETE FROM ghost_mem_facts \
             WHERE (user_id IS ?1 OR (?1 IS NULL AND user_id IS NULL)) \
             AND   (agent_id IS ?2 OR (?2 IS NULL AND agent_id IS NULL)) \
             AND   (session_id IS ?3 OR (?3 IS NULL AND session_id IS NULL))",
            params![scope.user_id, scope.agent_id, scope.session_id],
        )?;
        tx.commit()?;
        Ok(n)
    })
}

/// Return recent history entries.
pub fn ghost_mem_history(db: &Db, limit: usize) -> Result<Vec<HistoryEntry>> {
    db.with(|c| {
        let mut st = c.prepare(
            "SELECT fact_id, event, old_text, new_text, ts FROM ghost_mem_history \
             ORDER BY ts DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit as i64], |r| {
            Ok(HistoryEntry {
                fact_id: r.get(0)?,
                event: r.get(1)?,
                old_text: r.get(2)?,
                new_text: r.get(3)?,
                ts: r.get(4)?,
            })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })
}

/// Retrieve existing scoped facts for use as context in the extraction prompt.
pub fn ghost_mem_existing_for_extraction(
    db: &Db,
    scope: &EntityScope,
    limit: usize,
) -> Result<Vec<(String, String)>> {
    let now = unix_ms();
    db.with(|c| {
        let mut st = c.prepare(
            "SELECT id, text FROM ghost_mem_facts \
             WHERE (user_id IS ?1 OR (?1 IS NULL AND user_id IS NULL)) \
             AND   (agent_id IS ?2 OR (?2 IS NULL AND agent_id IS NULL)) \
             AND   (session_id IS ?3 OR (?3 IS NULL AND session_id IS NULL)) \
             AND   (expires_at IS NULL OR expires_at > ?4) \
             ORDER BY ts DESC LIMIT ?5",
        )?;
        let rows = st.query_map(
            params![
                scope.user_id,
                scope.agent_id,
                scope.session_id,
                now,
                limit as i64
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })
}

// ── Context block for LLM injection ──────────────────────────────────────────

/// A retrieved scoped memory item (ghost_mem layer).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScopedMemory {
    pub id: String,
    pub text: String,
    pub attributed: String,
    pub score: f64,
    pub ts: i64,
}

/// Build context block from ghost_mem scoped facts (injects into LLM system prompt).
pub fn ghost_mem_context_block(items: &[ScopedMemory], scope: &EntityScope) -> String {
    if items.is_empty() {
        return String::new();
    }
    let mut s = format!("## Scoped memory [{}]\n", scope.label());
    for m in items {
        let who = if m.attributed == "assistant" {
            "Agent"
        } else {
            "User"
        };
        s.push_str(&format!(
            "- [{who}]: {}\n",
            super::text::truncate_chars(&m.text, 500)
        ));
    }
    s
}

/// Format history entries for display.
pub struct HistoryEntry {
    pub fact_id: String,
    pub event: String,
    pub old_text: Option<String>,
    pub new_text: Option<String>,
    pub ts: i64,
}

pub fn format_history(entries: &[HistoryEntry]) -> String {
    if entries.is_empty() {
        return "No memory history.".into();
    }
    entries
        .iter()
        .map(|e| {
            let age_secs = (unix_ms() - e.ts).max(0) / 1000;
            let age = if age_secs < 60 {
                format!("{age_secs}s ago")
            } else if age_secs < 3600 {
                format!("{}m ago", age_secs / 60)
            } else {
                format!("{}h ago", age_secs / 3600)
            };
            let detail = match e.event.as_str() {
                "ADD" => e.new_text.as_deref().unwrap_or("?").to_owned(),
                "UPDATE" => format!(
                    "{} → {}",
                    e.old_text.as_deref().unwrap_or("?"),
                    e.new_text.as_deref().unwrap_or("?")
                ),
                "DELETE" => format!("deleted: {}", e.old_text.as_deref().unwrap_or("?")),
                _ => String::new(),
            };
            format!(
                "[{}] {} ({}) — {}",
                &e.fact_id[..e.fact_id.len().min(8)],
                e.event,
                age,
                super::text::truncate_chars(&detail, 120)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Format memory events summary after a learn() call.
pub fn format_events(events: &[MemoryEvent]) -> String {
    if events.is_empty() {
        return "Nothing extracted.".into();
    }
    let adds = events
        .iter()
        .filter(|e| e.event == MemoryEventKind::Add)
        .count();
    let updates = events
        .iter()
        .filter(|e| e.event == MemoryEventKind::Update)
        .count();
    let deletes = events
        .iter()
        .filter(|e| e.event == MemoryEventKind::Delete)
        .count();
    let nones = events
        .iter()
        .filter(|e| e.event == MemoryEventKind::None)
        .count();
    let mut s = format!(
        "Memory updated: {adds} added, {updates} updated, {deletes} deleted, {nones} unchanged.\n"
    );
    for e in events.iter().filter(|e| e.event == MemoryEventKind::Add) {
        s.push_str(&format!(
            "  + {}\n",
            super::text::truncate_chars(&e.text, 120)
        ));
    }
    s
}

// ── Utilities ─────────────────────────────────────────────────────────────────

fn new_uuid(ts: i64) -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    format!("m0-{:x}-{:x}", ts, nanos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extraction_parse_basic() {
        let raw = r#"{"memory":[{"text":"User likes Rust","attributed_to":"user","linked_memory_ids":[]},{"text":"Agent recommended Tokio","attributed_to":"assistant","linked_memory_ids":[]}]}"#;
        let facts = parse_extraction_response(raw).unwrap();
        assert_eq!(facts.len(), 2);
        assert_eq!(facts[0].text, "User likes Rust");
        assert_eq!(facts[1].attributed, "assistant");
    }

    #[test]
    fn extraction_parse_fenced() {
        let raw = "```json\n{\"memory\":[{\"text\":\"foo\",\"attributed_to\":\"user\",\"linked_memory_ids\":[]}]}\n```";
        let facts = parse_extraction_response(raw).unwrap();
        assert_eq!(facts.len(), 1);
    }

    #[test]
    fn learn_dedup_and_recall() {
        let db = Db::in_memory().unwrap();
        ensure_tables(&db).unwrap();

        let scope = EntityScope::for_user("alice");
        let facts = vec![
            ExtractedFact {
                text: "Alice loves hiking in the mountains".into(),
                attributed: "user".into(),
                linked_ids: vec![],
            },
            ExtractedFact {
                text: "Alice works as a Rust engineer at GhostCo".into(),
                attributed: "user".into(),
                linked_ids: vec![],
            },
        ];
        let events = ghost_mem_learn(&db, &facts, &scope).unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|e| e.event == MemoryEventKind::Add)
                .count(),
            2
        );

        // Duplicate should be NONE
        let events2 = ghost_mem_learn(&db, &facts[..1], &scope).unwrap();
        assert_eq!(events2[0].event, MemoryEventKind::None);

        // Recall finds relevant fact
        let results = ghost_mem_recall(&db, "hiking mountains", &scope, 5).unwrap();
        assert!(!results.is_empty());
        assert!(results[0].text.contains("hiking"));

        // History logged
        let hist = ghost_mem_history(&db, 10).unwrap();
        assert!(hist.iter().any(|h| h.event == "ADD"));
    }

    #[test]
    fn forget_scope() {
        let db = Db::in_memory().unwrap();
        ensure_tables(&db).unwrap();

        let scope = EntityScope::for_user("bob");
        let facts = vec![ExtractedFact {
            text: "Bob likes chess".into(),
            attributed: "user".into(),
            linked_ids: vec![],
        }];
        ghost_mem_learn(&db, &facts, &scope).unwrap();

        let n = ghost_mem_forget_scope(&db, &scope).unwrap();
        assert_eq!(n, 1);

        let all = ghost_mem_get_all(&db, &scope, 20).unwrap();
        assert!(all.is_empty());
    }

    #[test]
    fn entity_scope_label() {
        let s = EntityScope {
            user_id: Some("u1".into()),
            agent_id: Some("a1".into()),
            session_id: None,
        };
        assert_eq!(s.label(), "user:u1+agent:a1");
    }
}
