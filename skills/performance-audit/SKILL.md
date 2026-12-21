---
name: performance-audit
description: Audit code and systems for performance bottlenecks, memory leaks, and slow paths
allowed-tools: ["Read", "Glob", "Grep", "Bash"]
---

Audit code for performance issues:

1. **Identify hot paths** — loops, N+1 queries, synchronous I/O on async paths
2. **Memory patterns** — unbounded caches, large allocations in loops, string copies
3. **Concurrency** — blocking calls holding locks, missed parallelism opportunities
4. **Database** — missing indexes, full-table scans, over-fetching columns
5. **Network** — chattiness, missing compression, unneeded round-trips
6. **Report**:
   - Issue | location | estimated impact | fix
   - Quick wins (< 1 hour) first, then larger investments
7. **Suggest benchmarks** to measure before/after the fix
