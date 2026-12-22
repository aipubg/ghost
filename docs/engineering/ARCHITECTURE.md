# Architecture

Ghost is a native AI assistant for Windows (Rust + WebView2). Four planes plus a supervision plane.

## 1. Conversation plane (Gemini → tools → user)

The user talks to Gemini (the chat brain). Gemini selects and calls tools. Tool results flow back to Gemini, which presents answers to the user.

- `src/main.rs` — tao event loop, WebView2 window, tray icon, IPC. `AppEvent` is the message bus between UI and agent.
- `src/agent/exchange.rs` — inbound request handling: parses user text, checks tool gate, hands to `run_turn()`.
- `src/agent/mod.rs` — `run_turn()`: routes request to workflow (quick vs orchestrate), executes, records traces, calls `board::report_end()`.
- `src/agent/tools.rs` — tool registry (~200 tools). Each tool has a spec (name, description, schema, required args). `is_side_effect()`, `external()`, `once_only()`, `danger()` classify tools.
- `src/agent/actions.rs` — action receipts (actions table), approvals (approvals table), `guard_repeat()` (no blind repeats), `danger_gate()` (confirm catastrophic), `approve_exact()` (user approval), `classify()` (ActionMeta risk metadata).
- `src/ghosttab/mod.rs` — browser automation hub (one browser per agent, isolated or shared). CDP connection via `cdp.rs`.
- `src/agent/hands.rs` — UI Automation desktop control (buttons, fields, menus) via Win32 COM/UIA.

## 2. Orchestration plane (tasks, DAGs, agents)

- `src/agent/tasks.rs` — background task queue with leases (claim/finish/interrupt/cancel). Tasks table: id, kind, title, prompt, status, lease, next_run_at, failures, result, error.
- `src/agent/orchestration.rs` — durable orchestration: plan jobs, execute nodes, verify artifacts, persist state. `execute()` / `continue_run()` return `Outcome { answer, reached_end, trace }`.
- `src/agent/orchestration_store.rs` — orchestration_runs, orchestration_events, orchestration_operations, orchestration_agent_records tables. At-least-once inter-agent bus, idempotency journal.
- `src/agent/runs.rs` — `RunHandle`: started run with cancellation token. `start()` / `finish()`.
- `src/agent/runner.rs` — background runner: claims tasks, wraps `run_turn()` in `board::watch()`, handles `reached_end`.
- `src/agent/agent_factory.rs` — creates persistent specialist/child agents.
- `src/agent/planner.rs` — planning (dependency-aware task plans).
- `src/agent/coordination.rs` — multi-agent coordination.

## 3. Execution plane (browser, desktop, shell, Python)

- `src/ghosttab/` — Chrome/Edge via CDP. `launch.rs` starts browser on `dir/browser-profile` (Ghost's own profile, not user's). `cdp.rs` handles CDP events, JavaScript dialogs (alert=accept, confirm/dismiss, prompt=dismiss, beforeunload=accept).
- `src/agent/hands.rs` — UI Automation control of other apps' windows. `ghost_gui.rs` sends real mouse/keyboard input.
- `src/desktop.rs` — clipboard, app launch/close, volume, notifications.
- `src/pty.rs` — PTY (ConPTY) sessions for interactive shell. `spawn()`/`write()`/`read()`/`close()`.
- `src/agent/computer.rs` — computer control (mouse, keyboard, screen).
- `ghost.py` — Python helpers: `system_monitor()` (CPU/memory/disk), `process_cleanup()` (process termination with full tree protection, dry-run default).

## 4. Memory plane (all stores)

- `src/agent/memory.rs` — `memories` + `turns` tables. FTS5 BM25 keyword search. No provenance/confidence, no expiry.
- `src/agent/ghost_mem.rs` — `ghost_mem_facts` + `ghost_mem_history`. LLM-extracted, entity-scoped (user/agent/session), attributed (user/assistant), linked_ids, expires_at, history.
- `src/agent/ghost_recall.rs` — `ghost_recall_facts`. Typed (13 categories), confidence-scored, provenance-typed, Active/Expired lifecycle, sensitive redaction.
- `src/agent/ghost_claw.rs` — `DreamDiary` (confidence-scored facts), `TranscriptStore` (per-session turns), `CronScheduler` (cron jobs).
- `src/agent/learning.rs` — `idle_learning_runs`.
- `src/agent/patterns.rs` — pattern context, RL hints, strategy outcomes.
- `src/agent/playbooks.rs` — work style, playbook context.
- `src/agent/vault.rs` — encrypted vault (vault.json).

## 5. Supervision plane (board, runner, health)

- `src/agent/board.rs` — notice board: `board_cards` table (id, title, goal, status, body, question, run_id, handle). Statuses: running, done, partial, needs_user, failed, interrupted, cancelled, closed. `settle_turn()` records outcome from `reached_end`. `watch()` captures `report_end()` result.
- `src/agent/task_status.rs` — `task_status()`: unified status across tasks, board, orchestration_runs, runs tables (2.3).
- `src/agent/core_supervisor.rs` — event bus (`EVENT_BUS`): TaskStarted, TaskCompleted, ModelAssigned, etc.
- `src/agent/motor.rs` — skill refinement from action history.

## Data flow

```
User request
    → exchange.rs (tool gate)
    → run_turn() (workflow route)
        → quick: workflow::execute()
        → orchestrate: orchestration::execute() (plan → jobs → verify)
            → tools (browser, desktop, shell, Python, memory)
    → run_turn calls board::report_end(completed)
    → runner/board: settle_turn() records done/partial/failed
    → Gemini presents answer to user
```

## Trust boundaries

- Ghost's own browser profile: `dir/browser-profile`, never the user's personal Chrome/Edge unless `GHOST_TAB_CDP_URL` is explicitly set.
- PTY sessions: owned by Ghost, `close()` kills the child. No Job Object containment yet (gap).
- Job Object containment: implemented for MCP servers (mcp.rs `JobHandle`) and live voice (live.rs `JobHandle`). Not yet for PTY or shell commands.
- Secrets: never logged. `shield.rs` redacts API keys/tokens before storage.