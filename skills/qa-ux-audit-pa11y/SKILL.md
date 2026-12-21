---
name: "qa-ux-audit-pa11y"
description: "Pa11y is your automated accessibility testing pal"
allowed-tools: ["run_shell","read_file","list_dir"]
tags: ["github","qa-ux-audit-pa11y","cli_tool"]
---

# pa11y

Source repository: `https://github.com/pa11y/pa11y.git`
Local checkout: `$env:APPDATA\Ghost\extensions\pa11y`

## Repository Structure
- `CHANGELOG.md`
- `CONTRIBUTING.md`
- `LICENSE`
- `MIGRATION.md`
- `README.md`
- `TROUBLESHOOTING.md`
- `bin/`
- `bin/pa11y.js`
- `eslint.config.js`
- `example/`
- `lib/`
- `package-lock.json`
- `package.json`
- `test/`

## README Overview
# Pa11y
Pa11y is your automated accessibility testing pal. It runs accessibility tests on your pages via the command line or Node.js, so you can automate your testing process.
On the command line:
```sh
pa11y https://example.com
```
In JavaScript:
```js
const pa11y = require('pa11y');
pa11y('https://example.com').then((results) => {
// Use the results
});
```
## Requirements
Pa11y 10 requires an even numbered version of [Node.js][node] 22.13.0 or above. An older version of Node.js can be used with [Pa11y 9 or below](#support-and-migration).
### Linux and macOS
To install [Node.js][node] you can use [nvm][nvm]. For example, to install with `nvm` with [Homebrew][brew], and then install the latest version of Node:
```sh
brew install nvm
nvm install node
nvm install-latest-npm
```
Alternatively, download a pre-built package from the [Node.js][node] website for your operating system.
### Windows
On Windows 11, download a pre-built package from the [Node.js][node] website. Pa11y will be usab

## Execution Workflow
1. Inspect scripts/entry files inside `$env:APPDATA\Ghost\extensions\pa11y` before running unfamiliar commands.
2. Run commands or scripts from `$env:APPDATA\Ghost\extensions\pa11y` with `run_shell` or registered tools.
3. If a richer specialized workflow is needed, refine these instructions with `skill_update`.
