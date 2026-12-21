---
name: notes-manager
description: Create, search, link, and organise notes across projects and sessions
allowed-tools: ["Read", "Write", "Glob", "Grep"]
---

Manage notes effectively across projects and multi-session workflows.

## Note format
Each note is a Markdown file:
`markdown
# Title
tags: [tag1, tag2]
date: YYYY-MM-DD
links: [[other-note-title]]

Body content here.
`

## Creating notes
- One note = one topic; keep them small and linkable
- Use [[double-bracket]] links to connect related notes (Zettelkasten style)
- Add tags that reflect the topic, project, and content type

## Searching notes
- Full-text search: Grep for keywords across the notes directory
- Tag-based: grep -rl "tags:.*\btag\b" notes/
- By date: sort by file modification time or frontmatter date

## Organising
- Flat structure with tags is better than deep folder hierarchies
- Inbox folder for quick captures; process into permanent notes daily
- Archive (move, don't delete) notes that are no longer active
- Review and update stale notes rather than creating duplicates

## Multi-session planning
- Keep a project-log.md per project: date + key decisions + open questions
- Use 	oday.md as a daily scratch pad; archive at end of day
- Cross-link the daily note to relevant permanent notes

## Sharing
Export: convert to PDF or HTML for sharing; strip internal [[links]] or replace with anchor text.
