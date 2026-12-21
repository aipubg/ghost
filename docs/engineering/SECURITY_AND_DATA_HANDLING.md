# Security and Data Handling

## 6.1 Admin Mode Separation (Proposal — Not Implemented)

**Current meaning of `admin_mode`** (src/config.rs): A single boolean flag that, when true,
causes Ghost to auto-approve all actions (`approve_exact` at src/agent/actions.rs:458),
bypass confirmation prompts (`guard_repeat` at src/agent/actions.rs:331), and skip
catastrophic-action checks (`danger_gate` at src/agent/actions.rs:282). It conflates OS-level
privilege with tool permission and confirmation skipping.

**Proposed split** into four independent flags:

| Flag | Meaning | Default |
|------|---------|---------|
| `elevated_process` | Ghost process runs with OS-level UAC elevation (Administrator token). Allows writing to protected locations, loading drivers, etc. | false |
| `tool_permissions` | Which tools are allowed at all (allowlist/denylist by name or tier). | all tools |
| `auto_approve_actions` | Skip confirmation prompts for actions below a risk tier. | false |
| `skip_sandbox` | Bypass sandbox restrictions (PTY, browser profile isolation, Job Object containment). | false |

**Rationale:** An admin user may want to run Ghost elevated (to write to C:\Windows) without
auto-approving destructive social posts. Or may want to auto-approve Tier 0/1 actions without
granting OS elevation. Splitting the flag makes the audit trail explicit: `approve_exact` now
records `auto_approved_admin` status for Tier 2+ actions (src/agent/actions.rs:458-460) so it
is distinguishable from a human yes.

## 6.2 Permission Tier Matrix

Every tool from `src/agent/tools.rs`, classified by risk tier:

| Tool | Tier | Rationale |
|------|------|-----------|
| agent_update | 1 | Changes agent state, reversible |
| learning_status | 0 | Read-only |
| learning_configure | 1 | Changes learning settings, reversible |
| agent_create | 2 | Creates persistent agent with memory |
| screen_capture | 1 | Captures screen (privacy-sensitive), reversible |
| see_screen | 0 | Read-only screen text |
| read_file | 0 | Read-only file access |
| list_dir | 0 | Read-only directory listing |
| list_windows | 0 | Read-only window list |
| web_search | 0 | Read-only web search |
| weather | 0 | Read-only weather API |
| fetch_url | 0 | Read-only fetch (data, not instructions) |
| public_api_fetch | 0 | Read-only public API GET |
| public_api_search | 0 | Read-only catalog search |
| browser_navigate | 2 | Navigates browser (external side effect) |
| browser_snapshot | 0 | Read-only page inspection |
| browser_action | 2 | Mouse/keyboard input on page (external) |
| browser_attach | 2 | Attaches to external browser (CDP) |
| browser_wait | 0 | Read-only wait |
| browser_text | 0 | Read-only page text |
| browser_screenshot | 1 | Captures browser page |
| browser_tabs | 0 | Read-only tab list |
| browser_new_tab | 2 | Opens new tab |
| browser_activate_tab | 1 | Switches tab |
| browser_close_tab | 1 | Closes tab |
| browser_eval | 2 | Runs JavaScript in page (external) |
| browser_html | 0 | Read-only HTML |
| browser_cookies | 2 | Reads/sets/clears cookies (external state) |
| browser_console | 0 | Read-only console messages |
| browser_pdf | 1 | Saves page as PDF (file write) |
| browser_health | 0 | Read-only browser status |
| browser_launch | 2 | Starts browser process |
| browser_stop | 2 | Closes browser (terminates process) |
| recall | 0 | Read-only memory search |
| remember | 1 | Saves fact (reversible via forget) |
| forget | 3 | Deletes facts (destructive) |
| schedule_task | 1 | Schedules background task (reversible via cancel) |
| watch_url | 1 | Watches URL for changes (reversible via cancel) |
| list_tasks | 0 | Read-only task list |
| cancel_task | 1 | Cancels task (reversible) |
| shield_scan | 0 | Read-only scan |
| learned_patterns | 0 | Read-only pattern list |
| usage_report | 0 | Read-only usage report |
| social_check | 0 | Read-only check |
| social_post | 3 | Publishes to social networks (destructive, external) |
| social_schedule | 2 | Schedules social post (external side effect) |
| social_slots | 1 | Configures schedule slots |
| idea_add | 1 | Adds idea (reversible) |
| idea_list | 0 | Read-only idea list |
| idea_move | 1 | Moves idea stage (reversible) |
| watch_feed | 1 | Watches RSS feed |
| autopilot_start | 2 | Starts autonomous background runner |
| window_verify | 0 | Read-only window inspection |
| input_activity | 0 | Read-only input activity |
| desktop | 2 | Desktop mouse/keyboard input (external) |
| system_monitor | 0 | Read-only system stats |
| ghost_ecc_summary | 0 | Read-only ECC summary |
| ghost_ecc_search | 0 | Read-only ECC search |
| pty_terminal | 2 | Interactive terminal (external, side effects) |
| ghost_flow_start | 2 | Starts workflow (external API) |
| ghost_flow_signal | 2 | Sends signal to workflow |
| ghost_flow_query | 0 | Read-only workflow query |
| ghost_flow_describe | 0 | Read-only workflow status |
| ghost_flow_list | 0 | Read-only workflow list |
| ghost_flow_terminate | 3 | Terminates workflow (destructive) |
| ghost_flow_schedule | 2 | Creates scheduled workflow |
| ghost_sky_run | 2 | Browser automation goal (external) |
| ghost_sky_extract | 0 | Read-only extraction |
| ghost_mem_learn | 1 | Extracts and stores memories |
| ghost_mem_recall | 0 | Read-only memory retrieval |
| ghost_mem_get_all | 0 | Read-only memory list |
| ghost_mem_delete | 3 | Deletes memory fact (destructive) |
| ghost_mem_update | 1 | Updates memory fact (reversible) |
| ghost_mem_forget_scope | 3 | Deletes all memories for scope (destructive) |
| ghost_mem_history | 0 | Read-only history |
| ghost_recall_learn | 1 | Extracts typed memories |
| ghost_recall_recall | 0 | Read-only typed recall |
| ghost_recall_get_typed | 0 | Read-only typed list |
| ghost_recall_expire | 1 | Expires memory (reversible via restore) |
| ghost_recall_restore | 1 | Restores memory (reversible) |
| ghost_recall_delete | 3 | Permanently deletes memory (destructive) |
| ghost_recall_forget_agent | 3 | Deletes all agent memories (destructive) |
| ghost_recall_prune | 1 | Policy expiry sweep (reversible) |
| ghost_recall_hybrid_recall | 0 | Read-only hybrid recall |
| ghost_ecc_catalog_list | 0 | Read-only catalog |
| ghost_ecc_catalog_consult | 0 | Read-only recommendations |
| ghost_ecc_session_create | 2 | Creates tracked session |
| ghost_ecc_session_update | 1 | Updates session (reversible) |
| ghost_ecc_session_list | 0 | Read-only session list |
| ghost_ecc_workitem_add | 2 | Adds work item |
| ghost_ecc_workitem_list | 0 | Read-only work items |
| ghost_ecc_workitem_close | 1 | Marks work item done |
| ghost_ecc_eval | 1 | Runs evaluation |
| ghost_ecc_install_profile | 2 | Gets install profile (read-like) |
| ghost_claw_model_catalog | 0 | Read-only catalog |
| ghost_claw_model_estimate | 0 | Read-only estimate |
| ghost_claw_repair_json | 0 | Read-only JSON repair |
| ghost_claw_parse_command | 0 | Read-only parse |
| ghost_claw_dream_record | 1 | Records fact (reversible) |
| ghost_claw_dream_recall | 0 | Read-only search |
| ghost_claw_transcript_append | 1 | Appends turn (reversible) |
| ghost_claw_transcript_get | 0 | Read-only transcript |
| ghost_claw_cron_add | 2 | Schedules recurring job |
| ghost_claw_cron_list | 0 | Read-only cron list |
| ghost_claw_cron_enable | 1 | Pauses/resumes cron |
| ghost_hunt_scope_check | 0 | Read-only check |
| ghost_hunt_classify | 0 | Read-only classify |
| ghost_hunt_scan_secrets | 0 | Read-only secret scan |
| ghost_hunt_skill_map | 0 | Read-only map |
| ghost_hunt_session_start | 2 | Starts hunt session |
| ghost_hunt_surface_add | 1 | Adds surface |
| ghost_hunt_worklist | 0 | Read-only worklist |
| ghost_hunt_mark_tested | 1 | Marks tested |
| ghost_hunt_confirm_finding | 1 | Confirms finding |
| ghost_hunt_session_summary | 0 | Read-only summary |
| ghost_hunt_record_known | 1 | Records known |
| ghost_hunt_skip_decision | 1 | Records skip decision |
| ghost_driver_session_create | 2 | Creates driver session |
| ghost_driver_session_delete | 3 | Deletes session (destructive) |
| ghost_driver_sessions_list | 0 | Read-only sessions |
| ghost_driver_status | 0 | Read-only status |
| ghost_driver_element_find | 0 | Read-only find |
| ghost_driver_element_click | 2 | Clicks element (external) |
| ghost_driver_element_send_keys | 2 | Sends keys (external) |
| ghost_driver_element_text | 0 | Read-only text |
| ghost_driver_element_attribute | 0 | Read-only attribute |
| ghost_driver_device_setting_set | 2 | Changes device setting |
| ghost_driver_caps_validate | 0 | Read-only validate |
| ghost_driver_command_history | 0 | Read-only history |
| ghost_fn_function_define | 2 | Defines function |
| ghost_fn_function_get | 0 | Read-only get |
| ghost_fn_function_list | 0 | Read-only list |
| ghost_fn_function_versions | 0 | Read-only versions |
| ghost_fn_function_activate | 2 | Activates function |
| ghost_fn_execute | 2 | Executes function (external) |
| ghost_fn_log_get | 0 | Read-only log |
| ghost_fn_log_bundle | 0 | Read-only bundle |
| ghost_fn_trigger_add | 2 | Adds trigger |
| ghost_fn_find_similar | 0 | Read-only find |
| ghost_fn_self_build | 2 | Self-builds (external) |
| ghost_fn_table_manage | 2 | Manages table |
| clipboard | 1 | Read/write clipboard |
| app_launch | 2 | Launches application |
| app_close | 2 | Closes application |
| desktop_notification | 1 | Shows notification |
| system_volume | 1 | Gets/sets volume |
| plan_create | 1 | Creates plan |
| plan_next | 0 | Read-only next task |
| plan_finish | 1 | Marks task finished |
| plan_status | 0 | Read-only plan status |
| plan_list | 0 | Read-only plan list |
| plan_delete | 3 | Deletes plan (destructive) |
| know_save | 1 | Saves key-value fact |
| know_get | 0 | Read-only get |
| know_search | 0 | Read-only search |
| know_delete | 3 | Deletes key (destructive) |
| know_list | 0 | Read-only list |
| team_run | 2 | Runs multi-role pipeline |
| orchestration_status | 0 | Read-only status |
| orchestration_resume | 2 | Resumes orchestration |
| spawn_agents | 2 | Orchestrates subagents |
| agent_memory_write | 2 | Writes agent memory |
| agent_memory_read | 0 | Read-only agent memory |
| browser_network_idle | 0 | Read-only wait |
| browser_captcha_check | 0 | Read-only detect |
| browser_page_info | 0 | Read-only page info |
| ask_user_choice | 0 | User interaction |
| write_file | 2 | Creates/overwrites files (external) |
| run_shell | 3 | Runs shell commands (destructive, external) |
| open | 2 | Opens URL/file/app |
| focus_window | 1 | Focuses window |
| place_window | 1 | Moves/resizes window |
| window_control | 2 | Controls window state |
| cli_anything | 3 | Operates desktop software via CLI |
| ghost_install_github | 3 | Clones/installs repos (external, destructive) |
| process_cleanup | 3 | Terminates processes (destructive) |

**Tier definitions:**
- **Tier 0** — Read-only. No state change, no external side effects.
- **Tier 1** — Reversible, low-impact. State change within Ghost, undoable.
- **Tier 2** — External/user-visible side effects. Affects outside systems (browser, social, shell, desktop).
- **Tier 3** — Destructive/privileged. Irreversible or high-risk (delete, shell, process termination).

## 6.3 Secret Scan

Scanned source files under `src/` (not `dist/` or `.tools/`) for credential patterns:
`AIza`, `sk-`, `ghp_`, `AKIA`, `Bearer`, `password`, `secret`, `api_key`, `apikey`.

**Result:** No real credentials found. The only matches are:
- Test fixture values in `src/agent/workmethod.rs` (example JSON with placeholder tokens like `a@b.com`, `x`, `h1` — clearly test data, not real secrets).
- Placeholder strings in `src/agent/tools.rs` tool schemas (example URLs like `https://x`, `https://example.com`).
- The word "secret" in documentation comments and tool descriptions (e.g. "never secrets or private task data").

No API keys, OAuth tokens, GitHub personal access tokens, AWS keys, or browser database contents were found in source code.

**Verification command:**
```
Select-String -Path (Get-ChildItem src -Recurse -Filter *.rs) -Pattern 'AIza|sk-|ghp_|AKIA' -CaseSensitive
```