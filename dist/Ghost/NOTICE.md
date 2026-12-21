# Ghost — third-party notices

Parts of Ghost's desktop control follow methods from these open-source projects. The code in
Ghost was written for Ghost (Rust, `windows` crate) after reading theirs; where a method is
used it is named in a comment at that place.

## DeskDive
Copyright (c) 2026 DeskDive contributors — MIT OR Apache-2.0 (used here under MIT).
License: `THIRD_PARTY_LICENSES/DeskDive-MIT.txt`

- Absolute SendInput positions aimed at the centre of the pixel, and its round-trip test
  (`src/agent/ghost_gui.rs`: `abs_axis`).
- The extended-key flag for arrows and the navigation keys (`key_event`, `is_extended_key`).
- The 15 ms gap between typed characters on Windows 11 (`CHAR_GAP_MS`).
- Tagging Ghost's own input events (`GHOST_INPUT`), releasing held buttons when an action
  fails, and refusing coordinates from a screenshot taken under another display layout
  (`src/agent/computer.rs`: `check_layout`).

## open-skydive
Copyright (c) 2026 The Open Skydive contributors — Apache-2.0.
License: `THIRD_PARTY_LICENSES/open-skydive-Apache-2.0.txt`

- Checking that typed text still goes to the window and box it started in (`input_target`,
  `same_target`), not typing while the user holds a modifier (`modifiers_free`), and
  checking the pointer reached the target before pressing (`landed`).

## freefall
Copyright (c) 2026 Freefall contributors — MIT.
License: `THIRD_PARTY_LICENSES/freefall-MIT.txt`

- Instant commands matched before any model call, with its rules: exact phrasings only,
  task-like requests go to the model, browser shortcuts only with a browser in front,
  "again" / "a little more" within 15 s of a scroll (`src/agent/instant.rs`).
- Checking the target and held modifiers before every typed character (`CHARS_PER_CHECK`).
- Esc twice as the user's way to stop the agent (also DeskDive); in Ghost it hands the user
  control while their input is otherwise held back during actions (`src/agent/input_lock.rs`).

## Roamies (method only, no code)
Roamies — AGPL-3.0. None of its code is in Ghost: its license would bind all of Ghost, so the
method was written anew in Ghost's own code.

- Working an app through its own controls instead of clicking on a picture: read a window
  through UI Automation, number its controls, then press, fill and focus them by number, with a
  real click on the control's own rectangle only when the app will not do it itself; refusing to
  type when the cursor is not in a text field; stopping before delete/pay/send/sign-out buttons
  until the user said yes; a screenshot click only for apps that show no controls
  (`src/agent/hands.rs`, the `desktop` tool).

The Apache License 2.0 text is also kept as `THIRD_PARTY_LICENSES/Apache-2.0.txt`.
