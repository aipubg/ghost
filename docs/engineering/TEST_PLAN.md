# Test Plan

Test scenarios from the engineering reliability audit. Priority: P0 (critical, must pass) → P3 (nice to have).

## Already covered by existing tests

| Scenario | File | Status |
|----------|------|--------|
| `danger()` flags catastrophic actions | `src/agent/actions.rs::danger_flags_only_catastrophic_actions` | Pass |
| Receipts classify unknown + recover | `src/agent/actions.rs::receipts_classify_unknown_and_recover` | Pass |
| Approvals bind to arguments + decide once | `src/agent/actions.rs::approvals_bind_to_arguments_and_decide_once` | Pass |
| Board results wait until told | `src/agent/board.rs::results_wait_until_told_and_are_not_repeated_forever` | Pass |
| Board question stays until answered | `src/agent/board.rs::a_question_stays_until_answered` | Pass |
| Board: orchestrator pinned not overwritten | `src/agent/board.rs::what_the_orchestrator_pinned_is_not_overwritten` | Pass |
| Board: restart marks running work interrupted | `src/agent/board.rs::restart_marks_running_work_interrupted` | Pass |
| Board: cards found by words only when unambiguous | `src/agent/board.rs::cards_are_found_by_words_only_when_unambiguous` | Pass |
| Board: watch tells whether turn reached end | `src/agent/board.rs::watch_tells_whether_the_turn_reached_its_end` | Pass |
| Board: scope names the card | `src/agent/board.rs::scope_names_the_card` | Pass |
| PTY lifecycle: spawn/write/read/close | `src/pty.rs::test_pty_lifecycle_spawn_write_read_close` | Pass |
| PTY: finished/oldest terminals make room | `src/pty.rs::finished_and_oldest_terminals_make_room` | Pass |
| Input monitor: event capacity limit | `src/input_monitor.rs::test_push_event_capacity_limit` | Pass |
| Input monitor: snapshot | `src/input_monitor.rs::test_get_input_snapshot` | Pass |
| Input monitor: activity bounds | `src/input_monitor.rs::test_get_recent_activity_bounds` | Pass |
| Launch: extensions enabled in args | `src/ghosttab/launch.rs::extensions_are_enabled_in_launch_args` | Pass |

## Need new tests

| Scenario | Priority | Description |
|----------|----------|-------------|
| Screenshot unique filename | P0 | `capture_region()` called concurrently produces distinct filenames; no `ghost_screen.png` hardcoded path. |
| CDP dialog policy | P0 | `confirm` → dismissed (accept:false) + logged; `prompt` → dismissed + logged; `alert` → accepted; `beforeunload` → accepted. Log line includes type and message text. |
| CDP detached bounded | P0 | `Target.detachedFromTarget` entries capped at 64, oldest dropped. |
| `process_cleanup` dry-run | P0 | `--dry-run` reports but does not terminate. Empty target defaults to dry-run. |
| `process_cleanup` full tree | P0 | Ghost's entire process tree (children recursive) is protected; grandchildren not terminated. |
| `process_cleanup` wait-for-exit | P0 | After `terminate()`, waits with `wait_procs(timeout=5)`; only counts RSS of exited procs. |
| `approve_exact` admin_mode Tier 2 | P0 | Admin mode auto-approves Tier 2+ tools with status `auto_approved_admin` (not `approved`). |
| `classify()` ActionMeta | P0 | Returns correct read_only/reversible/idempotent/external_side_effect/requires_confirmation/requires_verification for sample tools. |
| Board status constants | P0 | All status string literals in board.rs use constants (RUNNING, DONE, PARTIAL, etc.). |
| `task_status()` unified | P1 | Queries tasks + board + orchestration_runs + runs, returns unified status. |
| PTY owner field | P1 | `PtyInfo.owner` and `ActiveSession.owner` populated; `spawn(owner, ...)` accepts owner. |
| Job Object containment | P1 | PTY/spawn processes assigned to Job Object with KILL_ON_JOB_CLOSE (Windows). |
| kill_on_drop grandchildren | P2 | Verify kill_on_drop(true) does NOT kill grandchildren; document gap. |
| Secret scan CI | P0 | CI scans src/ for AIza|sk-|ghp_|AKIA patterns; no real credentials. |
| py_compile ghost.py | P0 | `python -m py_compile ghost.py` passes. |
| py_compile stt tests | P0 | `python -m unittest discover -s stt -p "test_*.py"` passes. |

## Priority order

P0: screenshot unique filename, CDP dialog policy, CDP detached bounded, process_cleanup dry-run, process_cleanup full tree, process_cleanup wait-for-exit, approve_exact admin Tier 2, classify(), board constants, secret scan CI, py_compile.

P1: task_status() unified, PTY owner field, Job Object containment.

P2: kill_on_drop grandchildren verification.

P3: Additional property-based tests for `classify()`, fuzz tests for `danger()`.

## Running tests

```powershell
# Rust tests
$env:GCC_EXEC_PREFIX='E:/ghost/.tools/mingw/lib/gcc/'
cargo test 2>&1

# Python tests
E:\ghost\.tools\python311\python.exe -m py_compile ghost.py
E:\ghost\.tools\python311\python.exe -m unittest discover -s E:\ghost\stt -p "test_*.py"

# Secret scan on source
Select-String -Path (Get-ChildItem src -Recurse -Filter *.rs) -Pattern 'AIza|sk-|ghp_|AKIA' -CaseSensitive
```