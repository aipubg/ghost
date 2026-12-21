---
name: "multi-agent-orchestration"
description: "Universal Company-Manager orchestration across ANY domain (research, tool downloads/setup, automation, files, data, browser, coding, QA). Break multi-part tasks into 2-25 parallel specialist waves via `spawn_agents` with exclusive `owns` scopes and dependency `wave` handoffs so agents never collide."
allowed-tools: ["spawn_agents", "ghost_install_github", "activate_skill", "agent_memory_read", "read_file", "run_shell", "web_search", "fetch_url"]
tags: ["multi-agent", "orchestration", "parallel", "swarm", "manager", "coordinator", "team", "spawn"]
---

# Universal Multi-Agent Orchestration (Company-Manager SOP)

Never act as a single sequential worker when a task has 2+ independent targets, distinct phases, or multiple tools/domains. Act as a **Company Manager / Coordinator** for ANY domain (not just coding).

## 1. Decompose & Assign Exclusive Scopes (`owns`)
Split the request into focused specialist subagents (up to 25 per `spawn_agents` call):
- Assign each worker a unique `agent_id` (e.g., `researcher_1`, `tool_installer`, `runner_a`, `runner_b`, `verifier`).
- Give every worker an explicit **`owns`** boundary (specific files, URLs, tools, or sub-domain slice) so two agents NEVER edit the same file or repeat the same action.
- Pick the right `capability`: `"research"`, `"coding"`, `"reasoning"`, `"vision"`, `"fast"`, `"security_local"`, or `"general"`, and `locality: "offline"` for private data.

## 2. Pipeline Dependencies with `wave` (1..=5)
Run independent work simultaneously and pass results downstream automatically:
- **Wave 1 (`wave: 1`)**: Independent research, repo/file inspection, downloading/installing tools (`ghost_install_github`, `cli_anything`, `pip`/`npm`), data collection — all run in parallel.
- **Wave 2 (`wave: 2`)**: Specialists that consume Wave 1's downloaded tools, URLs, or findings and execute multiple actions concurrently across different tools.
- **Wave 3 (`wave: 3`)**: Verifier / QA / Synthesizer checking outputs and merging into one clean deliverable.

## 3. Synthesize & Verify
- Check all wave outputs returned by `spawn_agents`.
- If any subagent failed or missed a detail, re-dispatch just that slice or fix it directly.
- Present one unified, evidence-backed result to the user.
