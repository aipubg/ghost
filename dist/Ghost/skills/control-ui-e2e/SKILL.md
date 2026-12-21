---
name: control-ui-e2e
description: Drive end-to-end UI tests via browser automation: navigate, interact, assert
allowed-tools: ["Read", "Write", "Bash"]
---

Execute end-to-end UI tests using browser automation:

1. **Plan scenarios** — user journeys to cover (happy path + critical edge cases)
2. **Write test scripts** using the project's E2E framework (Playwright / Cypress / Selenium)
3. **Run tests** and capture screenshots on failure
4. **Assert on outcomes** — visible text, URL, network calls, DOM state
5. **Report** — pass/fail per scenario, failure screenshots, reproduction steps

Use data-testid selectors; avoid brittle CSS paths. Record each step taken for auditability.
