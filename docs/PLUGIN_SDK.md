# Ghost Plugin SDK

A Ghost plugin is a folder with a `ghost-plugin.json` manifest. It brings an
MCP server (remote or a local program), optionally an icon and some skills.
Ghost shows it on **Plugins & MCP** next to the built-in plugins, and the user
connects it with one click.

## Where plugins go

Ghost reads every sub-folder that has a `ghost-plugin.json` in:

1. `%APPDATA%\Ghost\plugins\` (per user; use this one)
2. `plugins\` next to `ghost.exe` (shipped with an install)
3. `plugins\` in the folder of Ghost's source, when Ghost runs from a build in it

If the same `id` is in more than one place, the first one wins. Built-in ids
(`github`, `notion`, …) can't be reused. A broken manifest doesn't break
anything else: Ghost lists the error at the bottom of the Plugins page.

## Manifest

```json
{
  "id": "acme-tickets",
  "title": "Acme Tickets",
  "description": "Search, read and comment on Acme support tickets.",
  "category": "productivity",
  "version": "1.2.0",
  "author": "Acme Inc.",
  "homepage": "https://acme.example/ghost",
  "icon": "icon.svg",
  "brand_color": "#3B5BDB",
  "keywords": ["acme", "tickets", "support"],
  "skills": "skills",
  "recommended_skills": ["customer-support"],
  "trust": "sandboxed",
  "allow_write": true,
  "mcp": {
    "command": "node",
    "args": ["${PLUGIN_DIR}\\server\\index.js"],
    "env": [
      { "key": "ACME_TOKEN", "label": "Acme API token" }
    ]
  }
}
```

| Field | Required | Meaning |
|---|---|---|
| `id` | yes | 1–40 characters: `a-z`, `0-9`, `-`, `_`. Also the MCP server name. |
| `title` | yes | Up to 60 characters. |
| `description` | | Up to 300 characters, shown on the card. |
| `category` | | `docs`, `web`, `dev`, `data`, `productivity`, `core` or your own word. Default `community`. |
| `version`, `author`, `homepage` | | Shown in the plugin's details. |
| `icon` | | `.svg`, `.png`, `.jpg` or `.webp` inside the folder, at most 64 KB. Square, readable at 40 px. Ghost shows it as an image, so scripts in an SVG never run. |
| `brand_color` | | `#RRGGBB` tile colour used behind the icon. |
| `keywords` | | Words that help search and "suggest a plugin". |
| `skills` | | A sub-folder of skill folders (each with a `SKILL.md`). They are copied into Ghost's skills on connect; an existing skill with the same name is never overwritten. |
| `recommended_skills` | | Names of skills that pair well with the plugin. |
| `trust` | | `sandboxed` (default) or `scoped`. Only the user can make a plugin `trusted`. |
| `allow_write` | | `true` when the server's tools change things. Sandboxed write tools ask the user first. |
| `mcp` | yes | How to reach the server (below). |

### `mcp`

Remote server:

```json
"mcp": {
  "url": "https://mcp.acme.example/mcp",
  "transport": "streamable-http",
  "env": [{ "key": "Authorization", "label": "API token", "is_header": true }]
}
```

`transport` is `streamable-http` (default) or `sse`. An `Authorization` header
value without `Bearer ` gets it added.

Local program:

```json
"mcp": {
  "command": "npx",
  "args": ["-y", "@acme/mcp-server"],
  "cwd": "${PLUGIN_DIR}",
  "env": [{ "key": "ACME_TOKEN", "label": "Acme API token" }]
}
```

`${PLUGIN_DIR}` is replaced with the plugin's folder in `command`, `args` and
`cwd`; `cwd` defaults to the plugin folder.

`env` lists the secrets the user must paste before the plugin connects. They
go straight into the Windows DPAPI vault; `mcp.json` only holds `vault:`
references. Set `"is_header": true` for HTTP headers of remote servers.

## Sandbox

Every community plugin starts **sandboxed**: no inherited host secrets, no
terminal tools, and write tools need approval. The user can change the trust
level on the plugin's card. Ask for `scoped` only when the server really works
inside the user's workspace.

## Checklist before you share a plugin

- `ghost-plugin.json` parses as JSON, `id` follows the rules.
- The icon is square and under 64 KB.
- The server starts with only the env keys you declared.
- Your tool descriptions say clearly which tools change things.

---

# Talking to Ghost from outside

These endpoints exist when the user turns on **Triggers → Inbound listener**
(default `http://127.0.0.1:7717`, or the LAN / a tunnel if the user allows it).
Anything sent here is treated as untrusted data: runs it starts may only use
read-only tools unless the user's standing order for that route allows more.

## Webhooks

`POST /hooks/<id>` with a JSON or text body (max 1 MiB, `Content-Length`
required). Authenticate with one of:

- `Authorization: Bearer <secret>`, `X-Ghost-Token: <secret>` or `?token=<secret>`
  when the hook uses **token** verification;
- `X-Hub-Signature-256: sha256=<hex HMAC-SHA256 of the raw body>` (GitHub
  style) or `X-Ghost-Signature` when it uses **hmac**.

Answers: `202 {"accepted":true,"event_id","task_id"}`, `200` with
`accepted:false` when a route ignores it, `429` when the loop guard refused
it, `401` on a bad secret.

If the hook has a callback URL, Ghost POSTs
`{"event_id","status":"done|failed","result","instance"}` there when the run
ends, signed with `X-Ghost-Signature: sha256=<HMAC of the body with the hook secret>`.

## A2A (Agent2Agent, JSON-RPC)

- Agent card: `GET /.well-known/agent-card.json` (also `/.well-known/agent.json`).
- Endpoint: `POST /a2a` with `Authorization: Bearer <token>`.
- Methods: `message/send`, `tasks/get`, `tasks/cancel`. Streaming and push
  notifications are not offered; poll `tasks/get`.
- Optional `X-A2A-Caller: <your-agent-name>` names you in Ghost's event log.

## Loop protection headers

Send `X-Ghost-Hops: <n>` (or `metadata.ghost_hops` in an A2A message) with the
number of agents the request already passed through. Ghost refuses requests at
the user's hop limit (default 3), echoes of its own messages
(`X-Ghost-Instance`), duplicates within a few minutes, and senders that write
too often.
