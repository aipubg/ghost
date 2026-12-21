---
name: web-access
description: Access web content that is blocked, paywalled, rate-limited, or bot-walled
allowed-tools: ["Read", "Bash"]
---

Retrieve web content when direct access fails.

## Strategies (try in order)

1. **Cache / archive** — check Google Cache (cache:<url>), Wayback Machine (web.archive.org/web/*/<url>), or archive.ph
2. **Reader mode** — fetch with a minimal UA string; many paywalls serve full content to non-browser clients
3. **RSS / Atom feed** — many publications provide full-text RSS; find it via <site>/feed or <site>/rss
4. **DOI / preprint** — for academic papers, check arXiv, PubMed Central, Semantic Scholar, or Unpaywall
5. **Official API** — many sites (Reddit, Twitter/X, GitHub, Wikipedia) have public APIs that return full content
6. **Social sharing URLs** — ?utm_source=, ?gift=, or ?share= parameters sometimes unlock paywalls

## What NOT to do
- Do not circumvent paywalls on sites where the user has not subscribed
- Do not scrape at high volume or in ways that violate robots.txt
- Do not use proxies or VPNs without user awareness

## Output
- Full extracted text with source URL and retrieval method noted
- Date of the archived/retrieved version
- Flag if the content may be out of date
