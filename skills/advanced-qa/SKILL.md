---
name: advanced-qa
description: Specialized QA: uncover UX friction, accessibility issues, and product-level problems beyond bug-finding
allowed-tools: ["Read", "Write", "Bash", "Glob", "Grep"]
---

Advanced QA that surfaces problems standard testing misses.

## UX friction analysis
Walk through the product as a first-time user:
1. Time each task; flag any that take > 30 seconds unexpectedly
2. Count clicks to reach key features; flag paths > 3 clicks
3. Note every moment of confusion (unclear labels, missing feedback, dead ends)
4. Check error messages: do they explain what went wrong AND how to fix it?

## Accessibility audit (WCAG 2.1 AA)
- **Colour contrast**: minimum 4.5:1 for body text, 3:1 for large text / UI elements
- **Keyboard navigation**: every interactive element reachable and operable without a mouse
- **Screen reader**: test with NVDA (Windows) or VoiceOver (Mac); verify all content is announced
- **Focus indicators**: visible focus ring on every interactive element
- **Alt text**: images have descriptive alt text; decorative images have lt=""
- **Form labels**: every input has an associated <label>; errors linked to the field

## Heuristic evaluation (Nielsen's 10)
Score each heuristic 0–4 (0 = no problem, 4 = usability catastrophe):
1. Visibility of system status
2. Match between system and real world
3. User control and freedom
4. Consistency and standards
5. Error prevention
6. Recognition over recall
7. Flexibility and efficiency of use
8. Aesthetic and minimal design
9. Help users recognise, diagnose, and recover from errors
10. Help and documentation

## Report format
- **Critical** (fix before release): broken flows, data loss, security issues
- **Major** (fix this sprint): significant UX friction, accessibility blockers
- **Minor** (backlog): polish, nice-to-haves
- For each: screenshot/description + reproduction steps + suggested fix
