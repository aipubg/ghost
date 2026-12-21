---
name: mobile-agent
description: Coordinate multi-step mobile tasks: plan, execute device actions, and verify outcomes
allowed-tools: ["Read", "Write", "Bash"]
---

Execute a multi-step task on a mobile device or emulator:

1. **Connect** — confirm ADB or simulator connection is active
2. **State check** — screenshot current screen to understand context
3. **Plan steps** — list all taps, swipes, and inputs before starting
4. **Execute** — one action at a time with verification after each
5. **Handle interrupts** — permission dialogs, network errors, unexpected screens
6. **Verify outcome** — final screenshot confirms goal achieved
7. **Report** — steps taken, outcome, and any manual follow-up needed

For automation scripts: write them in the project's mobile test framework; run on real device when available, simulator otherwise.
