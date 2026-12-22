# Temporal ADR

## Context

Ghost needs durable orchestration: track multi-step tasks, persist state across restarts, avoid blind repeats of external actions, and resume interrupted work.

## Current: SQLite orchestration

**Pros:**
- Zero operational overhead — no server, no cluster, no SDK to manage.
- Single binary, single SQLite file. Fits a single-user desktop app.
- Already implemented: `actions` table (receipts + unknown outcomes), `board_cards` (notice board), `tasks` (lease-based queue), `orchestration_store` (runs, events, operations, agent records).
- ACID transactions via `rusqlite`.
- Recovery on restart: `actions::recover()` marks `executing` → `unknown`; `board::recover()` marks `running` → `interrupted`.

**Cons:**
- No built-in retry with backoff, no workflow versioning, no long-running signal/wait semantics beyond what's hand-rolled.
- No distributed scheduling (not needed for single-user desktop).
- At-least-once, not exactly-once, for external effects (documented in orchestration_store.rs).

## Alternative: Temporal Rust SDK

**Pros:**
- Durable execution, automatic retries, workflow versioning, signal/wait, long timeouts.
- Exactly-once semantics for activities (with idempotency keys).
- Visibility into workflow state.

**Cons:**
- Requires Temporal server (self-hosted or Temporal Cloud) — operational burden for a desktop app.
- Rust SDK is newer and less mature than other language SDKs.
- Significant binary size and dependency addition.
- Overkill for a single-user desktop app where the user is always present to observe and intervene.

## Recommendation

**Keep SQLite orchestration.** Ghost is a single-user desktop app, not a distributed microservices platform. The user is present to observe and approve actions; blind retry without user awareness is undesirable. The existing tables (actions, board, tasks, orchestration_store) already provide:

- Durable receipts with `succeeded` / `failed` / `unknown` outcomes
- Repeat prevention via `guard_repeat()`
- Approval workflow via `approve_exact()`
- Recovery on restart via `recover()`
- Board-based status visibility via `settle_turn()` and `watch()`

If distributed orchestration is ever needed, Temporal can be reconsidered. For now: **reference only, do not adopt**.