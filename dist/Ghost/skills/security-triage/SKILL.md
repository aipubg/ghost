---
name: security-triage
description: Triage security findings: classify, prioritise, and suggest remediation
allowed-tools: ["Read", "Glob", "Grep"]
---

Triage security vulnerabilities in code or a scan report:

1. **Classify** each finding by OWASP category and CWE ID where known
2. **Assess exploitability**: is this reachable from an unauthenticated surface?
3. **Rate severity**: Critical / High / Medium / Low / Info using CVSS v3 intuition
4. **Recommend remediation** — specific code change, library upgrade, or config fix
5. **Identify false positives** — explain why if a finding is not exploitable
6. **Output a triage table**: finding | severity | exploitable | remediation | effort

Prioritise by: severity × exploitability × data sensitivity of affected resource.
