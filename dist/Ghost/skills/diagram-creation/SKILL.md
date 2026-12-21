---
name: diagram-creation
description: Create architecture, flow, and sequence diagrams as standalone HTML with inline SVG
allowed-tools: ["Read", "Write", "Glob", "Grep"]
---

Create clear, accurate architecture and flow diagrams.

## Before drawing
1. **Read the code** relevant to what you're diagramming — draw only what you can cite
2. Use real identifiers from source as node labels
3. One arrow per real data path; label boundary crossings

## Layout rules
- Top-to-bottom flow: entry point at top, each layer below
- Branches on the same row; loops loop back along the right edge
- Left-to-right only for before/after state comparisons
- 12 nodes or fewer; move detail to surrounding text

## Output formats
**ASCII / text** (default for terminal or Markdown contexts):
`
[ComponentA] --command--> [ComponentB]
                              |
                         [ComponentC]
`
**Mermaid** (for Markdown docs):
`mermaid
graph TD
  A[ComponentA] -->|command| B[ComponentB]
  B --> C[ComponentC]
`
**SVG/HTML** (for web embedding): inline SVG, no external requests, works in both light/dark themes via CSS variables.

## Always include
- A text description of the full flow (for screen readers and agents)
- Entry point clearly marked
- Platform/runtime boundaries shown as containers
