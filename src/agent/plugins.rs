//! Ghost Plugin Manager (Core Pillar 4).
//!
//! Synthesizes OpenClaw's 1-click plugin catalog, Hermes Agent's optional-mcps
//! presets, OpenDots's per-connection trust/approval controls, and OpenJarvis's
//! capability-gated plugins into one unified registry backed by `mcp.json` +
//! `vault.json` + `skills/`.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::mcp::{self, McpFile, ServerCfg};
use super::sandbox::{SandboxPolicy, TrustTier};

#[derive(Clone, Debug, Serialize)]
pub struct EnvReq {
    pub key: &'static str,
    pub label: &'static str,
    pub is_header: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct PluginPreset {
    pub id: &'static str,
    pub title: &'static str,
    pub category: &'static str,
    pub source: &'static str,
    pub description: &'static str,
    pub transport: &'static str, // "streamable-http" | "sse" | "stdio"
    pub url: Option<&'static str>,
    pub command: Option<&'static str>,
    pub args: &'static [&'static str],
    pub needs: &'static str,
    pub required_env: &'static [EnvReq],
    pub default_trust: TrustTier,
    pub default_allow_write: bool,
    pub recommended_skills: &'static [&'static str],
    pub keywords: &'static [&'static str],
    pub starter: bool,
}

pub const PRESETS: &[PluginPreset] = &[
    // ── Docs & Code Intelligence (Zero-key Remote HTTP/SSE) ───────────────────
    PluginPreset {
        id: "context7",
        title: "Context7 Docs",
        category: "docs",
        source: "hermes",
        description: "Up-to-date library documentation and official code examples.",
        transport: "streamable-http",
        url: Some("https://mcp.context7.com/mcp"),
        command: None,
        args: &[],
        needs: "Remote HTTP",
        required_env: &[],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: false,
        recommended_skills: &["deep-research", "researcher", "technical-documentation"],
        keywords: &["docs", "library", "api", "sdk", "rust", "python", "react", "nextjs"],
        starter: true,
    },
    PluginPreset {
        id: "deepwiki",
        title: "DeepWiki GitHub",
        category: "docs",
        source: "hermes",
        description: "Ask architecture questions and browse docs of any public GitHub repo.",
        transport: "streamable-http",
        url: Some("https://mcp.deepwiki.com/mcp"),
        command: None,
        args: &[],
        needs: "Remote HTTP",
        required_env: &[],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: false,
        recommended_skills: &["codebase-inspection", "github", "researcher"],
        keywords: &["github", "repo", "wiki", "architecture", "open source"],
        starter: true,
    },
    PluginPreset {
        id: "microsoft-learn",
        title: "Microsoft Learn",
        category: "docs",
        source: "mcp-official",
        description: "Official Microsoft, Windows Win32/UIA, Azure and .NET docs.",
        transport: "streamable-http",
        url: Some("https://learn.microsoft.com/api/mcp"),
        command: None,
        args: &[],
        needs: "Remote HTTP",
        required_env: &[],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: false,
        recommended_skills: &["deep-research", "technical-documentation"],
        keywords: &["windows", "win32", "azure", "dotnet", "microsoft", "webview2"],
        starter: false,
    },
    PluginPreset {
        id: "aws-knowledge",
        title: "AWS Knowledge",
        category: "docs",
        source: "mcp-official",
        description: "Official AWS docs, API references and cloud best practices.",
        transport: "streamable-http",
        url: Some("https://knowledge-mcp.global.api.aws"),
        command: None,
        args: &[],
        needs: "Remote HTTP",
        required_env: &[],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: false,
        recommended_skills: &["devops-workflow", "deep-research"],
        keywords: &["aws", "s3", "lambda", "ec2", "iam", "cloud"],
        starter: false,
    },

    // ── Core Local Workspace & Memory (Scoped / Sandboxed) ───────────────────
    PluginPreset {
        id: "filesystem",
        title: "Filesystem (Scoped)",
        category: "core",
        source: "mcp-official",
        description: "Structured file read/search/edit inside your user folder (Documents, Desktop, Downloads).",
        transport: "stdio",
        url: None,
        command: Some("npx"),
        // Expanded when the server starts, so it is the right folder on any computer.
        args: &["-y", "@modelcontextprotocol/server-filesystem", "%USERPROFILE%"],
        needs: "Node",
        required_env: &[],
        default_trust: TrustTier::Scoped,
        default_allow_write: true,
        recommended_skills: &["codebase-inspection", "software-engineer"],
        keywords: &["files", "filesystem", "workspace", "directory", "folder"],
        starter: true,
    },
    PluginPreset {
        id: "git",
        title: "Git Repository",
        category: "dev",
        source: "mcp-official",
        description: "Inspect commits, diffs, status, branches and log safely via MCP.",
        transport: "stdio",
        url: None,
        command: Some("uvx"),
        args: &["mcp-server-git"],
        needs: "uv",
        required_env: &[],
        default_trust: TrustTier::Scoped,
        default_allow_write: true,
        recommended_skills: &["pr-management", "code-review", "github"],
        keywords: &["git", "commit", "diff", "branch", "repo", "pr"],
        starter: true,
    },
    PluginPreset {
        id: "memory",
        title: "Knowledge Graph Memory",
        category: "core",
        source: "openclaw",
        description: "Persistent entity-relation knowledge graph stored across sessions.",
        transport: "stdio",
        url: None,
        command: Some("npx"),
        args: &["-y", "@modelcontextprotocol/server-memory"],
        needs: "Node",
        required_env: &[],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: true,
        recommended_skills: &["agent-memory", "deep-research"],
        keywords: &["memory", "knowledge", "graph", "remember", "entities"],
        starter: true,
    },
    PluginPreset {
        id: "sequential-thinking",
        title: "Sequential Thinking",
        category: "core",
        source: "mcp-official",
        description: "Structured multi-step reasoning and hypothesis verification scratchpad.",
        transport: "stdio",
        url: None,
        command: Some("npx"),
        args: &["-y", "@modelcontextprotocol/server-sequential-thinking"],
        needs: "Node",
        required_env: &[],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: false,
        recommended_skills: &["tool-reasoning", "software-architect", "systematic-debugging"],
        keywords: &["reasoning", "plan", "architecture", "debug", "think"],
        starter: true,
    },
    PluginPreset {
        id: "fetch",
        title: "Web Fetch (Markdown)",
        category: "web",
        source: "mcp-official",
        description: "Fetch public web pages and convert HTML cleanly into Markdown.",
        transport: "stdio",
        url: None,
        command: Some("uvx"),
        args: &["mcp-server-fetch"],
        needs: "uv",
        required_env: &[],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: false,
        recommended_skills: &["web-access", "deep-research", "summarize-research"],
        keywords: &["fetch", "url", "scrape", "http", "markdown", "web"],
        starter: true,
    },
    PluginPreset {
        id: "time",
        title: "Time & Timezone",
        category: "core",
        source: "mcp-official",
        description: "Accurate UTC / local time lookup and timezone conversion.",
        transport: "stdio",
        url: None,
        command: Some("uvx"),
        args: &["mcp-server-time"],
        needs: "uv",
        required_env: &[],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: false,
        recommended_skills: &["productivity-suite"],
        keywords: &["time", "timezone", "date", "schedule"],
        starter: true,
    },

    // ── Web, Browser & Search ────────────────────────────────────────────────
    PluginPreset {
        id: "playwright",
        title: "Playwright Browser",
        category: "web",
        source: "openclaw",
        description: "Drive headless/headed browser with structured accessibility snapshots.",
        transport: "stdio",
        url: None,
        command: Some("npx"),
        args: &["-y", "@playwright/mcp@latest"],
        needs: "Node",
        required_env: &[],
        default_trust: TrustTier::Scoped,
        default_allow_write: true,
        recommended_skills: &["browser-qa", "browser-use", "control-ui-e2e"],
        keywords: &["playwright", "browser", "web", "qa", "dom", "e2e"],
        starter: false,
    },
    PluginPreset {
        id: "ddg-search",
        title: "DuckDuckGo Search",
        category: "web",
        source: "openclaw",
        description: "Free web search & content fetch via DuckDuckGo without API keys.",
        transport: "stdio",
        url: None,
        command: Some("uvx"),
        args: &["duckduckgo-mcp-server"],
        needs: "uv",
        required_env: &[],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: false,
        recommended_skills: &["search-tool", "web-access", "deep-research"],
        keywords: &["search", "duckduckgo", "web", "google", "research"],
        starter: false,
    },
    PluginPreset {
        id: "brave-search",
        title: "Brave Web Search",
        category: "web",
        source: "mcp-official",
        description: "Fast web + local search backed by Brave Search API (key in Vault).",
        transport: "stdio",
        url: None,
        command: Some("npx"),
        args: &["-y", "@modelcontextprotocol/server-brave-search"],
        needs: "Node + Key",
        required_env: &[EnvReq {
            key: "BRAVE_API_KEY",
            label: "Brave API Key",
            is_header: false,
        }],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: false,
        recommended_skills: &["search-tool", "deep-research"],
        keywords: &["brave", "search", "web", "news"],
        starter: false,
    },
    PluginPreset {
        id: "firecrawl",
        title: "Firecrawl Extractor",
        category: "web",
        source: "openclaw",
        description: "Crawl JS-heavy websites & docs cleanly into structured Markdown/JSON.",
        transport: "stdio",
        url: None,
        command: Some("npx"),
        args: &["-y", "firecrawl-mcp"],
        needs: "Node + Key",
        required_env: &[EnvReq {
            key: "FIRECRAWL_API_KEY",
            label: "Firecrawl API Key",
            is_header: false,
        }],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: false,
        recommended_skills: &["web-access", "deep-research"],
        keywords: &["firecrawl", "crawl", "scrape", "markdown"],
        starter: false,
    },
    PluginPreset {
        id: "tavily",
        title: "Tavily AI Search",
        category: "web",
        source: "openclaw",
        description: "AI-grounded search & deep web extraction with citations.",
        transport: "stdio",
        url: None,
        command: Some("npx"),
        args: &["-y", "tavily-mcp@latest"],
        needs: "Node + Key",
        required_env: &[EnvReq {
            key: "TAVILY_API_KEY",
            label: "Tavily API Key",
            is_header: false,
        }],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: false,
        recommended_skills: &["deep-research", "search-tool", "grounded-citations"],
        keywords: &["tavily", "search", "research", "citations"],
        starter: false,
    },

    // ── Dev, Repos & Security ────────────────────────────────────────────────
    PluginPreset {
        id: "github",
        title: "GitHub Issues & PRs",
        category: "dev",
        source: "openclaw",
        description: "Search repos, read files, manage PRs and issues on GitHub.",
        transport: "stdio",
        url: None,
        command: Some("npx"),
        args: &["-y", "@modelcontextprotocol/server-github"],
        needs: "Node + PAT",
        required_env: &[EnvReq {
            key: "GITHUB_PERSONAL_ACCESS_TOKEN",
            label: "GitHub Personal Access Token",
            is_header: false,
        }],
        default_trust: TrustTier::Scoped,
        default_allow_write: true,
        recommended_skills: &["github", "pr-management", "code-review"],
        keywords: &["github", "pr", "issue", "repo", "commit"],
        starter: false,
    },
    PluginPreset {
        id: "atlassian",
        title: "Atlassian (Jira & Confluence)",
        category: "productivity",
        source: "claude",
        description: "Search, read and update Jira issues and Confluence pages remotely.",
        transport: "sse",
        url: Some("https://mcp.atlassian.com/v1/sse"),
        command: None,
        args: &[],
        needs: "Remote + Token",
        required_env: &[EnvReq {
            key: "Authorization",
            label: "Authorization Header (Bearer <token>)",
            is_header: true,
        }],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: true,
        recommended_skills: &["project-manager", "product-manager"],
        keywords: &["atlassian", "jira", "confluence", "ticket"],
        starter: false,
    },
    PluginPreset {
        id: "canva",
        title: "Canva Design",
        category: "productivity",
        source: "claude",
        description: "Search, inspect and export Canva designs cleanly via remote MCP.",
        transport: "streamable-http",
        url: Some("https://mcp.canva.com/mcp"),
        command: None,
        args: &[],
        needs: "Remote + Token",
        required_env: &[EnvReq {
            key: "Authorization",
            label: "Authorization Header (Bearer <token>)",
            is_header: true,
        }],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: true,
        recommended_skills: &["creative-content"],
        keywords: &["canva", "design", "poster", "slide"],
        starter: false,
    },
    PluginPreset {
        id: "vercel",
        title: "Vercel Deployments",
        category: "dev",
        source: "hermes",
        description: "Inspect Vercel projects, deployments, domains and runtime logs.",
        transport: "streamable-http",
        url: Some("https://mcp.vercel.com"),
        command: None,
        args: &[],
        needs: "Remote + Token",
        required_env: &[EnvReq {
            key: "Authorization",
            label: "Authorization Header (Bearer <token>)",
            is_header: true,
        }],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: false,
        recommended_skills: &["devops-workflow"],
        keywords: &["vercel", "deploy", "frontend", "nextjs"],
        starter: false,
    },

    // ── Data, SQL & Documents ────────────────────────────────────────────────
    PluginPreset {
        id: "sqlite",
        title: "SQLite Query",
        category: "data",
        source: "mcp-official",
        description: "Inspect schemas and query local SQLite databases cleanly.",
        transport: "stdio",
        url: None,
        command: Some("uvx"),
        // Archived upstream: it needs the MCP 1 library (see mcp::UVX_PINS).
        args: &["--with", "mcp<2", "mcp-server-sqlite", "--db-path", "%USERPROFILE%\\ghost.db"],
        needs: "uv",
        required_env: &[],
        default_trust: TrustTier::Scoped,
        default_allow_write: true,
        recommended_skills: &["data-science"],
        keywords: &["sqlite", "sql", "database", "db", "query"],
        starter: false,
    },
    PluginPreset {
        id: "postgres",
        title: "PostgreSQL",
        category: "data",
        source: "mcp-official",
        description: "Read-only / schema-inspected SQL queries against PostgreSQL.",
        transport: "stdio",
        url: None,
        command: Some("npx"),
        args: &["-y", "@modelcontextprotocol/server-postgres", "postgresql://localhost/postgres"],
        needs: "Node + URI",
        required_env: &[EnvReq {
            key: "POSTGRES_URL",
            label: "Postgres Connection String (optional edit)",
            is_header: false,
        }],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: false,
        recommended_skills: &["data-science"],
        keywords: &["postgres", "postgresql", "sql", "database"],
        starter: false,
    },
    PluginPreset {
        id: "stripe",
        title: "Stripe Billing",
        category: "data",
        source: "codex",
        description: "Inspect Stripe customers, payments, subscriptions and invoices.",
        transport: "streamable-http",
        url: Some("https://mcp.stripe.com"),
        command: None,
        args: &[],
        needs: "Remote + Key",
        required_env: &[EnvReq {
            key: "Authorization",
            label: "Authorization Header (Bearer rk_... / sk_...)",
            is_header: true,
        }],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: false,
        recommended_skills: &["finance-tools"],
        keywords: &["stripe", "payment", "billing", "invoice"],
        starter: false,
    },

    // ── Cloud, Productivity & Design (Remote Streamable HTTP / SSE) ──────────
    PluginPreset {
        id: "linear",
        title: "Linear Issues",
        category: "productivity",
        source: "hermes",
        description: "Manage Linear issues, cycles, projects and sprints remotely.",
        transport: "streamable-http",
        url: Some("https://mcp.linear.app/mcp"),
        command: None,
        args: &[],
        needs: "Remote + Key",
        required_env: &[EnvReq {
            key: "Authorization",
            label: "Authorization Header (Bearer <token>)",
            is_header: true,
        }],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: true,
        recommended_skills: &["project-manager", "product-manager"],
        keywords: &["linear", "issue", "sprint", "ticket"],
        starter: false,
    },
    PluginPreset {
        id: "notion",
        title: "Notion Workspace",
        category: "productivity",
        source: "openclaw",
        description: "Search, read and update Notion pages and databases remotely.",
        transport: "streamable-http",
        url: Some("https://mcp.notion.com/mcp"),
        command: None,
        args: &[],
        needs: "Remote + Token",
        required_env: &[EnvReq {
            key: "Authorization",
            label: "Authorization Header (Bearer ntn_...)",
            is_header: true,
        }],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: true,
        recommended_skills: &["notes-manager", "docs-writing"],
        keywords: &["notion", "notes", "wiki", "docs", "database"],
        starter: false,
    },
    PluginPreset {
        id: "figma",
        title: "Figma Design",
        category: "productivity",
        source: "hermes",
        description: "Inspect Figma frames, styles, components and design specs.",
        transport: "streamable-http",
        url: Some("https://mcp.figma.com/mcp"),
        command: None,
        args: &[],
        needs: "Remote + Token",
        required_env: &[EnvReq {
            key: "Authorization",
            label: "Authorization Header (Bearer figd_...)",
            is_header: true,
        }],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: false,
        recommended_skills: &["web-development", "creative-content"],
        keywords: &["figma", "design", "ui", "mockup", "wireframe"],
        starter: false,
    },
    PluginPreset {
        id: "supabase",
        title: "Supabase Cloud",
        category: "data",
        source: "hermes",
        description: "Inspect projects, SQL tables, edge functions and logs on Supabase.",
        transport: "streamable-http",
        url: Some("https://mcp.supabase.com/mcp"),
        command: None,
        args: &[],
        needs: "Remote + Token",
        required_env: &[EnvReq {
            key: "Authorization",
            label: "Authorization Header (Bearer sbp_...)",
            is_header: true,
        }],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: true,
        recommended_skills: &["data-science", "devops-workflow"],
        keywords: &["supabase", "database", "postgres", "auth", "edge"],
        starter: false,
    },
    PluginPreset {
        id: "sentry",
        title: "Sentry Error Tracking",
        category: "dev",
        source: "hermes",
        description: "Triage live production crashes, stack traces and releases.",
        transport: "streamable-http",
        url: Some("https://mcp.sentry.dev/mcp"),
        command: None,
        args: &[],
        needs: "Remote + Token",
        required_env: &[EnvReq {
            key: "Authorization",
            label: "Authorization Header (Bearer sntrys_...)",
            is_header: true,
        }],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: false,
        recommended_skills: &["debug-error", "systematic-debugging"],
        keywords: &["sentry", "error", "crash", "trace", "bug"],
        starter: false,
    },
    PluginPreset {
        id: "cloudflare",
        title: "Cloudflare Workers",
        category: "dev",
        source: "hermes",
        description: "Manage Workers, KV, D1, R2 and DNS via Cloudflare MCP.",
        transport: "streamable-http",
        url: Some("https://mcp.cloudflare.com/mcp?codemode=false"),
        command: None,
        args: &[],
        needs: "Remote + Token",
        required_env: &[EnvReq {
            key: "Authorization",
            label: "Authorization Header (Bearer ...)",
            is_header: true,
        }],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: true,
        recommended_skills: &["devops-workflow"],
        keywords: &["cloudflare", "workers", "dns", "kv", "d1"],
        starter: false,
    },
    PluginPreset {
        id: "slack",
        title: "Slack Workspace",
        category: "productivity",
        source: "openclaw",
        description: "Read channels, search threads and post team updates.",
        transport: "stdio",
        url: None,
        command: Some("npx"),
        args: &["-y", "@modelcontextprotocol/server-slack"],
        needs: "Node + Token",
        required_env: &[
            EnvReq {
                key: "SLACK_BOT_TOKEN",
                label: "Slack Bot Token (xoxb-...)",
                is_header: false,
            },
            EnvReq {
                key: "SLACK_TEAM_ID",
                label: "Slack Team ID (T...)",
                is_header: false,
            },
        ],
        default_trust: TrustTier::Sandboxed,
        default_allow_write: true,
        recommended_skills: &["agent-coordination", "productivity-suite"],
        keywords: &["slack", "chat", "message", "channel"],
        starter: false,
    },

    // ── Google: Gmail, Calendar & Drive (OAuth) ──────────────────────────────
    PluginPreset {
        id: "google-workspace",
        title: "Google Workspace",
        category: "productivity",
        source: "community",
        description: "Gmail, Calendar, Drive, Docs and Sheets in one connector. Reuses a Google Cloud OAuth app (the same client ID/secret as Ghost's Gmail trigger).",
        transport: "stdio",
        url: None,
        command: Some("uvx"),
        args: &["workspace-mcp"],
        needs: "uv + Google OAuth app",
        required_env: &[
            EnvReq {
                key: "GOOGLE_OAUTH_CLIENT_ID",
                label: "Google OAuth Client ID (…apps.googleusercontent.com)",
                is_header: false,
            },
            EnvReq {
                key: "GOOGLE_OAUTH_CLIENT_SECRET",
                label: "Google OAuth Client Secret",
                is_header: false,
            },
        ],
        default_trust: TrustTier::Scoped,
        default_allow_write: true,
        recommended_skills: &["google-workspace", "mail-tool", "productivity-suite"],
        keywords: &["google", "gmail", "email", "mail", "calendar", "drive", "docs", "sheets", "meeting", "event"],
        starter: false,
    },
    PluginPreset {
        id: "gmail",
        title: "Gmail",
        category: "productivity",
        source: "community",
        description: "Read, search, draft and send Gmail. Opens Google sign-in in your browser the first time it runs; no key to paste here.",
        transport: "stdio",
        url: None,
        command: Some("npx"),
        args: &["-y", "@gongrzhe/server-gmail-autoauth-mcp"],
        needs: "Node + Google sign-in",
        required_env: &[],
        default_trust: TrustTier::Scoped,
        default_allow_write: true,
        recommended_skills: &["mail-tool", "productivity-suite"],
        keywords: &["gmail", "email", "mail", "inbox", "send", "reply", "google"],
        starter: false,
    },
    PluginPreset {
        id: "google-calendar",
        title: "Google Calendar",
        category: "productivity",
        source: "community",
        description: "See, create and update Google Calendar events. Opens Google sign-in in your browser the first time it runs.",
        transport: "stdio",
        url: None,
        command: Some("npx"),
        args: &["-y", "@cocal/google-calendar-mcp"],
        needs: "Node + Google sign-in",
        required_env: &[],
        default_trust: TrustTier::Scoped,
        default_allow_write: true,
        recommended_skills: &["productivity-suite", "google-workspace"],
        keywords: &["calendar", "google", "event", "meeting", "schedule", "appointment", "reminder"],
        starter: false,
    },
];

pub fn find_preset(id: &str) -> Option<&'static PluginPreset> {
    let target = id.trim().to_ascii_lowercase();
    PRESETS.iter().find(|p| p.id == target)
}

// ── Plugin SDK: community plugins from `ghost-plugin.json` manifests ─────────

/// A secret a plugin needs: an environment variable, or an HTTP header.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EnvField {
    pub key: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub is_header: bool,
}

/// One plugin, from the built-in catalog or a community manifest.
#[derive(Clone, Debug)]
pub struct Desc {
    pub id: String,
    pub title: String,
    pub category: String,
    pub source: String,
    pub description: String,
    pub transport: String,
    pub url: Option<String>,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub needs: String,
    pub required_env: Vec<EnvField>,
    pub default_trust: TrustTier,
    pub default_allow_write: bool,
    pub recommended_skills: Vec<String>,
    pub keywords: Vec<String>,
    pub version: String,
    pub author: String,
    pub homepage: String,
    /// `data:` URI of the plugin's own icon (shown in an <img>, never as markup).
    pub icon: Option<String>,
    pub brand: String,
    pub skills_dir: Option<PathBuf>,
    pub community: bool,
}

impl From<&PluginPreset> for Desc {
    fn from(p: &PluginPreset) -> Self {
        Self {
            id: p.id.into(),
            title: p.title.into(),
            category: p.category.into(),
            source: p.source.into(),
            description: p.description.into(),
            transport: p.transport.into(),
            url: p.url.map(str::to_owned),
            command: p.command.map(str::to_owned),
            args: p.args.iter().map(|s| (*s).to_owned()).collect(),
            cwd: None,
            needs: p.needs.into(),
            required_env: p
                .required_env
                .iter()
                .map(|r| EnvField {
                    key: r.key.into(),
                    label: r.label.into(),
                    is_header: r.is_header,
                })
                .collect(),
            default_trust: p.default_trust,
            default_allow_write: p.default_allow_write,
            recommended_skills: p
                .recommended_skills
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            keywords: p.keywords.iter().map(|s| (*s).to_owned()).collect(),
            version: String::new(),
            author: String::new(),
            homepage: String::new(),
            icon: None,
            brand: String::new(),
            skills_dir: None,
            community: false,
        }
    }
}

pub const MANIFEST: &str = "ghost-plugin.json";

#[derive(Debug, Deserialize)]
struct Manifest {
    id: String,
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    homepage: String,
    #[serde(default)]
    icon: String,
    #[serde(default)]
    brand_color: String,
    #[serde(default)]
    keywords: Vec<String>,
    #[serde(default)]
    skills: String,
    #[serde(default)]
    recommended_skills: Vec<String>,
    mcp: ManifestMcp,
    #[serde(default)]
    trust: Option<TrustTier>,
    #[serde(default)]
    allow_write: bool,
}

#[derive(Debug, Deserialize)]
struct ManifestMcp {
    #[serde(default)]
    transport: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    env: Vec<EnvField>,
}

/// Where community plugins live: Ghost's own folder, next to ghost.exe, and Ghost's source.
pub fn plugin_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut v = vec![dir.join("plugins")];
    if let Some(p) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|p| p.join("plugins")))
    {
        v.push(p);
    }
    v.extend(
        crate::config::source_dir()
            .map(|d| d.join("plugins"))
            .filter(|d| d.is_dir()),
    );
    v
}

fn inside(root: &Path, rel: &str) -> Result<PathBuf> {
    let root = root.canonicalize()?;
    let p = root
        .join(rel)
        .canonicalize()
        .with_context(|| format!("{rel} not found"))?;
    if !p.starts_with(&root) {
        bail!("{rel} points outside the plugin folder");
    }
    Ok(p)
}

fn icon_data_uri(root: &Path, rel: &str) -> Result<String> {
    use base64::Engine;
    let p = inside(root, rel)?;
    let mime = match p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        _ => bail!("the icon must be .svg, .png, .jpg or .webp"),
    };
    let bytes = std::fs::read(&p)?;
    if bytes.len() > 64 * 1024 {
        bail!("the icon is larger than 64 KB");
    }
    Ok(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

fn load_manifest(root: &Path) -> Result<Desc> {
    let text = std::fs::read_to_string(root.join(MANIFEST))?;
    let m: Manifest = serde_json::from_str(&text).context("not a valid ghost-plugin.json")?;
    let id = m.id.trim().to_owned();
    let ok_id = !id.is_empty()
        && id.len() <= 40
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !ok_id {
        bail!("id must be 1-40 characters of a-z, 0-9, '-' or '_'");
    }
    if m.title.trim().is_empty() || m.title.chars().count() > 60 {
        bail!("title must be 1-60 characters");
    }
    let plugin_dir = root.to_string_lossy().into_owned();
    let sub = |s: &str| s.replace("${PLUGIN_DIR}", &plugin_dir);
    let (transport, needs) = match (&m.mcp.url, &m.mcp.command) {
        (Some(u), _) => {
            super::text::validate_http_url_with(u, true).context("mcp.url")?;
            let t = if m.mcp.transport == "sse" {
                "sse"
            } else {
                "streamable-http"
            };
            (
                t.to_owned(),
                if m.mcp.env.is_empty() {
                    "Remote HTTP"
                } else {
                    "Remote + Key"
                },
            )
        }
        (None, Some(c)) if !c.trim().is_empty() => (
            "stdio".to_owned(),
            if m.mcp.env.is_empty() {
                "Local program"
            } else {
                "Local + Key"
            },
        ),
        _ => bail!("mcp needs a url (remote server) or a command (local program)"),
    };
    if m.mcp.env.iter().any(|e| e.key.trim().is_empty()) {
        bail!("every mcp.env entry needs a key");
    }
    let icon = if m.icon.trim().is_empty() {
        None
    } else {
        match icon_data_uri(root, m.icon.trim()) {
            Ok(u) => Some(u),
            Err(e) => {
                tracing::warn!("plugin {id}: icon skipped: {e:#}");
                None
            }
        }
    };
    let skills_dir = if m.skills.trim().is_empty() {
        None
    } else {
        Some(inside(root, m.skills.trim()).context("skills folder")?)
    };
    let brand = m.brand_color.trim();
    let brand = if brand.len() == 7
        && brand.starts_with('#')
        && brand[1..].chars().all(|c| c.is_ascii_hexdigit())
    {
        brand.to_owned()
    } else {
        String::new()
    };
    Ok(Desc {
        id,
        title: m.title.trim().to_owned(),
        category: if m.category.trim().is_empty() {
            "community".into()
        } else {
            m.category.trim().to_ascii_lowercase()
        },
        source: "community".into(),
        description: m.description.chars().take(300).collect(),
        transport,
        url: m.mcp.url.clone(),
        command: m.mcp.command.as_deref().map(sub),
        args: m.mcp.args.iter().map(|a| sub(a)).collect(),
        cwd: m
            .mcp
            .cwd
            .as_deref()
            .map(sub)
            .or_else(|| Some(plugin_dir.clone())),
        needs: needs.into(),
        required_env: m
            .mcp
            .env
            .iter()
            .map(|e| EnvField {
                key: e.key.trim().to_owned(),
                label: if e.label.trim().is_empty() {
                    e.key.trim().to_owned()
                } else {
                    e.label.trim().to_owned()
                },
                is_header: e.is_header,
            })
            .collect(),
        // Community code starts sandboxed unless its manifest asks for Scoped; Trusted is
        // only ever set by the user.
        default_trust: match m.trust {
            Some(TrustTier::Scoped) => TrustTier::Scoped,
            _ => TrustTier::Sandboxed,
        },
        default_allow_write: m.allow_write,
        recommended_skills: m.recommended_skills,
        keywords: m
            .keywords
            .into_iter()
            .map(|k| k.to_ascii_lowercase())
            .collect(),
        version: m.version,
        author: m.author,
        homepage: m.homepage,
        icon,
        brand,
        skills_dir,
        community: true,
    })
}

/// Scan the plugin folders; returns the plugins and one message per broken manifest.
pub fn community(dir: &Path) -> (Vec<Desc>, Vec<String>) {
    let mut out: Vec<Desc> = Vec::new();
    let mut errors = Vec::new();
    for root in plugin_dirs(dir) {
        let Ok(rd) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.join(MANIFEST).is_file() {
                continue;
            }
            match load_manifest(&p) {
                Ok(d) if find_preset(&d.id).is_some() => errors.push(format!(
                    "{}: id `{}` is taken by a built-in plugin",
                    p.display(),
                    d.id
                )),
                Ok(d) => {
                    if !out.iter().any(|x| x.id == d.id) {
                        out.push(d);
                    }
                }
                Err(e) => errors.push(format!("{}: {e:#}", p.join(MANIFEST).display())),
            }
        }
    }
    out.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
    (out, errors)
}

pub fn find_desc(dir: &Path, id: &str) -> Option<Desc> {
    if let Some(p) = find_preset(id) {
        return Some(Desc::from(p));
    }
    let target = id.trim().to_ascii_lowercase();
    community(dir).0.into_iter().find(|d| d.id == target)
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let dest = to.join(entry.file_name());
        if kind.is_dir() {
            copy_dir(&entry.path(), &dest)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), dest)?;
        }
    }
    Ok(())
}

/// Copy a plugin's skills (folders holding SKILL.md) into Ghost's skills, never overwriting.
fn install_skills(dir: &Path, from: &Path) -> Result<usize> {
    let target = dir.join("skills");
    let mut added = 0;
    for entry in std::fs::read_dir(from)?.flatten() {
        let src = entry.path();
        if !src.join("SKILL.md").is_file() {
            continue;
        }
        let dest = target.join(entry.file_name());
        if dest.exists() {
            continue;
        }
        copy_dir(&src, &dest)?;
        added += 1;
    }
    Ok(added)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ConnectInput {
    #[serde(default)]
    pub secrets: BTreeMap<String, String>,
    #[serde(default)]
    pub trust: Option<TrustTier>,
    #[serde(default)]
    pub allow_terminal: Option<bool>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// Seed safe starter MCP presets if `mcp.json` does not exist yet on first launch.
/// Remote HTTP zero-key servers (`context7`, `deepwiki`) start enabled immediately;
/// local stdio starter servers stay pre-configured (`disabled: true`) so startup
/// does not block spawning npm/uvx downloads until clicked.
pub fn seed_starter_if_missing(dir: &Path) {
    let file_path = mcp::path(dir);
    if file_path.exists() {
        return;
    }
    let mut mf = McpFile::default();
    for p in PRESETS.iter().filter(|p| p.starter) {
        let auto_enable = p.url.is_some() && p.required_env.is_empty();
        let cfg = ServerCfg {
            command: p.command.map(str::to_owned),
            args: p.args.iter().map(|s| (*s).to_owned()).collect(),
            env: BTreeMap::new(),
            cwd: None,
            url: p.url.map(str::to_owned),
            headers: BTreeMap::new(),
            transport: Some(p.transport.to_owned()),
            disabled: !auto_enable,
            description: p.description.to_owned(),
            timeout: None,
            sandbox: SandboxPolicy {
                trust: p.default_trust,
                allow_terminal: false,
                allow_write: p.default_allow_write,
                allow_network: true,
                require_approval_writes: p.default_trust == TrustTier::Sandboxed
                    && p.default_allow_write,
                allowed_paths: Vec::new(),
                blocked_tools: Vec::new(),
                env_passthrough: Vec::new(),
            },
        };
        let _ = mf.upsert(p.id, cfg);
    }
    if let Err(e) = mf.save(dir) {
        tracing::warn!("plugins: starter mcp.json seed failed: {e:#}");
    } else {
        tracing::info!("plugins: seeded starter OpenClaw/Hermes MCP catalog into mcp.json");
    }
}

/// 1-click install / connect a built-in or community plugin into `mcp.json`,
/// sealing any keys into `vault.json` and copying the plugin's skills.
pub fn connect_preset(dir: &Path, id: &str, opts: ConnectInput) -> Result<String> {
    let p = find_desc(dir, id).with_context(|| format!("unknown plugin `{id}`"))?;
    let note = connect_desc(dir, &p, opts)?;
    match &p.skills_dir {
        Some(sd) => match install_skills(dir, sd) {
            Ok(n) if n > 0 => Ok(format!("{note} · added {n} skill(s)")),
            Ok(_) => Ok(note),
            Err(e) => Ok(format!("{note} · skills not copied: {e:#}")),
        },
        None => Ok(note),
    }
}

fn connect_desc(dir: &Path, p: &Desc, opts: ConnectInput) -> Result<String> {
    let mut mf = McpFile::load(dir).unwrap_or_default();
    let old = mf.servers.get(&p.id).cloned();

    let mut env = old.as_ref().map(|o| o.env.clone()).unwrap_or_default();
    let mut headers = old.as_ref().map(|o| o.headers.clone()).unwrap_or_default();
    let mut se = BTreeMap::new();
    let mut sh = BTreeMap::new();

    for (k, v) in opts.secrets {
        let trimmed = v.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(req) = p
            .required_env
            .iter()
            .find(|r| r.key.eq_ignore_ascii_case(&k))
        {
            if req.is_header {
                let formatted = if req.key.eq_ignore_ascii_case("Authorization")
                    && !trimmed.to_ascii_lowercase().starts_with("bearer ")
                {
                    format!("Bearer {trimmed}")
                } else {
                    trimmed.to_owned()
                };
                sh.insert(req.key.clone(), formatted);
            } else {
                se.insert(req.key.clone(), trimmed.to_owned());
            }
        } else if k.eq_ignore_ascii_case("Authorization") {
            sh.insert(k, trimmed.to_owned());
        } else {
            se.insert(k, trimmed.to_owned());
        }
    }

    if !se.is_empty() {
        mcp::seal_secrets(dir, &p.id, &mut se)?;
        env.extend(se);
    }
    if !sh.is_empty() {
        mcp::seal_secrets(dir, &p.id, &mut sh)?;
        headers.extend(sh);
    }

    // Special convenience for PostgreSQL preset: accept POSTGRES_URL into args[2]
    let mut args: Vec<String> = old
        .as_ref()
        .map(|o| o.args.clone())
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| p.args.clone());
    if p.id == "postgres" {
        if let Some(pg) = env.remove("POSTGRES_URL") {
            if let Ok(Some(uri)) = super::vault::get(dir, pg.strip_prefix("vault:").unwrap_or(&pg))
            {
                if args.len() >= 3 {
                    args[2] = uri;
                }
            }
        }
    }

    // Verify all required env/header secrets are present before enabling.
    let mut missing: Vec<&str> = Vec::new();
    for req in &p.required_env {
        if p.id == "postgres" && req.key == "POSTGRES_URL" {
            continue;
        }
        let has_key = if req.is_header {
            headers.contains_key(req.key.as_str())
        } else {
            env.contains_key(req.key.as_str())
        };
        if !has_key {
            missing.push(req.key.as_str());
        }
    }
    if !missing.is_empty() && opts.enabled.unwrap_or(true) {
        bail!(
            "{} needs {} first — paste it in the card and click Save & Connect.",
            p.title,
            missing.join(", ")
        );
    }

    let trust = opts
        .trust
        .or_else(|| old.as_ref().map(|o| o.sandbox.trust))
        .unwrap_or(p.default_trust);
    let allow_terminal = opts
        .allow_terminal
        .or_else(|| old.as_ref().map(|o| o.sandbox.allow_terminal))
        .unwrap_or(false)
        && trust == TrustTier::Trusted;

    let sandbox = SandboxPolicy {
        trust,
        allow_terminal,
        allow_write: p.default_allow_write,
        allow_network: true,
        require_approval_writes: trust == TrustTier::Sandboxed && p.default_allow_write,
        allowed_paths: old
            .as_ref()
            .map(|o| o.sandbox.allowed_paths.clone())
            .unwrap_or_default(),
        blocked_tools: old
            .as_ref()
            .map(|o| o.sandbox.blocked_tools.clone())
            .unwrap_or_default(),
        env_passthrough: old
            .as_ref()
            .map(|o| o.sandbox.env_passthrough.clone())
            .unwrap_or_default(),
    };

    let cfg = ServerCfg {
        command: p.command.clone(),
        args,
        env,
        cwd: old
            .as_ref()
            .and_then(|o| o.cwd.clone())
            .or_else(|| p.cwd.clone()),
        url: p.url.clone(),
        headers,
        transport: Some(p.transport.clone()),
        disabled: !opts.enabled.unwrap_or(true),
        description: p.description.clone(),
        timeout: old.as_ref().and_then(|o| o.timeout),
        sandbox,
    };

    mf.upsert(&p.id, cfg)?;
    mf.save(dir)?;
    Ok(format!("Connected {} ({})", p.title, trust.as_str()))
}

pub fn set_server_sandbox(
    dir: &Path,
    name: &str,
    trust: TrustTier,
    allow_terminal: bool,
    require_approval_writes: bool,
) -> Result<()> {
    let mut mf = McpFile::load(dir)?;
    let srv = mf
        .servers
        .get_mut(name)
        .with_context(|| format!("server `{name}` is not configured"))?;
    srv.sandbox.trust = trust;
    srv.sandbox.allow_terminal = allow_terminal && trust == TrustTier::Trusted;
    srv.sandbox.require_approval_writes = require_approval_writes;
    mf.save(dir)
}

fn entry_json(p: &Desc, servers: &[Value]) -> Value {
    let live = servers
        .iter()
        .find(|s| s["name"].as_str() == Some(p.id.as_str()));
    let installed = live.is_some();
    let state = live
        .and_then(|s| s["state"].as_str())
        .unwrap_or(if installed { "off" } else { "available" });
    let disabled = live
        .and_then(|s| s["disabled"].as_bool())
        .unwrap_or(!installed);
    let tools = live
        .and_then(|s| s["tools"].as_array())
        .cloned()
        .unwrap_or_default();
    let error = live.and_then(|s| s["error"].as_str()).unwrap_or("");
    let trust = live
        .and_then(|s| s["sandbox"]["trust"].as_str())
        .unwrap_or(p.default_trust.as_str());
    let allow_terminal = live
        .and_then(|s| s["sandbox"]["allowTerminal"].as_bool())
        .unwrap_or(false);
    let keys_of = |field: &str| -> Vec<String> {
        live.and_then(|s| s[field].as_object())
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    };
    let env_keys = keys_of("env");
    let hdr_keys = keys_of("headers");
    let missing_keys: Vec<&str> = p
        .required_env
        .iter()
        .filter(|r| {
            !(p.id == "postgres" && r.key == "POSTGRES_URL")
                && !(if r.is_header { &hdr_keys } else { &env_keys })
                    .iter()
                    .any(|k| k.eq_ignore_ascii_case(&r.key))
        })
        .map(|r| r.key.as_str())
        .collect();

    json!({
        "id": p.id,
        "title": p.title,
        "category": p.category,
        "source": p.source,
        "description": p.description,
        "transport": p.transport,
        "url": p.url,
        "command": p.command,
        "args": p.args,
        "needs": p.needs,
        "required_env": p.required_env,
        "missing_keys": missing_keys,
        "recommended_skills": p.recommended_skills,
        "keywords": p.keywords,
        "default_trust": p.default_trust.as_str(),
        "installed": installed,
        "disabled": disabled,
        "state": state,
        "tool_count": tools.len(),
        "tools": tools,
        "error": error,
        "trust": trust,
        "allow_terminal": allow_terminal,
        "version": p.version,
        "author": p.author,
        "homepage": p.homepage,
        "icon": p.icon,
        "brand": p.brand,
        "community": p.community,
    })
}

/// The plugin catalog (built-in + community) merged with live MCP state, plus
/// one message per community manifest that could not be loaded.
pub fn catalog_json(dir: &Path, mcp_status: &Value) -> (Vec<Value>, Vec<String>) {
    let servers = mcp_status["servers"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let (community, errors) = community(dir);
    let list = PRESETS
        .iter()
        .map(Desc::from)
        .chain(community)
        .map(|d| entry_json(&d, &servers))
        .collect();
    (list, errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_starter_without_overwriting_existing() {
        let dir = std::env::temp_dir().join(format!("ghost-plugins-{}", uuid::Uuid::new_v4()));
        seed_starter_if_missing(&dir);
        let mf = McpFile::load(&dir).unwrap();
        assert!(mf.servers.contains_key("context7"));
        assert!(!mf.servers["context7"].disabled);
        assert!(mf.servers.contains_key("filesystem"));
        assert!(mf.servers["filesystem"].disabled);
        assert!(!mf.servers["filesystem"].sandbox.allow_terminal);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn connect_requires_missing_secret_and_blocks_terminal_by_default() {
        let dir = std::env::temp_dir().join(format!("ghost-plug2-{}", uuid::Uuid::new_v4()));
        let err = connect_preset(&dir, "github", ConnectInput::default()).unwrap_err();
        assert!(err.to_string().contains("GITHUB_PERSONAL_ACCESS_TOKEN"));
        assert!(connect_preset(&dir, "context7", ConnectInput::default()).is_ok());
        let mf = McpFile::load(&dir).unwrap();
        assert_eq!(mf.servers["context7"].sandbox.trust, TrustTier::Sandboxed);
        assert!(!mf.servers["context7"].sandbox.allow_terminal);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
