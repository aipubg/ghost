---
name: test-audit
description: Audit test coverage: find gaps, dead tests, and flaky patterns
allowed-tools: ["Read", "Glob", "Grep", "Bash"]
---

Audit the test suite for quality and coverage:

1. **Coverage map** — identify files/functions with no tests
2. **Dead tests** — tests that always pass regardless of code (mock everything, assert nothing real)
3. **Flaky patterns** — time-dependent assertions, random data, global state leaks
4. **Duplication** — near-identical tests that could be parameterised
5. **Missing scenarios** — edge cases in source code not exercised by tests
6. **Report** in markdown:
   - Coverage gap table (file → untested functions)
   - Issue list (test name → problem → suggested fix)
   - Priority: fix order by risk of undetected regression
