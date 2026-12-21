---
name: code-review
description: Full code review: correctness, security, style, architecture — with actionable findings
allowed-tools: ["Read", "Glob", "Grep", "Bash"]
---

Perform a thorough code review combining static analysis and human-readable commentary.

## Process

1. **Understand context** — read the diff or file set; note the purpose of each change
2. **Correctness** — logic bugs, off-by-one errors, null/unwrap risks, wrong branching, race conditions
3. **Security** — injection flaws, hardcoded secrets, missing auth checks, over-broad permissions
4. **Architecture** — layering violations, abstraction leaks, circular dependencies, god objects
5. **Style** — naming clarity, function length, comment quality, test coverage gaps
6. **Performance** — obvious hot-path issues, N+1 queries, unnecessary allocations

## Output format

Produce a markdown findings table:

| File | Line | Severity | Category | Finding | Suggestion |
|------|------|----------|----------|---------|------------|

Severity: **critical** / **major** / **minor** / **nit**

Then a **Summary** section: overall assessment (1–3 sentences) and top 3 priorities.

## Rules
- Every finding must have a file:line citation
- Never speculate — only report what is visible in the code
- Group nits at the bottom; lead with critical/major
- If the diff is clean, say so explicitly
