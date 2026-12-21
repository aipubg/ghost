---
name: computer-use-agent
description: Work Windows apps and web pages for the user right away, one way every time - read an app's window with `desktop`, act on its numbered controls; web pages through the browser tools
allowed-tools: ["app_launch", "app_close", "open", "list_windows", "window_verify", "focus_window", "window_control", "place_window", "desktop", "screen_capture", "system_volume", "browser_navigate", "browser_snapshot", "browser_action", "browser_wait", "browser_text", "run_shell"]
---

Carry out desktop and browser tasks **right away** with Ghost's tools; never ask for confirmation of steps the user already asked for.

## Opening and arranging apps
1. Start apps with `app_launch` (`.exe` paths and Store apps such as WhatsApp, Microsoft Store, Spotify) or `open` (files, folders, URLs, `ms-settings:` and other protocol links).
2. Check it opened with `list_windows` or `window_verify`; bring it forward with `focus_window`.

## Working inside an app: one tool, `desktop`
1. `desktop` action='read', window='front' or the app's name: the window's controls, numbered, with their values and the text the window shows.
2. `desktop` action='act' with steps on those numbers, in order: `{do:'click',id}`, `{do:'fill',id,text}`, `{do:'key',keys:'enter'}`, `{do:'type',text}`, `{do:'scroll',direction}`, `{do:'wait',seconds}`.
   The app presses the button and takes the text itself, so nothing is guessed from a picture.
3. Numbers belong to one reading: read again after the window changes (a dialog opened, a page loaded), then act.
   - WhatsApp: `app_launch("WhatsApp")` → `desktop` read → act `[{do:'fill', id:<search box>, text:'MLS'}, {do:'key', keys:'enter'}]` → read → act `[{do:'fill', id:<message box>, text:'Hello MLS'}]` → ask the user before `{do:'key', keys:'enter'}` sends it.
   - Microsoft Store: `open("ms-windows-store:")` → `desktop` read → fill the search box with "Spotify", key enter → read → click Get/Install.
4. Music or video playing in any app: `desktop` act `[{do:'key', keys:'playpause'}]` (also nexttrack, prevtrack).
5. Only when `read` says the app shows no controls (a game, a video or drawing surface): `screen_capture`, then `desktop` action='click_at' with x,y of that screenshot.
6. Web pages in Ghost's browser: `browser_navigate`, `browser_snapshot`, `browser_action` (`ref`, a CSS selector or `text:`), `browser_text`.
7. Volume: `system_volume` (`action: "set"`, `level: 20`).

## Check before answering
- Never say something worked unless the window (`desktop` read, `window_verify`), the page (`browser_text`), a look (`screen_capture`) or a command's output shows it.
- Stop and ask only for a login, password, MFA, CAPTCHA, payment, sending, deleting, or information that is really missing.
