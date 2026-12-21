---
name: agent-memory
description: Manage persistent Ghost memory safely: retrieve context, verify facts before saving, and prune stale entries
allowed-tools: ["recall", "remember", "forget", "search_conversations", "ghost_mem_recall", "ghost_recall_recall", "ghost_recall_hybrid_recall", "ghost_recall_prune"]
---

Manage Ghost's persistent memory across sessions without poisoning it with unverified or failed outcomes.

## Memory Rules (Verification-Gated)
1. **Never save unverified or failed actions as facts**: Only store durable facts confirmed by the user or directly verified by a succeeding tool result.
2. **Treat recalled memory as context, not authority**: Earlier conversation snippets may be outdated; verify critical file paths, versions, or states with live tools.
3. **Never store secrets**: Credentials, API keys, tokens, and passwords are automatically redacted and must never be written to memory.
4. **Retrieve before saving**: Call `recall` or `ghost_recall_hybrid_recall` first to avoid duplicates and resolve contradictions.

## Memory Layers in Ghost
- `remember` / `recall` / `forget`: Core durable facts and hybrid BM25+RRF recall.
- `ghost_mem_*`: Entity-scoped memories (`user_id`, `agent_id`, `session_id`) with change history.
- `ghost_recall_*`: Typed memories (`fact`, `preference`, `decision`, `instruction`, `goal`, `error`, `learning`) with confidence, provenance, and retention pruning.
- `learned_patterns`: Verified tool-calling approaches and RL-ranked strategies.
