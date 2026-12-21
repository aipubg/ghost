---
name: auto-qa
description: Automatically generate and run QA checks against UI or API surfaces
allowed-tools: ["Read", "Write", "Bash", "Glob", "Grep"]
---

Automatically generate QA checks for a feature or endpoint:

1. Discover testable surfaces (routes, components, CLI commands)
2. Generate smoke tests covering the happy path
3. Generate negative tests (invalid input, boundary values, auth edge cases)
4. Run the tests and capture results
5. Report: pass rate, failures with reproduction steps, suggested fixes

Fail fast — stop at first infrastructure error (can't connect, build broken).
