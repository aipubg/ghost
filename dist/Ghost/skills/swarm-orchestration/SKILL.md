---
name: swarm-orchestration
description: Deploy and coordinate hierarchical/mesh AI agent swarms for complex multi-step tasks. Handles swarm topology selection, agent spawning, task orchestration, dynamic scaling, and lifecycle management. Use when coordinating more than 2 agents in parallel.
allowed-tools: Bash, Edit, Write, Glob, Grep, Read
---

# Swarm Orchestration

Coordinate multiple specialized agents using hierarchical, mesh, ring, or star topologies.

## Topology Selection

| Topology | Use When |
|---|---|
| **Hierarchical** | Complex project needing central control; one coordinator, many workers |
| **Mesh** | Collaborative peer-to-peer problem-solving; all agents communicate |
| **Ring** | Sequential pipeline workflows; output of A feeds B |
| **Star** | Single-objective tasks; all workers report to one coordinator |

## Swarm Workflow

1. **Task Analysis** — Break objective into agent-sized subtasks
2. **Topology Selection** — Match topology to task structure
3. **Agent Deployment** — Spawn: coder, researcher, reviewer, tester, security-architect, optimizer, coordinator
4. **Coordination** — Establish communication via memory, not direct calls
5. **Monitor & Scale** — Track utilization; scale agent pool dynamically
6. **Aggregate** — Collect and reconcile all agent outputs

## Agent Roles

- **coordinator** — Owns the swarm goal; distributes work; reconciles outputs
- **researcher** — Gathers information and analysis
- **coder** — Implements; writes and modifies code
- **reviewer** — Validates code quality and architecture
- **tester** — Runs tests and builds failure paths
- **security-architect** — Reviews for vulnerabilities and policy compliance
- **optimizer** — Profiles and improves performance

## Anti-Drift Rules

- Keep agent count ≤ 8 for tight coordination
- Never run two writers in the same worktree
- Delegation may only reduce tools/permissions, never expand
- Policy denial cancels dependent work before side effects
- Store patterns in memory after success; search memory before starting
