---
name: "code-review-semgrep"
description: "Scan source code with Semgrep, a fast open-source static analyser: finds bugs, security holes and broken coding rules in 30+ languages. Use for a code security review or a custom code search rule."
allowed-tools: ["run_shell","read_file","list_dir"]
tags: ["github","code-review-semgrep","unknown"]
---

# semgrep

Source repository: `https://github.com/semgrep/semgrep.git`
Local checkout: `$env:APPDATA\Ghost\extensions\semgrep`

## Repository Structure
- `AGENTS.md`
- `CHANGELOG.md`
- `CLAUDE.md`
- `CODE_OF_CONDUCT.md`
- `CONTRIBUTING.md`
- `COPYRIGHT`
- `Dockerfile`
- `LICENSE`
- `Makefile`
- `README.md`
- `SECURITY.md`
- `bin`
- `changelog.d/`
- `cli/`

## README Overview
<br />
<a href="https://semgrep.dev">
<picture>
<source media="(prefers-color-scheme: light)" srcset="images/semgrep-logo-light.svg">
<source media="(prefers-color-scheme: dark)" srcset="images/semgrep-logo-dark.svg">
</picture>
</a>
<h2 align="center">
Code scanning at ludicrous speed.
</h2>
<a href="https://formulae.brew.sh/formula/semgrep">
</a>
<a href="https://pypi.org/project/semgrep/">
</a>
<a href="https://semgrep.dev/docs/">
</a>
<a href="https://go.semgrep.dev/slack">
</a>
<a href="https://github.com/semgrep/semgrep/issues/new/choose">
</a>
<a href="https://github.com/semgrep/semgrep#readme">
</a>
<a href="https://hub.docker.com/r/semgrep/semgrep">
</a>
<a href="https://hub.docker.com/r/semgrep/semgrep">
</a>
<a href="https://twitter.com/intent/follow?screen_name=semgrep">
</a>
</br>
Semgrep is a fast, open-source, static analysis tool that searches code, finds bugs, and enforces secure guardrails and coding standards. Semgrep [supports 30+ languages](#language-support) and c

## Execution Workflow
1. Inspect scripts/entry files inside `$env:APPDATA\Ghost\extensions\semgrep` before running unfamiliar commands.
2. Run commands or scripts from `$env:APPDATA\Ghost\extensions\semgrep` with `run_shell` or registered tools.
3. If a richer specialized workflow is needed, refine these instructions with `skill_update`.
