---
name: "skill-setup"
description: "Set up any GitHub repository (or local repo) as a working Ghost skill: clone/fetch, inspect README & structure, install dependencies, create or validate SKILL.md, test/verify, and refresh Ghost's skills list."
allowed-tools: ["ghost_install_github", "skill_create", "skill_update", "activate_skill", "read_file", "list_dir", "run_shell", "run_python"]
tags: ["skill", "skills", "github", "setup", "install", "repo", "repository"]
---

# GitHub Repository to Ghost Skill Setup

When the user gives a GitHub repository URL (`https://github.com/owner/repo`, `owner/repo`, or local repo path) and asks to set up a skill, execute this end-to-end workflow autonomously:

## 1. Clone / Fetch & Auto-Install
Call `ghost_install_github(url=..., mode="skill")` (or `mode="auto"` if the repo may also expose an MCP server or CLI tool).
This automatically:
- Clones or pulls the repo into Ghost's `extensions/<slug>` folder.
- Inspects `README.md`, manifests (`requirements.txt`, `pyproject.toml`, `package.json`, `Cargo.toml`, `mcp.json`), scripts, and any existing `SKILL.md`.
- Installs Python (`pip install -r requirements.txt` / `-e .`) or Node (`npm install`) dependencies.
- Copies any existing `SKILL.md` bundles or synthesizes a validated `SKILL.md` into Ghost's skills folder.
- Runs initial validation (`parse_skill_file`) and refreshes Ghost's skills cache and UI list.

## 2. Inspect & Refine `SKILL.md` (if needed)
- Read the cloned repo's `README.md` and key scripts/entrypoints at the `checkout` path returned by `ghost_install_github`.
- If the synthesized `SKILL.md` needs richer usage examples, exact CLI flags, or environment instructions, refine it with `skill_update(name=..., instructions=..., description=..., reason="Refined from repo README and scripts")` (or create a custom skill with `skill_create`).

## 3. Test & Verify
- Verify the installed `SKILL.md` loads cleanly via `activate_skill(name=...)`.
- Run a real smoke check against the installed dependency/CLI/script (e.g., `python -m <module> --help` or `node <entry> --help` via `run_shell`) to confirm it works without missing modules or errors.
- If `questions_needed` (such as missing API keys/tokens) was returned, ask the user clearly before claiming full readiness.

## 4. Confirm Skills Section Update
- Confirm to the user which skill name was registered, its `SKILL.md` path, dependencies installed, verification check results, and that it is now live in Ghost's Skills section and `<available_skills>` for future tasks.
