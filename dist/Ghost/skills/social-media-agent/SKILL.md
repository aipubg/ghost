---
name: social-media-agent
description: Post, read, monitor, and manage social media accounts and content workflows
allowed-tools: ["Read", "Write", "Bash"]
---

Manage social media workflows programmatically.

## Content creation
- **Twitter/X**: 280 chars max; hook in first 10 words; 1–2 hashtags max
- **LinkedIn**: professional tone; paragraph format; share insights not promotions
- **Mastodon/Fedi**: similar to Twitter; check instance character limit
- **Thread format**: first post = hook + "🧵"; numbered posts; last = summary + CTA

## Posting workflow
1. Draft the content
2. Check for: spelling, broken links, correct @mentions, appropriate hashtags
3. **Show to user for approval before posting** — never auto-post without confirmation
4. Post at optimal time for the audience timezone (default: 9am local time)
5. Log post URL and timestamp

## Reading / monitoring
- Fetch timeline or search results for keywords
- Classify posts: mention / reply / DM / trending topic
- Summarise: volume, sentiment trend, key themes

## Reply management
- Draft reply; always confirm with user before sending
- Never auto-reply to aggressive or ambiguous messages
- Track conversations: thread ID, last reply date, resolution status

## Analytics
- Engagement rate = (likes + replies + reposts) / impressions
- Track over time; flag unusual spikes (viral or brigading)
