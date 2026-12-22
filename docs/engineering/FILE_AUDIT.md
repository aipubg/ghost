# File Audit

Inventory of every `.rs` file in `src/`, with purpose, key entry points, dependencies, side effects, test coverage, confirmed issues, and action.

## Top-level `src/`

| File | Purpose | Key entry points | Dependencies | Side effects | Tests | Issues | Action |
|------|---------|-----------------|--------------|--------------|-------|--------|--------|
| `main.rs` | App entry point, event loop, tray, window, IPC | `main()`, `AppEvent` handling | `tao`, `wry`, `windows`, all `agent::*` modules | Creates window, tray icon, WebView2, runs event loop | Inline tests | None | keep |
| `screen.rs` | Screen capture via GDI BitBlt | `capture_screen()`, `capture_region()`, `capture_rgba()` | `windows::gdi`, `png`, `scopeguard`, `uuid` | Writes PNG to temp dir | No | Fixed: unique filename (UUID) per capture (1.1) | keep |
| `tray.rs` | System tray icon + right-click menu | `start()`, `remove()`, `show_menu()` | `tao`, `windows` | Tray icon, menu, AppEvent via proxy | No | None | keep |
| `screen.rs` (see above) | | | | | | | |
| `speech.rs` | Speech output (WinRT speech synthesis) | `speak()` | `windows::media::speechsynthesis` | Audio output | No | None | keep |
| `pty.rs` | PTY (ConPTY) session management | `spawn()`, `write()`, `read()`, `close()`, `list_sessions()` | `portable-pty` | Creates PTY processes, owns child processes | Yes (lifecycle test) | Added owner field (4.1); no Job Object containment | keep |
| `python_bridge.rs` | Python helper bridge | `run_python_helper()` | `ghost.py` via subprocess | Runs ghost.py, system_monitor, process_cleanup | No | None | keep |
| `overlay.rs` | Overlay window | | | | | | keep |
| `ipc.rs` | IPC between Ghost instances | | | Named pipes/mutex | | | keep |
| `input_monitor.rs` | Input activity monitoring | `start_input_monitor()`, `get_input_snapshot()` | `device_query` | Reads keyboard/mouse state | Yes | No cancellation path; doesn't distinguish Ghost's own input (7.2) | keep |
| `hotkey.rs` | Global hotkey registration | | `windows` | Registers hotkeys | | | keep |
| `ghost_probe.rs` | Ghost probe/diagnostic | | | | | | keep |
| `ghost_ecc.rs` | ECC (agent catalog) integration | | | Reads ECC directory | | | keep |
| `winrt_interop.rs` | WinRT interop helpers | | `windows::winrt` | WinRT API calls | | | keep |
| `window_mgmt.rs` | Window management | | `windows` | Enumerates, manages windows | | | keep |
| `devserve.rs` | Dev server for UI | | | Serves UI files | | | keep |
| `desktop.rs` | Desktop helpers (clipboard, launch, close, volume, notifications) | `clipboard_get/set`, `app_launch`, `app_close`, `system_volume` | `windows` | Clipboard, processes, audio | | | keep |
| `config.rs` | Configuration | `Config` struct | serde | Reads settings.json | | admin_mode conflated (6.1 proposal) | keep |
| `cli.rs` | CLI argument parsing | | | | | | keep |
| `audio.rs` | Audio recording/playback | | `hound` | WAV file I/O | | | keep |

## `src/agent/`

| File | Purpose | Key entry points | Dependencies | Side effects | Tests | Issues | Action |
|------|---------|-----------------|--------------|--------------|-------|--------|--------|
| `actions.rs` | Action receipts, approvals, repeat guard, danger gate | `guard_repeat()`, `danger_gate()`, `approve_exact()`, `begin()`, `end()`, `classify()` | `db`, `tools`, `text`, `loop_guard`, `RunCtx` | SQLite actions/approvals tables | Yes | Fixed: admin_mode auto_approval logged (1.5), classify added (1.6), guard_repeat/danger_gate wired | keep |
| `a2a.rs` | Agent-to-agent protocol | | | HTTP/server | | | keep |
| `agent_factory.rs` | Agent creation/lifecycle | `finish_agent()` | | Creates agents | | | keep |
| `board.rs` | Notice board for background workers | `open()`, `settle()`, `settle_turn()`, `watch()`, `report_end()`, `recover()` | `db`, `text` | SQLite board_cards | Yes | Fixed: status constants (2.2), report_end in run_turn (2.1) | keep |
| `checkpoints.rs` | Checkpoint management | | | | | | keep |
| `choice.rs` | Choice/disambiguation | | | | | | keep |
| `catalog.rs` | Tool/skill catalog | | | | | | keep |
| `computer.rs` | Computer control | | | | | | keep |
| `commands.rs` | Command handling | | | | | | keep |
| `coordination.rs` | Agent coordination | | | | | | keep |
| `core_supervisor.rs` | Event bus supervision | `EVENT_BUS` | | Publishes bus events | | | keep |
| `custom_tools.rs` | Custom tool specs | | | kill_on_drop(true) | | kill_on_drop gap (4.3) | keep |
| `db.rs` | SQLite database | `Db::in_memory()`, `Db::open()` | rusqlite | SQLite DB file | | | keep |
| `drafts.rs` | Draft management | | | kill_on_drop(true) | | kill_on_drop gap (4.3) | keep |
| `documents.rs` | Document processing | | | kill_on_drop(true) | | kill_on_drop gap (4.3) | keep |
| `docs.rs` | Documentation serving | | | | | | keep |
| `exchange.rs` | Inbound exchange handling | | | | | | keep |
| `failover.rs` | Provider failover | | | | | | keep |
| `files.rs` | File system tools | | | kill_on_drop(true) | | kill_on_drop gap (4.3) | keep |
| `gateway.rs` | Model gateway | | | | | | keep |
| `ghost_claw.rs` | Model catalog, tool repair, DreamDiary, TranscriptStore, CronScheduler | `ModelCatalog`, `DreamDiary`, `TranscriptStore`, `CronScheduler` | `db`, `text` | SQLite tables | | | keep |
| `ghost_driver.rs` | WebDriver-style browser control | Session/element commands | | Browser automation | | | keep |
| `ghost_ecc.rs` | ECC agent catalog | | | Reads ECC directory | | | keep |
| `ghost_flow.rs` | Ghost Flow workflow integration | | | HTTP API calls | | | keep |
| `ghost_gui.rs` | GUI input (SendInput) | `get_cursor_pos()`, `send_input()` | `ghost_gui` | Sends mouse/keyboard input | | | keep |
| `ghost_hunt.rs` | Hunt/qa tooling | | | | | | keep |
| `ghost_mem.rs` | LLM memory extraction + entity scoping | `extraction_system_prompt()`, `ensure_tables()` | `db`, `text` | ghost_mem_facts, ghost_mem_history | | Permissive extraction prompt (5.3) | keep |
| `ghost_rank.rs` | Ranking | | | | | | keep |
| `ghost_recall.rs` | Typed confidence-scored memory | | `db`, `text` | ghost_recall_facts | | | keep |
| `ghost_sky.rs` | Browser automation (Skyvern-style) | | | Browser automation | | | keep |
| `ghost_task.rs` | Ghost task functions | | | | | | keep |
| `gmail.rs` | Gmail integration | | | Gmail API | | | keep |
| `github_setup.rs` | GitHub setup | | | | | | keep |
| `goals.rs` | Goal management | | | | | | keep |
| `grid.rs` | Screen grid utilities | `shrink()`, `draw_pointer()` | | | | | keep |
| `handover.rs` | Handover protocol | | | | | | keep |
| `hands.rs` | UI Automation desktop control | | `windows`, `ghost_gui` | UIA calls, SendInput | | COM/UIA lifecycle (7.1), window identity (7.3) | keep |
| `inbound.rs` | Inbound webhook/events | | | Webhook processing | | | keep |
| `inbound_http.rs` | HTTP inbound server | | | HTTP server | | | keep |
| `input_lock.rs` | Input locking | | | | | | keep |
| `instant.rs` | Instant actions | | | | | | keep |
| `learning.rs` | Idle learning | | | idle_learning_runs | | | keep |
| `live.rs` | Live voice (Gemini Live) | | | JobHandle for Python (4.2) | | | keep |
| `live_api.rs` | Live API | | | | | | keep |
| `loop_guard.rs` | Loop guard / duplicate detection | `canonical_json()`, `LoopGuard` | | | | | keep |
| `mcp.rs` | MCP (Model Context Protocol) | | | JobHandle (4.2), kill_on_drop(true) | | kill_on_drop gap (4.3) | keep |
| `memory.rs` | Memory: facts + turns | `remember()`, `facts()`, `recall()` | `db`, `text`, `ghost_recall` | memories, turns tables | | No provenance/confidence, no expiry | keep |
| `motor.rs` | Motor/skill refinement | | | | | | keep |
| `ocr.rs` | OCR | | `windows::media::ocr` | OCR processing | | | keep |
| `operators.rs` | Operator management | | | | | | keep |
| `openai.rs` | OpenAI provider | | | API calls | | | keep |
| `ocr.rs` | OCR | | | | | | keep |
| `outbox.rs` | Outbox messaging | | | | | | keep |
| `pdfform.rs` | PDF forms | | | kill_on_drop(true) | | kill_on_drop gap (4.3) | keep |
| `pdftext.rs` | PDF text extraction | | | | | | keep |
| `personal.rs` | Personal data paths | | | | | | keep |
| `playbooks.rs` | Playbook context | | | | | | keep |
| `planner.rs` | Planning | | | | | | keep |
| `plugins.rs` | Plugin system | | | | | | keep |
| `plugins.rs` | | | | | | | |
| `provider.rs` | LLM provider abstraction | | | API calls | | | keep |
| `profiles.rs` | Agent profiles | | | | | | keep |
| `questions.rs` | Question/answer parking | `park()`, `pending_for()` | `db` | task_questions table | | | keep |
| `runner.rs` | Background task runner | | `board`, `tasks`, `run_turn` | Board cards, tasks | | `watch()` + report_end via run_turn (2.1) | keep |
| `runs.rs` | Run handles | `RunHandle`, `start()` | | runs table | | | keep |
| `sandbox.rs` | Sandboxing | | | | | | keep |
| `selftest.rs` | Self-test | | | | Yes | | keep |
| `shield.rs` | Prompt injection/secret shielding | | | Redacts secrets | | | keep |
| `sight.rs` | Visual analysis | | | | | | keep |
| `skills.rs` | Skill management | | | | | | keep |
| `skillver.rs` | Skill verification | | | | | | keep |
| `social.rs` | Social media posting | | | Posts to social (Tier 3) | | | keep |
| `sandbox.rs` | | | | | | | |
| `studio.rs` | Studio/artifacts | | | | | | keep |
| `takeover.rs` | Takeover protocol | | | | | | keep |
| `tasks.rs` | Background task queue | `claim()`, `finish()`, `interrupt()`, `fail_with_result()` | `db` | tasks table | | | keep |
| `task_status.rs` | Unified task status | `task_status()` | `db`, `board`, `tasks`, `orchestration_store`, `runs` | Read-only | Yes | New (2.3) | keep |
| `text.rs` | Text utilities | `preview()`, `sha256_hex()`, `unix_ms()`, `normalize()` | | | | | keep |
| `toolbox.rs` | Toolbox | | | | | | keep |
| `tools.rs` | Tool registry + specs | `specs()`, `is_side_effect()`, `external()`, `once_only()`, `danger()` | All agent modules | Tool dispatch | | kill_on_drop gaps (4.3) | keep |
| `traces.rs` | Trace recording | | `db` | traces table | | | keep |
| `trajectory.rs` | | | | | | | |
| `vault.rs` | Encrypted vault | | | vault.json | | | keep |
| `voice.rs` | Voice interaction | | | | | | keep |
| `weather.rs` | Weather | | | API calls | | | keep |
| `when.rs` | Time utilities | | | | | | keep |
| `workflow.rs` | Workflow engine | | | | | | keep |
| `worklog.rs` | Work log | | | | | | keep |
| `workmethod.rs` | Work method classification | | | | | | keep |

## `src/ghosttab/`

| File | Purpose | Key entry points | Dependencies | Side effects | Tests | Issues | Action |
|------|---------|-----------------|--------------|--------------|-------|--------|--------|
| `mod.rs` | GhostTab hub, browser per agent | `Hub::isolated()`, `run()`, `Engine::start()` | `cdp`, `launch` | Browser process, profile dir | | Isolation verified (3.3) | keep |
| `cdp.rs` | Chrome DevTools Protocol connection | `Conn::connect_with_stealth()`, `call()`, `handle_event()` | `tokio_tungstenite`, `serde_json` | WebSocket to browser, CDP commands | | Fixed: dialog policy (1.2), bounded detached (1.3), TODO on timeout (3.2) | keep |
| `launch.rs` | Browser launch/attach | `spawn()`, `base_chrome_args()`, `existing()` | | Chrome process, user-data-dir | Yes | User profile attach only if GHOSTTAB_CDP_URL (3.3) | keep |
| `snapshot.rs` | Page snapshot | | | | | | keep |
| `stealth.rs` | Stealth scripts | | | Injects JS into pages | | | keep |
| `keys.rs` | Key mapping | | | | | | keep |

## Other files

| File | Purpose | Tests | Action |
|------|---------|-------|--------|
| `build.rs` | Build script (embed resources) | No | keep |
| `ghost.py` | Python helper (system_monitor, process_cleanup) | No | Fixed: process cleanup safety (1.4) |