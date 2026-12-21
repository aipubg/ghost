---
name: tool-reasoning
description: Reason step-by-step using Ghost's tools: discover capabilities, batch parallel reads, verify state, and adapt
allowed-tools: ["read_file", "read_lines", "write_file", "edit_lines", "replace_text", "search_files", "list_dir", "run_shell", "search_tools", "window_verify", "browser_snapshot", "browser_text"]
---

Execute complex tasks using Ghost's native tool-calling system accurately, quickly, and with strict verification.

## Core Execution Rules
1. **Discover first**: Ghost loads a compact core toolset initially. If you need MCP tools (`mcp_*`), PTY terminals (`pty_terminal`), workflows (`ghost_flow_start`), or system probes (`ghost_probe_*`), call `search_tools` immediately with capability keywords.
2. **Parallel read batching**: Emit independent read-only calls (`read_file`, `read_lines`, `list_dir`, `search_files`, `web_search`, `fetch_url`, `recall`, `window_verify`) in the **same turn** so Ghost executes them concurrently.
3. **Read before write**: Use `read_file`/`read_lines`/`search_files` to inspect exact contents before `edit_lines`, `replace_text`, or `write_file`.
4. **Verify after action**: Never claim success without evidence. After editing files, verify with `read_lines` or `run_shell`/`run_python` tests; after launching/closing apps, verify with `window_verify` or `list_windows`; after browser actions, verify with `browser_snapshot`/`browser_text`.

## Tool Selection Heuristics
- Prefer structured file tools (`search_files`, `read_lines`, `edit_lines`, `replace_text`) over `run_shell` for codebase tasks.
- Prefer GhostTab (`browser_navigate` → `browser_snapshot` → `browser_action`) for interactive websites, and `fetch_url`/`web_search` for static pages.
- Prefer `open` / `app_launch` to open apps or URLs and `app_close` / `window_control(action="close")` to close them cleanly.
- Prefer `schedule_task` / `autopilot_start` / `list_tasks` / `cancel_task` for background jobs.

## Error Recovery & Loop Avoidance
- If arguments fail validation, fix the exact schema fields and retry once.
- If a tool fails twice with the same strategy, switch to an alternative approach rather than repeating the same call.
- Never learn or save unverified claims or failed attempts as factual memory.
