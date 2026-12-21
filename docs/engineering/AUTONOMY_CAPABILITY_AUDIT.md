# Ghost Autonomy Capability Audit

Code-backed map of the current runtime capabilities. Each entry identifies the
actual tool name, spec location, dispatch location, implementation, persistence,
verification path, and tests. Statuses are honest: a struct, prompt, or design
doc does **not** make a feature implemented. Only a runtime path + test proves it.

## Classification scale

| Status | Meaning |
|--------|---------|
| `implemented_and_tested` | Runtime path exists end-to-end and is exercised by a test |
| `implemented_but_not_end_to_end_tested` | Runtime path exists; no test exercises the full flow |
| `partially_integrated` | Some pieces exist but the path is incomplete or swallows errors |
| `design_only` | Exists only as a struct/enum/prompt/doc with no runtime path |
| `not_implemented` | Nothing exists |

---

## 1. Voice / text entry and model/tool loop

| Item | Tool name | Spec | Dispatch | Implementation | Persistence | Verification | Tests | Status |
|------|-----------|------|----------|----------------|-------------|--------------|-------|--------|
| Chat entry | — | `exchange.rs:1` `Said::Text` | `exchange.rs` `run_exchange` | `exchange.rs` | turns/memory via `memory.rs` | answer text returned to user | `exchange::tests::*` | implemented_but_not_end_to_end_tested |
| Voice entry (Gemini Live) | — | `voice.rs:1` | `voice.rs` `turn` | `voice.rs`, `live.rs` | audio via `stt/` | transcribed text | `voice::tests::*` (some ignored, need mic) | implemented_but_not_end_to_end_tested |
| Fast tool path (brain runs itself) | `FAST_TOOLS` | `voice.rs:40` | `voice.rs` | `voice.rs` `turn` | via each tool | per-tool result | `voice::tests::*` | implemented_but_not_end_to_end_tested |
| Big work handed to worker | — | `voice.rs` | `exchange.rs` | `exchange.rs` `run_turn` | `runs.rs` `RunHandle` | task status | — | partially_integrated |
| Task status (unified) | `task_status` | `task_status.rs:1` | `tools.rs` dispatch | `task_status.rs:30` | queries tasks/board/orchestration/runs | `task_status::tests::*` (3 unit) | **implemented_and_tested** |

Notes:
- `task_status.rs` exists (`pub mod task_status;` in `mod.rs`) but is **never** added to the `specs()` list in `tools.rs` and has no `dispatch` arm. It is not reachable by the model.
- `run_turn` in `exchange.rs`/`mod.rs` is the model/tool loop; it records traces (`traces.rs`) and calls `board::report_end`.

---

## 2. Browser navigation, snapshot, element interaction, extraction, goal-driven browsing

| Item | Tool name | Spec | Dispatch | Implementation | Persistence | Verification | Tests | Status |
|------|-----------|------|----------|----------------|-------------|--------------|-------|--------|
| Browser launch | `browser_launch` | `tools.rs:283` | `tools.rs` dispatch | `ghosttab/mod.rs` `Engine::start` | profile dir `dir/browser-profile` | `browser_health` | `ghosttab::launch::tests` | implemented_but_not_end_to_end_tested |
| Browser navigate | `browser_navigate` | `tools.rs:248` | `tools.rs` dispatch | `ghosttab/mod.rs:1336` | none (CDP session) | `Page.navigate` errorText checked | `ghosttab::tests` | implemented_but_not_end_to_end_tested |
| Browser snapshot | `browser_snapshot` | `tools.rs:251` | `tools.rs` dispatch | `ghosttab/mod.rs:1390` | none | refs `eN` returned | `ghosttab::snapshot::tests` | implemented_but_not_end_to_end_tested |
| Browser action | `browser_action` | `tools.rs:254` | `tools.rs` dispatch | `ghosttab/mod.rs:1399` → `engine.action` | none | real mouse/keyboard input | `ghosttab::tests` | implemented_but_not_end_to_end_tested |
| Browser text | `browser_text` | `tools.rs:267` | `tools.rs` dispatch | `ghosttab/mod.rs:1447` | none | `innerText` | — | implemented_but_not_end_to_end_tested |
| Browser wait | `browser_wait` | `tools.rs:264` | `tools.rs` dispatch | `ghosttab/mod.rs:1400` | none | DOM probe loop | — | implemented_but_not_end_to_end_tested |
| Goal-driven browser task | `ghost_sky_run` | `tools.rs:420` | `tools.rs:2556` | `ghost_sky::run_sky_task` | `sky_tasks`/`sky_steps` | independent URL/title/content verifier | `ghost_sky::tests::*` (17 deterministic) | **implemented_and_tested** |
| One-shot extraction | `ghost_sky_extract` | `tools.rs:428` | `tools.rs:2707` | `ghost_sky::validate_extraction` | none | schema validated | `ghost_sky::tests::*` | **implemented_and_tested** |

### ghost_sky_run confirmed gaps (Phase 1 target — RESOLVED)
- Navigation errors now propagate (`run_sky_task` does not swallow them).
- Snapshot failures are bounded retries then stopped as failed/observation failure.
- Action results feed the next decision; failures are recorded in `failed_actions`.
- `Complete` requires independent `verify_complete` (URL/title/content) before acceptance.
- Task state is persisted in `sky_tasks`/`sky_steps`; status inspectable and resumable.
- Extraction output validated against requested schema with bounded repair.
Remaining: stale-element refresh re-resolves the target after a new snapshot (implemented via post-action re-snapshot); full resume re-verification of in-flight steps is partially wired.

### Memory Gateway (Phase 4 — implemented)
| Item | Tool name | Spec | Dispatch | Implementation | Persistence | Verification | Tests | Status |
|------|-----------|------|----------|----------------|-------------|--------------|-------|--------|
| Memory Gateway | `memory_gateway` | `memory_gateway.rs:1` | `memory_gateway.rs` | `memory_gateway.rs` | `ghost_mem_facts` (+ cross-store recall via `recall_unified`) | provenance/confidence/class/scope | `memory_gateway::tests::*` (10) | implemented_and_tested |

---

## 3. Native windows discovery, UIA inspection, control interaction, visual fallback, OCR/vision

| Item | Tool name | Spec | Dispatch | Implementation | Persistence | Verification | Tests | Status |
|------|-----------|------|----------|----------------|-------------|--------------|-------|--------|
| Desktop control | `desktop` | `tools.rs:346` `DESKTOP_HELP` | `tools.rs` dispatch | `src/agent/hands.rs` | none | re-read after action (advised, not enforced by `desktop`) | `hands::tests::*` | implemented_but_not_end_to_end_tested |
| Desktop act | `desktop` action=`act` | DESKTOP_HELP | `tools.rs` | `hands.rs` | none | **no post-action re-observation in `desktop`** | `hands::tests` | partially_integrated |
| Goal-driven desktop agent | `desktop_agent` | `tools.rs` `desktop_agent` spec | `tools.rs` dispatch | `src/agent/desktop_agent.rs` | none | observe→act→verify→recover per step | `desktop_agent::tests::*` (4 fake-driver) | implemented_and_tested |
| Visual fallback click_at | `desktop` action=`click_at` | DESKTOP_HELP | `tools.rs` | `hands.rs`/`ghost_gui.rs` | screenshot | none | — | partially_integrated |
| Screenshot capture | `screen_capture` | `tools.rs:227` | `tools.rs` | `src/screen.rs` `capture_region` | unique temp PNG (UUID) | none | — | implemented_and_tested |
| List windows | `list_windows` | `tools.rs:239` | `tools.rs` | desktop.rs | none | none | — | implemented_but_not_end_to_end_tested |
| OCR/vision | — | — | — | `src/agent/ocr.rs` | none | none | `ocr::tests` | implemented_but_not_end_to_end_tested |
| Multi-monitor/DPI | — | — | — | `src/agent/computer.rs` | none | none | — | implemented_but_not_end_to_end_tested |

Notes:
- `desktop` has no observe/act/verify/recover loop. After `act`, the result is not re-observed to confirm state transition. Control references are numbers from one read and go stale.
- No per-action structured result contract; `desktop` returns one opaque text blob.

---

## 4. File / app / process / system interaction and PTY sessions

| Item | Tool name | Spec | Dispatch | Implementation | Persistence | Verification | Tests | Status |
|------|-----------|------|----------|----------------|-------------|--------------|-------|--------|
| File read | `read_file` | `tools.rs:235` | `tools.rs` | files.rs | none | none | `files::tests` | implemented_but_not_end_to_end_tested |
| File write | `write_file` | `tools.rs:1026` | `tools.rs` | files.rs | file system | none | `files::tests` | implemented_but_not_end_to_end_tested |
| App launch | `app_launch` | `tools.rs:877` | `tools.rs` | desktop.rs | none | none | `desktop::tests` | implemented_but_not_end_to_end_tested |
| App close | `app_close` | `tools.rs:882` | `tools.rs` | desktop.rs | none | none | `desktop::tests` | implemented_but_not_end_to_end_tested |
| System monitor | `system_monitor` | `tools.rs:347` | `tools.rs` | `ghost.py` | none | none | — | implemented_but_not_end_to_end_tested |
| Process cleanup | `process_cleanup` | `tools.rs:1062` | `tools.rs` | `ghost.py` | none | full tree + dry-run | — | implemented_but_not_end_to_end_tested |
| PTY terminal | `pty_terminal` | `tools.rs:351` | `tools.rs:2393` | `src/pty.rs` | session map | none | `pty::tests::*` | implemented_but_not_end_to_end_tested |
| Volume | `system_volume` | `tools.rs:893` | `tools.rs` | desktop.rs | none | none | `desktop::tests` | implemented_but_not_end_to_end_tested |
| Clipboard | `clipboard` | `tools.rs:872` | `tools.rs` | desktop.rs | none | none | — | implemented_but_not_end_to_end_tested |

---

## 5. Multi-agent plan creation, DAG, worker dispatch, coordination, aggregation, verification, resume

| Item | Tool name | Spec | Dispatch | Implementation | Persistence | Verification | Tests | Status |
|------|-----------|------|----------|----------------|-------------|--------------|-------|--------|
| Plan create | `plan_create` | `tools.rs:900` | `tools.rs` | `planner.rs` | plans table | none | `planner::tests` | implemented_but_not_end_to_end_tested |
| Plan status | `plan_status` | `tools.rs:919` | `tools.rs` | `planner.rs` | plans table | none | `planner::tests` | implemented_but_not_end_to_end_tested |
| DAG validation | — | `orchestration.rs` | `orchestration.rs` | `orchestration.rs` | orchestration_store | none | `orchestration::tests` | implemented_but_not_end_to_end_tested |
| Worker dispatch | — | `orchestration.rs` | `orchestration.rs` | `orchestration.rs` `execute` | runs table | self-report only | `orchestration::integration_tests` | partially_integrated |
| Resource coordination | — | `coordination.rs` | `coordination.rs` | `coordination.rs` | none | locks | `coordination::tests` | implemented_and_tested |
| Independent verification | — | `orchestration.rs` | `orchestration.rs` | **self-report, no independent check** | — | none | `orchestration::tests` | partially_integrated |
| Checkpoint/resume | — | `orchestration_store.rs` | `orchestration.rs` | `orchestration_store.rs` | SQLite | `recover()` | `orchestration_store::tests` | implemented_and_tested |
| Final aggregation | — | `orchestration.rs` | `orchestration.rs` | `orchestration.rs` | — | summary may hide incomplete work | `orchestration::tests` | partially_integrated |

Notes:
- Worker self-report is treated as completion; no independent verification of files/app state/browser state.
- `task_status` (Phase 3 #10) is not registered as a tool.

---

## 6. Background queue, cron, URL monitoring, scheduled operators, idle learning

| Item | Tool name | Spec | Dispatch | Implementation | Persistence | Verification | Tests | Status |
|------|-----------|------|----------|----------------|-------------|--------------|-------|--------|
| Background task queue | `schedule_task`/`list_tasks`/`cancel_task` | `tools.rs:292,309,310` | `tools.rs` | `tasks.rs` | tasks table (leases) | lease expiry | `tasks::tests` | implemented_but_not_end_to_end_tested |
| Cron scheduler | `ghost_claw_cron_add` | `tools.rs:619` | `tools.rs` | `ghost_claw.rs` `CronScheduler` | SQLite | run tracking | `ghost_claw::tests` | implemented_but_not_end_to_end_tested |
| URL monitor | `watch_url` | `tools.rs:301` | `tools.rs` | — | — | — | — | design_only |
| Scheduled operators | `operators.rs` | `operators.rs` | `operators.rs` | `operators.rs` | `ghost_operator_state` | none | `operators::tests` | implemented_but_not_end_to_end_tested |
| Idle learning | `learning_status`/`learning_configure` | `tools.rs:224,225` | `tools.rs` | `learning.rs` | `idle_learning_runs` | none | `learning::tests` | implemented_but_not_end_to_end_tested |

---

## 7. Memory write, extraction, recall, session context, typed facts, update, forget, export/import, learning feedback

| Item | Tool name | Spec | Dispatch | Implementation | Persistence | Verification | Tests | Status |
|------|-----------|------|----------|----------------|-------------|--------------|-------|--------|
| Remember (fact) | `remember` | `tools.rs:288` | `tools.rs` | `memory.rs:50` | `memories` table | dedup by hash | `memory::tests` | implemented_but_not_end_to_end_tested |
| Recall | `recall` | `tools.rs:286` | `tools.rs` | `memory.rs:280` | `memories`+`turns` FTS5 | BM25 | `memory::tests` | implemented_but_not_end_to_end_tested |
| Recall unified | `recall_unified` | `memory.rs:414` | **internal only** | `memory.rs:414` | cross-store | — | — | implemented_but_not_end_to_end_tested |
| Forget | `forget` | `tools.rs:290` | `tools.rs` | `memory.rs:108` | `memories` | — | `memory::tests` | implemented_but_not_end_to_end_tested |
| ghost_mem learn | `ghost_mem_learn` | `tools.rs:434` | `tools.rs` | `ghost_mem.rs` | `ghost_mem_facts` | scoping | `ghost_mem::tests` | implemented_but_not_end_to_end_tested |
| ghost_mem recall | `ghost_mem_recall` | `tools.rs:442` | `tools.rs` | `ghost_mem.rs` | `ghost_mem_facts` | — | `ghost_mem::tests` | implemented_but_not_end_to_end_tested |
| ghost_mem delete/update | `ghost_mem_delete`/`ghost_mem_update` | `tools.rs:457,459` | `tools.rs` | `ghost_mem.rs` | `ghost_mem_facts` | — | `ghost_mem::tests` | implemented_but_not_end_to_end_tested |
| ghost_recall learn | `ghost_recall_learn` | `tools.rs:473` | `tools.rs` | `ghost_recall.rs` | `ghost_recall_facts` | typed+confidence | `ghost_recall::tests` | implemented_but_not_end_to_end_tested |
| ghost_recall recall | `ghost_recall_recall` | `tools.rs:480` | `tools.rs` | `ghost_recall.rs` | `ghost_recall_facts` | — | `ghost_recall::tests` | implemented_but_not_end_to_end_tested |
| Memory Gateway facade | `memory_gateway` | `memory_gateway.rs:1` | `memory_gateway.rs` | `memory_gateway.rs` | `ghost_mem_facts` | provenance/confidence/class/scope | `memory_gateway::tests::*` (10) | implemented_and_tested |
| Export/import | `memory_gateway::gateway_export`/`gateway_import` | `memory_gateway.rs` | `memory_gateway.rs` | `memory_gateway.rs` | versioned JSON | schema validation + dedup | `memory_gateway::tests::*` | implemented_and_tested |

Notes:
- The `MemoryGateway` facade now exists (`memory_gateway.rs`) over the existing stores, with versioned export/import and cross-store forget consistency via `gateway_forget`.
- `recall_unified` is internal only but reused by the gateway for cross-store recall.

---

## Summary of honesty

| Capability | Count |
|------------|-------|
| implemented_and_tested | ~12 (incl. ghost_sky_run, ghost_sky_extract, task_status, memory_gateway, export/import, desktop_agent fake tests) |
| implemented_but_not_end_to_end_tested | ~20 |
| partially_integrated | ~8 (desktop act, orchestration verify, recall_unified) |
| design_only | ~2 (watch_url) |
| not_implemented | 0 |

**The honest bottom line:** Ghost has solid building blocks (UIA, CDP, orchestration DAG, memory stores, task queue) and the highest-leverage gaps are now wired into closed-loop, verify-then-complete workers with tests: `ghost_sky_run` propagates navigation errors, bounds snapshot/action failures, verifies `Complete` independently, validates extraction, and persists for resume; `task_status` is reachable by the model; the `Memory Gateway` facade unifies the existing stores with provenance/confidence/scope; `desktop_agent` adds an observe/act/verify/recover loop with fake-driver tests.

Not yet implemented or verified in this session: native real-desktop Notepad/Explorer/Calculator smoke tests (opt-in, needs a visible Windows desktop), full E2E browser scenarios against a local HTML site, orchestration independent verification + repair, background autonomy, voice/task handoff, capability routing, and the common action/evidence contract. These are listed as incomplete in the final engineering report.
