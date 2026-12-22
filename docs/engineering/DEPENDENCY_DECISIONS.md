# Dependency Decisions

Reference projects evaluated during Ghost's design. For each: the problem it solves, which Ghost module already solves it, and the decision.

| Reference project | Problem it solves | Ghost module that solves it | Decision | Reason |
|-------------------|------------------|----------------------------|----------|--------|
| Temporal | Durable workflow orchestration, retries, state persistence | `src/agent/orchestration.rs`, `src/agent/orchestration_store.rs`, `src/agent/tasks.rs`, `src/agent/runs.rs` | Reference only | Ghost's SQLite-based orchestration is sufficient for a single-user desktop app. Temporal adds operational complexity (server, SDK, cluster) not justified for one user. See TEMPORAL_ADR.md. |
| Skyvern | Web navigation + LLM-driven agent for browser tasks | `src/ghosttab/` (CDP browser automation), `src/agent/ghost_sky.rs` (goal-oriented browser automation) | Reference only | Ghost already implements browser automation via CDP + UI Automation. Skyvern is a hosted service; Ghost runs locally. |
| PinchTab | Browser automation via CDP with stealth | `src/ghosttab/launch.rs`, `src/ghosttab/cdp.rs`, `src/ghosttab/stealth.rs` | Adopt (pattern only) | Ghost uses similar CDP + stealth approach. PinchTab's Go implementation is not directly reusable; Ghost reimplemented in Rust. |
| Browser Use | Web agent framework for LLM browser control | `src/ghosttab/`, `src/agent/ghost_sky.rs` | Reference only | Ghost's browser automation is purpose-built for desktop integration (WebView2 + CDP), not a generic web agent framework. |

## Decision summary

- **Orchestration:** Custom SQLite-based (actions, board, tasks, orchestration_store tables). Sufficient for single-user desktop. Temporal rejected for operational complexity.
- **Browser automation:** Native CDP + UI Automation. No external browser automation framework dependency.
- **Desktop control:** Win32 COM/UIA via `windows` crate. No third-party desktop automation library.
- **Memory:** Custom SQLite stores (memories, ghost_mem_facts, ghost_recall_facts). No vector database; BM25 FTS5 + keyword rerank.
- **PTY:** `portable-pty` crate for ConPTY on Windows.