---
name: code-interpreter
description: Execute code iteratively to solve problems: write, run, observe output, fix, repeat
allowed-tools: ["Read", "Write", "Bash", "Glob"]
---

Solve problems by writing and running code iteratively (Tool-Integrated Reasoning).

## Process

1. **Understand the task** — restate what the code must compute or produce
2. **Plan** — outline the algorithm before writing
3. **Write** — implement in the simplest correct way first
4. **Run** — execute and capture stdout, stderr, exit code
5. **Observe** — does the output match expectations?
   - If yes → clean up and deliver
   - If no → diagnose the error, adjust, and go back to step 3
6. **Iterate** — max 5 cycles; if still failing, explain why and ask for guidance

## Output
- Final working code (clean, no debug prints)
- Sample output showing it works
- Brief explanation of the approach

## Language preferences
Use the language already in the project. For new scripts: Python first, then the project's primary language.

## Safety
- Never run code that modifies system state (files outside the working directory, network calls to production, database writes) without confirming with the user first.
