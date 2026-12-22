# Ghost — Remaining Engineering Work

**Repository:** `E:\ghost` (https://github.com/aipubg/ghost.git)  
**Branch:** `engineering/reliability-audit` (3 fixes already committed here)  
**Base commit:** `8e66703`  
**Date:** 2026-12-21

---

## What is already done (do NOT redo these)

These 3 fixes are already applied on the `engineering/reliability-audit` branch:

1. **admin_mode no longer bypasses `guard_repeat`** (`src/agent/actions.rs`):  
   `guard_repeat()` used to return immediately when `admin_mode == true`, skipping all duplicate-action checks. Now it runs the check always — background tasks are refused, foreground unknown-outcome repeats are auto-approved in admin mode (instead of asking), but the action journal stays accurate.

2. **`once_only` now classifies the `desktop` tool by action** (`src/agent/actions.rs`):  
   The generic `desktop` tool can do both harmless clicks and non-idempotent sends. `once_only()` now checks the `action`/`step`/`description` parameters for send/submit/publish/delete/pay keywords.

3. **`settle_turn` no longer treats `reached_end == None` as "done"** (`src/agent/board.rs`):  
   When a turn completes without calling `report_end()`, the board now records `"partial"` instead of `"done"`. Only `reached_end == Some(true)` produces `"done"`. Test updated.

---

## Rules

- Work on the `engineering/reliability-audit` branch. Keep `main` recoverable.
- Make checkpoint commits after each coherent fix.
- Do NOT build or run `cargo build` / `build-local.ps1` unless explicitly asked. `cargo test` is fine.
- Do NOT put example names from prompts (MLS, WhatsApp, etc.) into code, comments, or tests.
- Do NOT copy code from Roamies (AGPL).
- Do NOT print, log, or include in any file: API keys, secrets, browser database contents, personal memory contents, vault.json values, or browsing history.
- Do NOT delete `dist/Ghost/data` — the user's live data is there.
- Rust build output goes to `E:\ghost-delete\target` (configured in `.cargo/config.toml`).
- `.tools/` and `dist/` are in the repo intentionally; don't remove them.

---

## PHASE 1 — Critical code fixes (do these first)

### 1.1 Screenshot filename collision
**File:** `src/screen.rs`, function `capture_region`  
**Bug:** Line 27 writes every capture to a fixed path `ghost_screen.png` in `std::env::temp_dir()`. Concurrent captures overwrite each other.  
**Fix:** Use a unique filename per capture — UUID or timestamp. Example:
```rust
let out_path = std::env::temp_dir().join(format!("ghost_screen_{}.png", uuid::Uuid::new_v4().simple()));
```
**Check:** Search all callers of `capture_region` and `capture_screen` to make sure they don't hardcode the old path. Update them if needed.

### 1.2 Browser dialog auto-accept policy
**File:** `src/ghosttab/cdp.rs`, function `handle_event`, the `Page.javascriptDialogOpening` branch (around line 245)  
**Bug:** Every JavaScript dialog (alert, confirm, prompt) is auto-accepted with `accept: true`. A destructive `confirm("Delete all data?")` would be blindly accepted.  
**Fix:** 
- `alert` → accept (safe, just an info box).
- `confirm` → **dismiss** (`accept: false`). Log the dialog text so the orchestrator can see what was declined.
- `prompt` → **dismiss** (`accept: false`). Log the dialog text.
- `beforeunload` → accept (so navigation isn't blocked).

The log line should include the dialog type and message text. Example:
```
[dialog:confirm] "Are you sure you want to delete?" (dismissed — confirm dialogs are not auto-accepted)
```

### 1.3 CDP unbounded event channel
**File:** `src/ghosttab/cdp.rs`  
**Bug:** The `Logs.created` vector and `by_session` deques grow. `created` is bounded at 64 (line 328) and `by_session` at 300 per session. But `detached` has no bound.  
**Fix:** Bound `detached` the same way — cap at 64 entries, drop oldest.

### 1.4 Process cleanup safety (`ghost.py`)
**File:** `ghost.py`, function `process_cleanup`  
**Bug per the audit prompt:** 
- It builds `ghost_pids` from processes named `ghost.exe`, then only protects direct children. Grandchildren (Ghost → PowerShell → Chrome) can be incorrectly treated as user processes.
- Threshold-based cleanup can consider unrelated apps when `target` is empty.
- It calls `terminate()`/`kill()` and immediately claims memory was reclaimed without waiting for exit.

**Fix:**
- Build a full process tree using `psutil.Process.children(recursive=True)` for each ghost PID. Protect the entire tree.
- When `target` is empty, default to dry-run/report-only — never terminate arbitrary processes.
- After calling `terminate()`, wait with `psutil.wait_procs(procs, timeout=5)` before reporting memory reclaimed. Only count RSS of processes that actually exited.
- Add a `--dry-run` flag that only reports what would be cleaned.

### 1.5 Admin mode + approve_exact interaction
**File:** `src/agent/actions.rs`, function `approve_exact` (line 425)  
**Current:** `if ctx.cfg.admin_mode { return decide(..., true, ...); }` — admin mode auto-approves all exact approvals.  
**Fix:** Keep this for Tier 0/1 actions (read-only, reversible). For Tier 2+ (external side effects, destructive), admin_mode should still auto-approve but log the auto-approval explicitly in the approval record. Add a column or status value like `"auto_approved_admin"` so the audit trail shows it wasn't a human yes.

### 1.6 Action classification metadata
**File:** `src/agent/actions.rs`  
**Add** a function that classifies any tool+input into risk metadata:
```rust
pub struct ActionMeta {
    pub read_only: bool,
    pub reversible: bool,
    pub idempotent: bool,
    pub external_side_effect: bool,
    pub requires_confirmation: bool,
    pub requires_verification: bool,
}

pub fn classify(tool: &str, input: &Value) -> ActionMeta { ... }
```
Use the existing `once_only`, `external`, `danger`, and `tracked` functions as building blocks. Wire this into `guard_repeat` and `danger_gate` so classification is consistent.

---

## PHASE 2 — Board and task state fixes

### 2.1 Ensure all orchestration paths call `report_end`
**Files:** Search for all callers of `board::settle_turn` and `board::watch`. Every orchestration/runner path that wraps a turn in `watch()` should call `report_end(true)` on success or `report_end(false)` on partial completion. Grep for `board::watch` and trace each call site.

### 2.2 Board status vocabulary
**File:** `src/agent/board.rs`  
The `Card.status` field uses string literals. Add constants:
```rust
pub const RUNNING: &str = "running";
pub const DONE: &str = "done";
pub const PARTIAL: &str = "partial";
pub const NEEDS_USER: &str = "needs_user";
pub const FAILED: &str = "failed";
pub const INTERRUPTED: &str = "interrupted";
pub const CANCELLED: &str = "cancelled";
pub const CLOSED: &str = "closed";
```
Replace all string literals in this file with these constants. Don't change other files yet — that's a bigger refactor.

### 2.3 Task state reconciliation
**Files:** `src/agent/board.rs`, `src/agent/tasks.rs`, `src/agent/runner.rs`, `src/agent/orchestration_store.rs`  
Create `src/agent/task_status.rs` — a single function that queries all stores and returns a unified status for any task/run. Gemini should call this before answering "what is the background agent doing?"

---

## PHASE 3 — Screenshot, screen, and browser reliability

### 3.1 Screenshot callers audit
After fixing 1.1, grep for `capture_screen`, `capture_region`, `ghost_screen.png` across the entire codebase and update any hardcoded path references.

### 3.2 CDP timeout reconciliation
**File:** `src/ghosttab/cdp.rs`, `call()` function  
After a timeout, the code removes the pending entry and bails. But the browser may still execute the command. Add a comment/TODO and ensure callers that do non-idempotent CDP actions (like `Page.navigate`, `Runtime.evaluate` with side effects) check the browser state before retrying.

### 3.3 Browser session isolation audit
**Files:** `src/ghosttab/launch.rs`, `src/ghosttab/mod.rs`  
Verify that each orchestration agent gets its own browser profile directory. Document the isolation boundary. Check that the user's personal Chrome profile is never attached unless explicitly configured.

---

## PHASE 4 — Process and PTY safety

### 4.1 PTY session ownership
**File:** `src/pty.rs`  
Verify that every PTY session records its owning task/agent ID. Add fields if missing. Ensure one agent cannot write into another agent's terminal.

### 4.2 Job Object containment
**Files:** `src/main.rs`, `src/python_bridge.rs`, `src/pty.rs`  
Check whether Ghost-spawned child processes (Python helpers, shell commands, Chrome) are assigned to a Windows Job Object. If not, add Job Object assignment for Ghost-owned process trees so that killing the parent also kills descendants.

### 4.3 `kill_on_drop` audit
Grep for `kill_on_drop(true)` in the codebase. For each use, verify that child processes spawned by the direct child (grandchildren) would also be terminated. If not, note it as a gap.

---

## PHASE 5 — Memory gateway consolidation

### 5.1 Memory subsystem inventory
**Files:** `src/agent/memory.rs`, `src/agent/ghost_mem.rs`, `src/agent/ghost_recall.rs`, `src/agent/ghost_claw.rs`, `src/agent/learning.rs`, `src/agent/patterns.rs`, `src/agent/playbooks.rs`  
Read each file. Document in `docs/engineering/MEMORY_GATEWAY.md`:
- What each store holds.
- Schema/tables.
- Read/write entry points.
- Overlap/duplication between stores.
- Which stores have provenance/confidence fields.
- Which stores have expiry/retention.

### 5.2 Memory Gateway API design
Create `docs/engineering/MEMORY_GATEWAY.md` with the design for a single `MemoryGateway` API that wraps all stores. Operations: `remember`, `recall`, `search`, `get`, `update`, `supersede`, `forget`, `export`, `import`. Each operation routes to the appropriate underlying store. Do NOT implement yet — just design the API and document which existing functions map to it.

### 5.3 ghost_mem extraction review
**File:** `src/agent/ghost_mem.rs`  
The extraction prompt is noted as permissive ("when in doubt, extract"). Review it. If it stores unverified/speculative facts without marking them as such, propose specific changes to add provenance.

---

## PHASE 6 — Security and permissions

### 6.1 Admin mode separation
**File:** `src/config.rs`  
Document the current meaning of `admin_mode` and propose splitting it into:
- `elevated_process` (OS-level UAC elevation)
- `tool_permissions` (which tools are allowed)
- `auto_approve_actions` (skip confirmation prompts)
- `skip_sandbox` (bypass sandbox restrictions)

Don't implement the split — just write the proposal in `docs/engineering/SECURITY_AND_DATA_HANDLING.md`.

### 6.2 Permission tier matrix
Create `docs/engineering/SECURITY_AND_DATA_HANDLING.md` with a table of every tool (from `src/agent/tools.rs`) and its risk tier:
- Tier 0: Read-only
- Tier 1: Reversible, low-impact
- Tier 2: External/user-visible side effects
- Tier 3: Destructive/privileged

### 6.3 Secret scan
Run a secret scanner on the source code (not `dist/` or `.tools/`). Report any real credentials found. The earlier scan found only test tokens — verify this still holds after recent changes.

---

## PHASE 7 — Windows runtime and input

### 7.1 COM/UIA lifecycle audit
**Files:** `src/agent/hands.rs`, `src/agent/computer.rs`, `src/desktop.rs`, `src/window_mgmt.rs`  
Check:
- COM initialization per thread (is `CoInitializeEx` called correctly?).
- UIA client lifetime and timeout.
- Whether blocking UIA calls happen on Tokio executor threads (they shouldn't).
- Handle cleanup on shutdown.

### 7.2 Input monitor privacy
**File:** `src/input_monitor.rs`  
Verify that:
- Raw keystrokes are NOT recorded.
- Only activity metadata (is the user active? timing) is collected.
- Ghost's own `SendInput` actions are distinguishable from user input.
- There's a shutdown/cancellation path.
- In-memory event history is bounded.

### 7.3 Window identity validation
**File:** `src/agent/hands.rs`  
Verify that before every desktop action, the target window's HWND, PID, and process identity are revalidated. Document any gaps.

---

## PHASE 8 — Full file audit and engineering docs

### 8.1 File inventory
Create `docs/engineering/FILE_AUDIT.md`. For every `.rs` file in `src/`, record:
- Path
- Purpose (1 line)
- Key functions/entry points
- Dependencies (other modules it calls)
- Side effects (files, DB, network, OS APIs)
- Test coverage (has inline tests? how many?)
- Confirmed issues found
- Action: keep / refactor / consolidate

### 8.2 Architecture document
Create `docs/engineering/ARCHITECTURE.md` describing:
- The conversation plane (Gemini → tools → user)
- The orchestration plane (tasks, DAGs, agents)
- The execution plane (browser, desktop, shell, Python)
- The memory plane (all stores)
- The supervision plane (board, runner, health)

### 8.3 Dependency decisions
Create `docs/engineering/DEPENDENCY_DECISIONS.md`. For each reference project listed in the original prompt (Temporal, Skyvern, PinchTab, Browser Use, etc.), record:
- What problem it solves
- Which Ghost module already solves the same problem
- Decision: adopt / reference only / reject
- Reason

### 8.4 Temporal ADR
Create `docs/engineering/TEMPORAL_ADR.md`. Compare:
- Current SQLite orchestration (pros/cons)
- Temporal Rust SDK (pros/cons)
- Recommendation for a single-user desktop app

### 8.5 Test plan
Create `docs/engineering/TEST_PLAN.md` listing:
- All test scenarios from Sections 23.1–23.7 of the original prompt
- Which ones are already covered by existing tests
- Which ones need new tests
- Priority order

---

## PHASE 9 — CI and packaging

### 9.1 `.gitignore` for data
Add these patterns to `.gitignore` (they're currently missing):
```
dist/Ghost/data/browser-profile/
dist/Ghost/data/webview2/
dist/Ghost/data/memory_vault/
dist/Ghost/data/vault.json
dist/Ghost/data/settings.json
dist/Ghost/data/mcp.json
dist/Ghost/data/ghost.log
```
**Important:** Only add to `.gitignore`. Do NOT `git rm` these files — the user said no changes to the data exposure for now.

### 9.2 Build script portability
**Files:** `dev.ps1`, `build-local.ps1`, `make-portable.ps1`  
Check for hardcoded machine-specific paths (like `C:\msys64\mingw64\bin`). Replace with detection logic or document as requirements.

### 9.3 make-portable safety
**File:** `make-portable.ps1`  
Add a check: if the `data` directory being packaged contains `Login Data`, `Cookies`, `vault.json`, or `ghost_memory.db`, warn and ask before including them. This prevents accidentally shipping a developer's live profile in a release.

### 9.4 GitHub Actions CI
Create `.github/workflows/ci.yml`:
- Runs on `windows-latest`
- Steps: `cargo fmt --check`, `cargo clippy`, `cargo test`
- Python checks: `py_compile` on all `.py` files
- Secret scan on source files

---

## Verification checklist (after all phases)

Run these and report results:

```powershell
# Rust tests
$env:GCC_EXEC_PREFIX='E:/ghost/.tools/mingw/lib/gcc/'
cargo test 2>&1

# Python tests  
E:\ghost\.tools\python311\python.exe -m py_compile ghost.py
E:\ghost\.tools\python311\python.exe -m unittest discover -s E:\ghost\stt -p "test_*.py"

# Check no secrets in source
Select-String -Path (Get-ChildItem src -Recurse -Filter *.rs) -Pattern 'AIza|sk-|ghp_|AKIA' -CaseSensitive
```

For each fix, state: `CONFIRMED` (bug verified), `FIXED` (code changed), `TESTED` (test passes), or `PROPOSED` (design only).
