---
name: repair-sweep
description: Sweep a codebase for common defects and auto-fix safe issues
allowed-tools: ["Read", "Edit", "Glob", "Grep"]
---

Sweep a codebase for common defects and fix safe issues:

**Auto-fix (do these):**
- Unused imports
- Unused variables with obvious removal
- Trailing whitespace, inconsistent line endings
- Obvious typos in string literals and comments

**Flag for human review (do not auto-fix):**
- TODO/FIXME comments older than 30 days
- Commented-out code blocks
- Magic numbers without named constants
- Functions longer than 100 lines
- Files with cyclomatic complexity > 10

Output a sweep report: auto-fixed count, flagged items list with file:line.
