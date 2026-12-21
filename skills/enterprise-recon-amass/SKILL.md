---
name: "enterprise-recon-amass"
description: "The OWASP Amass Project performs network mapping of attack surfaces and external asset discovery using open source information gathering and active reconnaissance techniques."
allowed-tools: ["run_shell","read_file","list_dir"]
tags: ["github","enterprise-recon-amass","unknown"]
---

# amass

Source repository: `https://github.com/owasp-amass/amass.git`
Local checkout: `$env:APPDATA\Ghost\extensions\amass`

## Repository Structure
- `CONTRIBUTING.md`
- `Dockerfile`
- `LICENSE`
- `README.md`
- `cmd/`
- `codecov.yml`
- `config/`
- `docs/`
- `engine/`
- `go.mod`
- `go.sum`
- `internal/`
- `resources/`

## README Overview
# [![OWASP Logo](https://raw.githubusercontent.com/owasp-amass/docs/master/images/owasp_logo.png) OWASP Amass Project](https://owasp.org/www-project-amass/)
The OWASP Amass Project performs network mapping of attack surfaces and external asset discovery using open source information gathering and active reconnaissance techniques.
## Installation [![Go Version](https://img.shields.io/github/go-mod/go-version/owasp-amass/amass)](https://golang.org/dl/) [![Docker Image](https://img.shields.io/docker/pulls/owaspamass/amass.svg)](https://hub.docker.com/r/owaspamass/amass) [![GitHub Downloads](https://img.shields.io/github/downloads/owasp-amass/amass/latest/total.svg)](https://github.com/owasp-amass/amass/releases/latest)
> You can find additional installation instructions and documentation in the [Amass Docs](https://owasp-amass.github.io/docs) repo.
## Corporate Supporters
## Contributing [![Contribute Yes](https://img.shields.io/badge/contribute-yes-brightgreen.svg)](./CONTRIBUTING.md) [!

## Execution Workflow
1. Inspect scripts/entry files inside `$env:APPDATA\Ghost\extensions\amass` before running unfamiliar commands.
2. Run commands or scripts from `$env:APPDATA\Ghost\extensions\amass` with `run_shell` or registered tools.
3. If a richer specialized workflow is needed, refine these instructions with `skill_update`.
