---
name: ios-e2e
description: Drive iOS end-to-end tests via XCUITest or Appium: launch, interact, assert
allowed-tools: ["Read", "Write", "Bash"]
---

Execute end-to-end tests on an iOS app:

1. **Identify target device/simulator** — confirm it is running
2. **Write XCUITest or Appium scripts** for the scenarios
3. **Launch the app** in test mode
4. **Execute interactions** — tap, swipe, type, navigate
5. **Assert on UI state** — element existence, text, accessibility labels
6. **Capture screenshots** at each assertion for the report
7. **Teardown** — reset app state so tests are repeatable

Prefer accessibility identifiers over XPath. Run each scenario in isolation.
