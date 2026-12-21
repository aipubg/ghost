---
name: release-validation
description: Validate a release candidate: smoke tests, changelog, version bump, and deploy checklist
allowed-tools: ["Read", "Write", "Bash", "Glob"]
---

Validate a release candidate before shipping:

1. **Version** — confirm version bump follows SemVer; tag matches package files
2. **Changelog** — verify all merged PRs since last release are reflected
3. **Smoke tests** — run the critical-path test suite against the RC build
4. **Migration check** — confirm DB migrations are reversible and ordered
5. **Config check** — no dev-only config leaking into prod; env vars documented
6. **Dependency audit** — no known-vulnerable deps; licences acceptable
7. **Deploy checklist** — feature flags set, rollback plan documented, monitoring alerts active
8. **Sign-off report** — markdown checklist; mark each item pass / fail / N/A with notes
