---
name: media-tools
description: Play media, control Windows audio volume, work with YouTube in Ghost's browser, transcripts, and audio processing
allowed-tools: ["system_volume", "browser_navigate", "browser_snapshot", "browser_action", "browser_wait", "browser_text", "open", "app_launch", "desktop", "run_shell", "read_file", "write_file"]
---

Handle media playback, Windows volume control, and media extraction using Ghost's native tools.

## Playing YouTube / Web Media & Setting Volume
1. Set system audio level immediately with `system_volume` (`action: "set"`, `level: <0..100>`, `muted: false`).
2. Open Ghost's visible browser and navigate directly with `browser_navigate` (`url: "https://www.youtube.com/results?search_query=..."` or `"https://www.youtube.com"`).
3. Call `browser_snapshot` to inspect video links/search input, then `browser_action` (`kind: "click"` or `"fill"`/`"press"`) to start playback.
4. Verify page/playback state with `browser_text` or `browser_snapshot` and verify volume with `system_volume` (`action: "get"`).

## Transcript & Audio Processing
- **Transcript extraction**: use `yt-dlp --write-auto-sub --skip-download` via `run_shell` if installed.
- **Audio / clip extraction**: use `ffmpeg` via `run_shell`.
- Summarise with clear sections, key quotes, and timestamps.
