---
name: docs-writing
description: Write, update, and improve all project documentation: README, API docs, ADRs, runbooks
allowed-tools: ["Read", "Write", "Glob", "Grep"]
---

Write or improve technical documentation for a project, feature, or decision.

## Document types

### README / Getting started
- Purpose (1 sentence), prerequisites, install steps, quick-start command
- Configuration reference (all env vars / config keys), contributing guide

### API documentation
- Endpoint + method + auth, request/response schemas with examples
- Error codes, rate limits, versioning notes

### Architecture Decision Record (ADR)
Format: Status · Context · Decision · Consequences · Alternatives considered

### Runbook / Operational guide
- Trigger conditions (alert, pager, user report)
- Diagnostic steps (commands to run, what to look for)
- Recovery actions (ordered, with rollback option)
- Escalation path

### Code-level docs
- Module-level doc comment: what it does, not how
- Function doc: parameters, return value, errors, example
- No comment that restates the code — only the why

## Rules
- Keep docs co-located with the code they describe
- Update docs in the same PR as the code change
- Delete outdated docs — stale docs are worse than none
