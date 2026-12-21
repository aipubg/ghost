---
name: mac-automation
description: Automate macOS tasks: window placement, screen capture, app control, shortcuts, and watchers
allowed-tools: ["Read", "Write", "Bash"]
---

Automate macOS workflows using system-level controls.

## Window management
- **Place a window**: tticus.py --place <app> <left|right|full|fullscreen|center> <laptop|monitor|current>
- Arrange multiple windows: tile two apps side by side with left + ight
- Fullscreen: use ullscreen for true macOS fullscreen Space

## Screen capture and reading
- **Look at the screen**: tticus.py --look — labeled screenshots of every display
- **Read window text**: tticus.py --window [app] [--offset N] [--ocr] — paged readable text
- Use --look before any interaction to understand current state

## App control
- **Bring app forward**: tticus.py --front <app> [tab words]
- **Show a URL or file**: tticus.py --show <url|path|app> — opens on secondary screen, focus returns
- **Search the web**: tticus.py --search <query>
- **Read a URL**: tticus.py --read <url> — returns plain text

## Memory and shortcuts
- **Remember a rule**: tticus.py --remember "<rule>" — sent with every future request
- **Forget a rule**: tticus.py --forget "<words>"
- **Custom shortcut**: tticus.py --shortcut "<trigger words>" "<shell command>" — instant, no AI

## Background watchers
- **Watch a window**: tticus.py --watch <app> "<title>" <gone|shows|settled> "<phrase>" ["<request>"]
- **Stop all watchers**: tticus.py --unwatch
- Use watchers for: notify when a build finishes, when a download appears, when an app closes

## User interaction
- **Pick from options**: tticus.py --pick "<question>" <option1> <option2> ...
- **Fast command**: tticus.py --fast "<words>" — runs instantly if it matches a known pattern

## Rules
- Always --look before clicking or typing (understand current state)
- Never automate destructive actions (delete, format, uninstall) without user confirmation
- Shortcuts run with no AI — keep them simple and reversible
