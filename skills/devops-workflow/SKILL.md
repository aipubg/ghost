---
name: devops-workflow
description: CI/CD pipelines, deployments, infrastructure management, and GitHub Actions workflows
allowed-tools: ["Read", "Write", "Bash", "Glob", "Grep"]
---

Manage DevOps tasks: CI/CD, deployments, infrastructure, and automation.

## CI/CD pipelines
- Read existing workflow files before creating new ones
- Match the project's existing runner (GitHub Actions / GitLab CI / CircleCI)
- Pipeline structure: lint → test → build → (staging deploy) → (prod deploy)
- Fail fast: put cheapest checks first
- Cache dependencies; never cache build outputs across branches

## Deployments
1. Check current deployment state before making changes
2. Deploy to staging first; run smoke tests
3. Deploy to production only after staging passes
4. Keep a rollback plan: know the previous version and how to revert

## Infrastructure as code
- Document every resource with purpose and owner
- Use variables for environment-specific values; never hardcode URLs or secrets
- Run plan/dry-run before apply; review the diff
- Tag resources with environment, project, and owner

## GitHub / repository operations
- Use the gh CLI for issue/PR operations
- Conventional commit messages: 	ype(scope): description
- Branch protection: require reviews + CI passing before merge
- Never force-push to main/master

## Monitoring & alerting
- Confirm alerts are in place before declaring a deploy done
- Know the runbook URL for each alert
- Log structured JSON; include request ID, user ID (hashed), duration, status
