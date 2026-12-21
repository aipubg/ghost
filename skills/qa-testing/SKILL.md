---
name: qa-testing
description: End-to-end QA: test plan, test cases, automation scripts, and coverage report
allowed-tools: ["Read", "Write", "Bash", "Glob", "Grep"]
---

Comprehensive QA for a feature or codebase area, combining test planning and automation.

## Steps

1. **Read the spec and code** — understand what should happen and how it's implemented
2. **Write a test plan**:
   - Scope: what is covered, what is out of scope
   - Test types: unit, integration, E2E, manual
   - Environment requirements
3. **Generate test cases** (unit + integration) in the project's test framework:
   - Happy path with realistic data
   - Edge cases (empty, max, boundary values)
   - Error paths (invalid input, service unavailable)
   - Regression cases (things that must not break)
4. **Run the tests** — capture output, failures, and coverage
5. **Coverage report**:
   - Files / functions with no coverage
   - Critical paths without integration tests
   - Security scenarios missing
6. **Sign-off checklist**: each acceptance criterion from the spec → pass / fail / skip

## Quality bar
Each test: one assertion per test, Arrange / Act / Assert, deterministic (no sleep, no random data).
