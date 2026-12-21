---
name: "cloud-iam-scoutsuite"
description: "Scout Suite is an open source multi-cloud security-auditing tool, which enables security posture assessment of cloud environments. Using the APIs exposed by cloud providers, Scout Suite gathers configuration data for manual inspection and highlights risk areas"
allowed-tools: ["run_shell","read_file","list_dir","run_python"]
tags: ["github","cloud-iam-scoutsuite","cli_tool"]
---

# scoutsuite

Source repository: `https://github.com/nccgroup/ScoutSuite.git`
Local checkout: `$env:APPDATA\Ghost\extensions\scoutsuite`

## Setup
Its Python packages (about 1.2 GB of cloud SDKs) were taken out of Ghost's own Python on 11 Dec 2026, because they broke the voice. Before the first audit, set it up in an environment of its own: run `ghost_install_github` with `https://github.com/nccgroup/ScoutSuite.git` again (it makes `.venv` inside the checkout; the download is large, so ask the user first), then run `scout.py` with `& "$env:APPDATA\Ghost\extensions\scoutsuite\.venv\Scripts\python.exe"`, never plain `python`.

## Repository Structure
- `CODE_OF_CONDUCT.md`
- `CONTRIBUTING.md`
- `LICENSE`
- `MANIFEST.in`
- `README.md`
- `ScoutSuite/`
- `dev-requirements.txt`
- `docker/`
- `pytest.ini`
- `requirements.txt`
- `scout.py`
- `setup.py`
- `tests/`
- `tools/`
- `tools/README.md`
- `tools/aws_security_hub_export.py`
- `tools/format_findings.py`
- `tools/gen-tests.py`

## README Overview
#
## Description
Scout Suite is an open source multi-cloud security-auditing tool, which enables security posture assessment of cloud environments. Using the APIs exposed by cloud providers, Scout Suite gathers configuration data for manual inspection and highlights risk areas. Rather than going through dozens of pages on the web consoles, Scout Suite presents a clear view of the attack surface automatically.
Scout Suite was designed by security consultants/auditors. It is meant to provide a point-in-time security-oriented view of the cloud account it was run in. Once the data has been gathered, all usage may be performed offline.
The project team can be contacted at <scoutsuite@nccgroup.com>.
### Cloud Provider Support
The following cloud providers are currently supported:
- Amazon Web Services
- Microsoft Azure
- Google Cloud Platform
- Alibaba Cloud (alpha)
- Oracle Cloud Infrastructure (alpha)
- Kubernetes clusters on a cloud provider (alpha)
- DigitalOcean Cloud (alpha)
## Install

## Execution Workflow
1. Inspect scripts/entry files inside `$env:APPDATA\Ghost\extensions\scoutsuite` before running unfamiliar commands.
2. Run commands or scripts from `$env:APPDATA\Ghost\extensions\scoutsuite` with `run_shell` or registered tools.
3. If a richer specialized workflow is needed, refine these instructions with `skill_update`.
