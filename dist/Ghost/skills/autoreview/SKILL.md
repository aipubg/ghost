---
name: autoreview
description: Automated code review: catch bugs, style issues, and architectural drift
allowed-tools: ["Read", "Glob", "Grep"]
---

Review a diff or set of files for quality issues:

1. Check for correctness bugs (off-by-one, null deref, race conditions, wrong branching)
2. Check for security issues (injection, hardcoded secrets, missing auth)
3. Check for style violations against project conventions
4. Check for architectural drift (layering violations, god objects, circular deps)
5. Output findings as a markdown table: file | line | severity | finding | suggestion
6. Severity: critical / major / minor / nit

Only report findings with file:line citations. No speculation.
