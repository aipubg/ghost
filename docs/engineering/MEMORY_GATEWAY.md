# Memory Gateway

Consolidation design for Ghost's memory subsystem. Documents what each store holds,
the overlap between stores, and a single `MemoryGateway` API that wraps them all.

## 5.1 Memory Subsystem Inventory

### `src/agent/memory.rs` — `memories` + `turns` tables

**What it holds:** Conversation turns and explicit facts (from `saveMemory` tool).
Facts are deduplicated by SHA256 of normalized text. Turns store request/answer pairs
with workflow and verified flag.

**Schema:**
- `memories(id, ts, text, source, hash)` — explicit facts
- `turns(id, ts, request, answer, workflow, verified)` — conversation turns
- FTS5 index over `memories.text` and `turns.request/answer`

**Read/write entry points:**
- `remember(db, text, source)` — insert a fact (deduped by hash)
- `facts(db, limit)` — list saved facts newest first
- `recall(db, query, ...)` — hybrid BM25 + lexical rerank search over memories + turns
- `upsert_session_work(...)` — record session work summary

**Provenance/confidence:** None — raw text, no confidence score, no provenance field.
**Expiry/retention:** None — facts persist until manually deleted.

---

### `src/agent/ghost_mem.rs` — `ghost_mem_facts` + `ghost_mem_history` tables

**What it holds:** LLM-extracted memories with entity scoping (user_id, agent_id, session_id),
attribution (user vs assistant), linked IDs (related facts), and optional expiration.
Every mutation is recorded in `ghost_mem_history` (ADD/UPDATE/DELETE/NONE).

**Schema:**
- `ghost_mem_facts(id, ts, text, hash, user_id, agent_id, session_id, attributed, linked_ids, expires_at)`
- `ghost_mem_history(id, fact_id, event, old_text, new_text, ts)`
- Unique constraint: `(hash, user_id, agent_id, session_id)`
- Indexes on `(user_id, agent_id, session_id)` and `ts DESC`

**Read/write entry points:**
- `ensure_tables(db)` — create ghost_mem tables
- `extraction_system_prompt()` / `extraction_user_msg()` — LLM extraction prompts
- `ghost_mem_recall()` — scope-filtered fact retrieval + BM25 rerank
- `ghost_mem_context_block()` — merges ghost_mem + ghost recall layers for LLM context

**Provenance/confidence:** Attribution field (`user`/`assistant`), linked_ids for related facts.
**Expiry/retention:** Optional `expires_at` field per fact; history table tracks all mutations.

---

### `src/agent/ghost_recall.rs` — `ghost_recall_facts` table

**What it holds:** Typed, confidence-scored memories with 13 categories (fact, preference,
decision, instruction, goal, commitment, error, observation, relationship, context, event,
artifact, learning). Provenance types (explicit_statement, inferred, corrected, validated,
observed, imported). Status lifecycle (Active/Expired). Sensitive redaction (API keys, tokens).

**Schema:**
- `ghost_recall_facts` — typed facts with confidence, tags, provenance, status, expiry
- Dedup by SHA256(type + normalize(content)) across both `ghost_recall_facts` and `ghost_mem_facts`

**Read/write entry points:**
- LLM extraction prompt for typed memories
- `ghost_recall_recall()` — typed query + confidence weighting
- `ghost_recall_context()` — merges typed memories into LLM context block
- `redact_sensitive()` — strips secrets before storage
- Policy prune — per-type retention windows, expired_by stamp

**Provenance/confidence:** Yes — provenance type + confidence score (0-1).
**Expiry/retention:** Yes — per-type retention windows, Active/Expired lifecycle.

---

### `src/agent/ghost_claw.rs` — `DreamDiary` + `TranscriptStore`

**What it holds:** `DreamDiary` is a SQLite confidence-scored fact store complementary to
ghost_recall. `TranscriptStore` is a per-session turn transcript store.

**Read/write entry points:**
- `DreamDiary` — confidence-scored fact CRUD
- `TranscriptStore` — per-session turn append/read

**Provenance/confidence:** Yes — confidence-scored facts.
**Expiry/retention:** Not specified.

---

### `src/agent/learning.rs` — `idle_learning_runs` table

**What it holds:** Idle learning run records (agent_id, ts, status).

**Read/write entry points:**
- `INSERT INTO idle_learning_runs(id, agent_id, ts, status)`

**Provenance/confidence:** No.
**Expiry/retention:** No.

---

### `src/agent/patterns.rs` — pattern/context stores

**What it holds:** Pattern context blocks, RL context hints, strategy outcome records.

**Read/write entry points:**
- `context_block(db, plain)` — pattern context for a request
- `rl_context_hints(db, plain)` — reinforcement learning hints
- `record_strategy_outcome(...)` — strategy execution outcome

**Provenance/confidence:** No explicit provenance.
**Expiry/retention:** No.

---

### `src/agent/playbooks.rs` — work style + playbook context

**What it holds:** Work style configurations, playbook context blocks.

**Read/write entry points:**
- `WorkStyle::load(dir).context_block()`
- `context_block(db, plain)` — playbook context

**Provenance/confidence:** No.
**Expiry/retention:** No.

---

## Overlap / Duplication

| Overlap | Stores involved |
|---------|----------------|
| Facts stored in multiple tables | `memory.rs` (`memories`), `ghost_mem.rs` (`ghost_mem_facts`), `ghost_recall.rs` (`ghost_recall_facts`), `ghost_claw.rs` (`DreamDiary`) |
| Dedup by hash | `memory.rs` (SHA256 of normalized text), `ghost_mem.rs` (UNIQUE hash+scope), `ghost_recall.rs` (SHA256 type+content across ghost_recall + ghost_mem) |
| Context injection for LLM | `memory.rs` (`recall`), `ghost_mem.rs` (`ghost_mem_context_block`), `ghost_recall.rs` (`ghost_recall_context`) |
| Confidence scoring | `ghost_recall.rs` (confidence 0-1), `ghost_claw.rs` (`DreamDiary` confidence-scored) |
| Entity scoping | `ghost_mem.rs` (user_id/agent_id/session_id) |
| Expiry/retention | `ghost_mem.rs` (expires_at), `ghost_recall.rs` (per-type retention windows) |
| Provenance/attribution | `ghost_mem.rs` (attributed user/assistant), `ghost_recall.rs` (provenance type) |
| Mutation history | `ghost_mem.rs` (ghost_mem_history table) only |

## Stores with Provenance/Confidence
- `ghost_mem.rs` — attribution (user/assistant), linked_ids
- `ghost_recall.rs` — provenance type + confidence score (0-1)
- `ghost_claw.rs` (`DreamDiary`) — confidence-scored

## Stores with Expiry/Retention
- `ghost_mem.rs` — optional `expires_at` per fact
- `ghost_recall.rs` — per-type retention windows, Active/Expired status

---

## 5.2 Memory Gateway API Design

A single `MemoryGateway` wraps all underlying stores. Each operation routes to the
appropriate store(s). This is a design document only — not yet implemented.

```rust
pub struct MemoryGateway { /* wraps Db + all store handles */ }

impl MemoryGateway {
    /// Store a fact or observation. Routes to: memories, ghost_mem_facts,
    /// ghost_recall_facts, DreamDiary depending on type.
    pub fn remember(&self, input: MemoryInput) -> Result<MemoryId>;

    /// Recall facts matching a query. Routes to: memories FTS5, ghost_mem_facts
    /// (scope-filtered), ghost_recall_facts (typed + confidence), DreamDiary.
    pub fn recall(&self, query: MemoryQuery) -> Result<Vec<MemoryRecord>>;

    /// Search across all stores with hybrid ranking.
    pub fn search(&self, query: MemoryQuery) -> Result<Vec<MemoryRecord>>;

    /// Get a single fact by ID. Routes to whichever store owns that ID.
    pub fn get(&self, id: &MemoryId) -> Result<Option<MemoryRecord>>;

    /// Update an existing fact (creates new version, marks old superseded).
    pub fn update(&self, id: &MemoryId, input: MemoryUpdate) -> Result<MemoryId>;

    /// Mark a fact as superseded by a newer version (keeps history).
    pub fn supersede(&self, old_id: &MemoryId, new_id: &MemoryId) -> Result<()>;

    /// Forget/delete a fact. Routes to all stores that may hold it.
    pub fn forget(&self, id: &MemoryId) -> Result<()>;

    /// Export all memories for a scope (user/agent/session) to a portable format.
    pub fn export(&self, scope: EntityScope) -> Result<String>; // JSON

    /// Import memories from a portable format, deduping by hash.
    pub fn import(&self, data: &str, scope: EntityScope) -> Result<usize>;
}
```

### Operation → Store Mapping

| Operation | Primary Store | Secondary Stores |
|-----------|--------------|------------------|
| remember (plain fact) | `memory.rs` (memories) | ghost_mem_facts (if scoped), ghost_recall_facts (if typed) |
| remember (typed, confidence) | `ghost_recall.rs` (ghost_recall_facts) | ghost_mem_facts (deduped by hash) |
| remember (scoped, attributed) | `ghost_mem.rs` (ghost_mem_facts) | ghost_recall_facts |
| recall (keyword search) | `memory.rs` (FTS5 BM25) | ghost_mem_facts, ghost_recall_facts |
| recall (typed + confidence) | `ghost_recall.rs` (ghost_recall_facts) | — |
| recall (scoped) | `ghost_mem.rs` (ghost_mem_facts + scope) | — |
| get by ID | All stores (check each) | — |
| update / supersede | ghost_mem.rs (history table) | ghost_recall_facts, memories |
| forget | All stores (cascade delete) | — |
| export / import | All stores (aggregate) | — |

### Mapping from Existing Functions

| Existing Function | Gateway Operation |
|-------------------|-------------------|
| `memory::remember` | `remember` (plain fact) |
| `memory::facts` | `recall` / `get` |
| `memory::recall` | `recall` (keyword) |
| `ghost_mem::extraction_*` | `remember` (LLM-extracted, scoped) |
| `ghost_mem::ghost_mem_recall` | `recall` (scoped) |
| `ghost_recall::ghost_recall_recall` | `recall` (typed + confidence) |
| `ghost_claw::DreamDiary` | `remember` / `recall` (confidence-scored) |
| `ghost_claw::TranscriptStore` | `recall` (turn transcripts) |

---

## 5.3 ghost_mem Extraction Review

**Current extraction prompt** (`ghost_mem.rs:extraction_system_prompt`):

The rule "When in doubt, extract — a redundant memory costs less than a missing one" is
permissive. It stores unverified/speculative facts without marking them as such.

**Proposed changes:**

1. **Add a confidence/provenance field** to extracted facts. The LLM should rate each
   extracted fact as `explicit_statement` (directly stated), `inferred` (implied), or
   `unverified` (speculative). Store this in `ghost_recall_facts.provenance` or a new
   field on `ghost_mem_facts`.

2. **Change "When in doubt, extract" to "When in doubt, mark as unverified"** — extract
   the fact but flag it so downstream consumers know it needs verification.

3. **Add an `attributed_to` confidence level** — distinguish facts the user stated
   themselves vs facts the assistant inferred about the user.

4. **Add source span** — record which message(s) the fact was extracted from, so it can
   be traced back.

These changes align `ghost_mem` extraction with `ghost_recall`'s provenance model
(explicit_statement | inferred | corrected | validated | observed | imported).