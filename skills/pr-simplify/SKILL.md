---
name: pr-simplify
description: Simplify pull request descriptions and titles for clarity and reviewability
allowed-tools: ["Read", "Bash"]
---

Given a PR (branch diff or PR number):

1. Read the diff and any existing PR description
2. Write a crisp, scannable PR description:
   - **What**: one sentence on what changed
   - **Why**: the motivation (bug fix / feature / refactor)
   - **How**: key implementation decision(s) worth calling out
   - **Testing**: how to verify the change
   - **Screenshots/recordings**: note if UI changed (prompt author to add)
3. Suggest a concise PR title following Conventional Commits style: 	ype(scope): description
4. Flag if the PR is too large and suggest how to split it

Keep language plain; avoid jargon the reviewer may not know.
