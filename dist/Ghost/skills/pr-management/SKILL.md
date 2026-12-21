---
name: pr-management
description: Manage pull requests: write descriptions, split large PRs, triage review comments
allowed-tools: ["Read", "Write", "Bash", "Glob"]
---

Manage the full pull-request lifecycle.

## Writing a PR description
Given a branch diff, produce:
- **Title**: 	ype(scope): summary (Conventional Commits, ≤72 chars)
- **What**: 1 sentence on what changed
- **Why**: motivation (bug / feature / refactor / perf)
- **How**: key implementation decision(s)
- **Testing**: how to verify (command to run, what to check)
- **Checklist**: docs updated · tests added · no debug code · no secrets committed

## Splitting a large PR
When a diff is too large (>400 lines or >5 concerns):
1. Identify independent slices (refactor / feature / fix / test)
2. Order them: each slice must be mergeable without the others
3. Propose a split plan: slice name → files affected → rationale
4. For each slice: draft its PR title and description

## Triaging review comments
Given a list of review comments:
1. Classify: must-fix / nice-to-have / question / misunderstanding
2. For must-fix: apply the change or explain why not
3. For questions: answer directly with file:line references
4. For misunderstandings: clarify the intent
5. Summarise resolved vs. outstanding in a reply comment

## Rules
- Never mark a PR ready-to-merge yourself — that is the author's call
- Flag when a PR has merge conflicts; don't silently rebase
- Keep PR scope tight: resist adding unrelated improvements
