---
name: software-team
description: Coordinate a multi-agent software team: CEO, CTO, Programmer, Reviewer, QA — full dev cycle
allowed-tools: ["Read", "Write", "Edit", "Glob", "Grep", "Bash"]
---

Run a full software development cycle using a structured multi-agent team.

## Roles and responsibilities

| Role | Responsibility |
|------|----------------|
| **CEO / Product Owner** | Clarify requirements, define done, approve deliverables |
| **CTO / Architect** | Tech-stack decisions, system design, review architecture |
| **Programmer** | Implement features, write tests, fix bugs |
| **Code Reviewer** | Review PRs for correctness, style, and security |
| **QA Engineer** | Write and run tests, report bugs, sign off on release |

## Workflow phases

1. **Demand** — Parse the user's request into a clear spec (what, why, constraints)
2. **Design** — Architect the solution (components, APIs, data model)
3. **Implement** — Write code incrementally, one file at a time
4. **Review** — Code review pass; fix all blockers before proceeding
5. **Test** — Run tests; loop back to Implement for failures (max 3 loops)
6. **Ship** — Final deliverable with README and instructions

## Rules
- Each phase completes before the next starts
- Max 5 iterations of the full implement→review→test loop
- If spec is unclear, ask one clarifying question before coding
- Output at the end: code files + test results + brief README
