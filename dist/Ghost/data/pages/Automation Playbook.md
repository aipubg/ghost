# Automation Playbook

## Component Selection

<!-- ghost-playbook:v3 -->
- **Native Windows & Store Apps**: Use `app_launch` (`WhatsApp`, `Microsoft Store`, `Spotify`, `.exe`, or protocol URI like `ms-windows-store:`), verify with `list_windows`/`window_verify`, bring forward via `focus_window`, then work it with the one tool for apps: `desktop` action='read' (numbered controls), then action='act' on those numbers.
- **Web Pages, YouTube & Connected Browser**: in GhostTab call `browser_navigate` (or `browser_attach` to connect to an open debugging browser on port 9222), then `browser_snapshot`, then `browser_action` (`ref`, CSS/Shadow `selector`, or `text:`!), and verify via `browser_text`/`browser_snapshot`.
- **Windows Audio Volume**: Use `system_volume` (`action="set"`, `level=20`) and verify the reported level.
- **Background & Scheduled Tasks**: Use `schedule_task`, `autopilot_start`, or `ghost_flow_start`; inspect via `list_tasks` and stop via `cancel_task`.
- **Learning & Memory**: Reinforce only verified outcomes or explicitly approved playbooks (`verified_patterns` / `rl_policy`); isolate repeated failures into `rl_pitfalls`.
