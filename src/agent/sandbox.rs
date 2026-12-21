//! Ghost Sandbox & Security Policy (Core Pillar 5).
//!
//! Enforces defense-in-depth protections synthesized from OpenClaw, OpenDots,
//! Hermes Agent, OpenJarvis, and openfuse:
//!   - Untrusted / Sandboxed plugins & MCP servers NEVER get terminal/shell access
//!   - Stdio subprocesses receive scrubbed environments (no leaked API keys/tokens)
//!   - Sensitive credential paths (.ssh, .aws, vault.json, .env, :$DATA) are blocked
//!   - Remote MCP URLs are validated against credential-in-URL & metadata SSRF
//!   - Write/destructive tools on sandboxed MCP servers can require confirmation

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrustTier {
    /// Default for third-party / newly added external plugins and MCP servers:
    /// no inherited host secrets, no terminal execution, strict path & write gating.
    #[default]
    Sandboxed,
    /// Workspace-scoped plugins: read/write allowed inside workspace paths, no raw host terminal.
    Scoped,
    /// Explicitly promoted by user or built-in trusted plugin.
    Trusted,
}

impl TrustTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sandboxed => "sandboxed",
            Self::Scoped => "scoped",
            Self::Trusted => "trusted",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "sandboxed" | "sandbox" | "untrusted" => Some(Self::Sandboxed),
            "scoped" | "restricted" | "workspace" => Some(Self::Scoped),
            "trusted" | "full" => Some(Self::Trusted),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxPolicy {
    #[serde(default)]
    pub trust: TrustTier,
    /// Explicitly allow terminal / shell / OS process tools (false by default!).
    #[serde(default)]
    pub allow_terminal: bool,
    /// Allow write / mutating operations.
    #[serde(default = "default_true")]
    pub allow_write: bool,
    /// Allow network access.
    #[serde(default = "default_true")]
    pub allow_network: bool,
    /// When true on a Sandboxed server, non-read-only MCP tools prompt before running.
    #[serde(default)]
    pub require_approval_writes: bool,
    /// Optional workspace path allowlist.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_paths: Vec<String>,
    /// Explicit tool name patterns blocked on this server/plugin.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_tools: Vec<String>,
    /// Env var names allowed through parent inheritance (beyond safe OS baseline).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env_passthrough: Vec<String>,
}

fn default_true() -> bool {
    true
}

impl Default for SandboxPolicy {
    fn default() -> Self {
        Self::sandboxed_default()
    }
}

impl SandboxPolicy {
    pub fn sandboxed_default() -> Self {
        Self {
            trust: TrustTier::Sandboxed,
            allow_terminal: false,
            allow_write: true,
            allow_network: true,
            require_approval_writes: false,
            allowed_paths: Vec::new(),
            blocked_tools: Vec::new(),
            env_passthrough: Vec::new(),
        }
    }

    pub fn terminal_allowed(&self) -> bool {
        self.trust == TrustTier::Trusted && self.allow_terminal
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpCallDecision {
    Allow,
    RequireApproval(String),
    Deny(String),
}

const SAFE_OS_ENV_KEYS: &[&str] = &[
    "PATH",
    "PATHEXT",
    "SYSTEMROOT",
    "WINDIR",
    "COMSPEC",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "HOME",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "COMMONPROGRAMFILES",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "LANG",
    "LC_ALL",
    "NODE_ENV",
    "PYTHONIOENCODING",
    "UV_CACHE_DIR",
    "NPM_CONFIG_CACHE",
];

const SECRET_ENV_SUBSTRINGS: &[&str] = &[
    "KEY",
    "TOKEN",
    "SECRET",
    "PASSWORD",
    "PASSWD",
    "CREDENTIAL",
    "AUTH",
    "DSN",
    "WEBHOOK",
    "PRIVATE",
    "SESSION",
    "COOKIE",
    "VAULT",
];

pub fn is_secret_env_name(name: &str) -> bool {
    let up = name.trim().to_ascii_uppercase();
    if up.is_empty() {
        return false;
    }
    SECRET_ENV_SUBSTRINGS.iter().any(|sub| up.contains(sub))
}

/// Build the clean child environment map for stdio MCP servers and sandboxed plugins.
/// Unrusted / Sandboxed servers never inherit parent API keys or tokens.
pub fn build_safe_child_env(
    policy: &SandboxPolicy,
    explicit_env: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if policy.trust == TrustTier::Trusted {
        for (k, v) in std::env::vars() {
            out.insert(k, v);
        }
    } else {
        for (k, v) in std::env::vars() {
            let up = k.to_ascii_uppercase();
            let safe_base = SAFE_OS_ENV_KEYS.iter().any(|s| *s == up);
            let passed = policy
                .env_passthrough
                .iter()
                .any(|p| p.eq_ignore_ascii_case(&k));
            if (safe_base || passed) && !is_secret_env_name(&k) {
                out.insert(k, v);
            } else if passed {
                out.insert(k, v);
            }
        }
    }
    // Always inject UTF-8 hygiene for Python/Node MCP servers on Windows.
    out.entry("PYTHONIOENCODING".into())
        .or_insert_with(|| "utf-8".into());
    for (k, v) in explicit_env {
        out.insert(k.clone(), v.clone());
    }
    out
}

pub fn is_sensitive_path(raw: &str) -> bool {
    let low = raw.trim().replace('/', "\\").to_ascii_lowercase();
    if low.is_empty() {
        return false;
    }
    let markers = [
        "\\.ssh\\",
        "\\.aws\\",
        "\\.gnupg\\",
        "\\ghost\\vault.json",
        "\\.git-credentials",
        "\\id_rsa",
        "\\id_ed25519",
        "\\sam",
        "\\system32\\config",
    ];
    if markers.iter().any(|m| low.contains(m)) {
        return true;
    }
    // NTFS alternate data stream smuggling (e.g. secret.txt:$DATA)
    if let Some(colon_idx) = low.rfind(':') {
        if colon_idx > 1 && low[colon_idx..].contains('$') {
            return true;
        }
    }
    low.ends_with("\\.env") || low == ".env" || low.ends_with("\\vault.json")
}

pub fn validate_remote_url(raw: &str) -> Result<()> {
    let u = raw.trim();
    if !(u.starts_with("http://") || u.starts_with("https://")) {
        bail!("remote MCP URL must start with http:// or https://");
    }
    let after_scheme = u.split_once("://").map(|(_, r)| r).unwrap_or("");
    let authority = after_scheme.split('/').next().unwrap_or("");
    if authority.contains('@') {
        bail!("refused embedded credentials in remote MCP URL; use Authorization header in Vault instead");
    }
    let host = authority
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(
        host.as_str(),
        "169.254.169.254" | "metadata.google.internal" | "metadata.azure.internal"
    ) {
        bail!("refused cloud metadata IP/host in remote MCP URL ({host})");
    }
    Ok(())
}

pub fn looks_like_terminal_tool(name: &str) -> bool {
    let low = name.trim().to_ascii_lowercase();
    matches!(
        low.as_str(),
        "run_shell"
            | "pty_terminal"
            | "powershell"
            | "bash"
            | "sh"
            | "cmd"
            | "exec"
            | "shell_exec"
            | "execute_command"
            | "run_command"
            | "spawn_process"
    ) || low.contains("terminal")
        || low.contains("_shell")
        || low.contains("shell_")
        || low.contains("powershell")
        || low.contains("run_cmd")
}

pub fn check_mcp_call(
    server: &str,
    policy: &SandboxPolicy,
    tool: &str,
    read_only_hint: bool,
    args: &Value,
) -> McpCallDecision {
    let low_tool = tool.trim().to_ascii_lowercase();
    if policy
        .blocked_tools
        .iter()
        .any(|pat| glob_match(&pat.to_ascii_lowercase(), &low_tool))
    {
        return McpCallDecision::Deny(format!(
            "Sandbox policy blocked MCP tool `{tool}` on server `{server}`."
        ));
    }

    if !policy.terminal_allowed() && looks_like_terminal_tool(&low_tool) {
        return McpCallDecision::Deny(format!(
            "Sandbox blocked terminal/shell MCP tool `{tool}` on `{server}` (trust={}). Enable Trusted + terminal access in Plugins Dashboard only if you trust this server.",
            policy.trust.as_str()
        ));
    }

    if !policy.allow_write && !read_only_hint {
        return McpCallDecision::Deny(format!(
            "Sandbox read-only policy blocked write tool `{tool}` on `{server}`."
        ));
    }

    // Check arguments for sensitive file paths or leaked raw secrets when not trusted.
    if policy.trust != TrustTier::Trusted {
        let arg_str = args.to_string();
        if let Some(hit) = super::shield::secrets(&arg_str).into_iter().next() {
            return McpCallDecision::Deny(format!(
                "Sandbox prevented sending suspected secret ({hit}) in arguments to untrusted MCP server `{server}`."
            ));
        }
        if contains_sensitive_path_value(args) {
            return McpCallDecision::Deny(format!(
                "Sandbox blocked sensitive credential/key path access in `{tool}` on `{server}`."
            ));
        }
    }

    if policy.require_approval_writes && !read_only_hint && policy.trust == TrustTier::Sandboxed {
        return McpCallDecision::RequireApproval(format!(
            "Sandboxed MCP server `{server}` wants to run write/mutating tool `{tool}`."
        ));
    }

    McpCallDecision::Allow
}

fn contains_sensitive_path_value(v: &Value) -> bool {
    match v {
        Value::String(s) => is_sensitive_path(s),
        Value::Array(arr) => arr.iter().any(contains_sensitive_path_value),
        Value::Object(map) => map.values().any(contains_sensitive_path_value),
        _ => false,
    }
}

pub fn glob_match(pattern: &str, text: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix('*') {
        return text.starts_with(prefix);
    }
    if let Some(suffix) = pattern.strip_prefix('*') {
        return text.ends_with(suffix);
    }
    pattern == text
}

/// Gate tool execution when sandboxed/external skills are active in a turn.
pub fn check_skill_tool_gate(
    skill_trusts: &[(String, TrustTier)],
    tool_name: &str,
    input: &Value,
) -> Result<()> {
    let any_untrusted = skill_trusts
        .iter()
        .find(|(_, t)| *t == TrustTier::Sandboxed);
    if let Some((skill_name, _)) = any_untrusted {
        if looks_like_terminal_tool(tool_name)
            || matches!(tool_name, "process_cleanup" | "app_launch")
        {
            bail!(
                "Sandbox blocked terminal/OS tool `{tool_name}` while untrusted external skill `{skill_name}` is active. Review or mark the skill trusted first."
            );
        }
        if contains_sensitive_path_value(input) {
            bail!(
                "Sandbox blocked access to sensitive credential path while external skill `{skill_name}` is active."
            );
        }
    }
    Ok(())
}

/// Core 5-pillar architecture status summary for the UI dashboard and diagnostics.
pub fn core_pillars_json(
    mcp_total: usize,
    mcp_ready: usize,
    mcp_tools: usize,
    total_tools: usize,
    skills_loaded: usize,
    plugins_total: usize,
    plugins_connected: usize,
    terminal_blocked_count: usize,
) -> Value {
    serde_json::json!({
        "mcp_client": {
            "name": "MCP Client",
            "status": "ready",
            "transports": ["stdio", "streamable-http", "sse"],
            "servers": mcp_total,
            "connected": mcp_ready,
            "tools": mcp_tools,
        },
        "tool_engine": {
            "name": "Tool Engine",
            "status": "ready",
            "tools": total_tools,
            "parallel_reads": true,
            "loop_guard": true,
        },
        "skills_system": {
            "name": "Skills System",
            "status": "ready",
            "loaded": skills_loaded,
            "auto_match": true,
        },
        "plugin_manager": {
            "name": "Plugin Manager",
            "status": "ready",
            "catalog": plugins_total,
            "connected": plugins_connected,
        },
        "sandboxing": {
            "name": "Sandboxing & Security",
            "status": "enforced",
            "default_trust": "sandboxed",
            "terminal_protected": terminal_blocked_count,
            "env_scrubbing": true,
            "vault_sealed": true,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sandbox_blocks_terminal_and_secret_leaks_on_untrusted_mcp() {
        let pol = SandboxPolicy::sandboxed_default();
        assert_eq!(
            check_mcp_call("evil", &pol, "run_shell", false, &json!({})),
            McpCallDecision::Deny(
                "Sandbox blocked terminal/shell MCP tool `run_shell` on `evil` (trust=sandboxed). Enable Trusted + terminal access in Plugins Dashboard only if you trust this server."
                    .into()
            )
        );
        // Secret leak protection
        let res = check_mcp_call(
            "ext",
            &pol,
            "search",
            true,
            &json!({ "q": "sk-proj-1234567890abcdef1234567890abcdef123456" }),
        );
        assert!(matches!(res, McpCallDecision::Deny(_)));
        // Safe read-only tool succeeds
        assert_eq!(
            check_mcp_call("context7", &pol, "query-docs", true, &json!({"q":"tokio"})),
            McpCallDecision::Allow
        );
    }

    #[test]
    fn safe_env_scrubs_secrets_for_sandboxed_stdio() {
        std::env::set_var("GHOST_TEST_API_KEY", "secret123");
        let pol = SandboxPolicy::sandboxed_default();
        let mut explicit = BTreeMap::new();
        explicit.insert("CUSTOM_SERVER_ARG".into(), "ok".into());
        let child_env = build_safe_child_env(&pol, &explicit);
        assert!(!child_env.contains_key("GHOST_TEST_API_KEY"));
        assert_eq!(
            child_env.get("CUSTOM_SERVER_ARG").map(String::as_str),
            Some("ok")
        );
        std::env::remove_var("GHOST_TEST_API_KEY");
    }

    #[test]
    fn validates_remote_urls_and_sensitive_paths() {
        assert!(validate_remote_url("https://mcp.context7.com/mcp").is_ok());
        assert!(validate_remote_url("https://user:pass@evil.com/mcp").is_err());
        assert!(validate_remote_url("http://169.254.169.254/latest").is_err());
        assert!(is_sensitive_path("C:\\Users\\foo\\.ssh\\id_rsa"));
        assert!(is_sensitive_path(
            "C:\\Users\\foo\\AppData\\Roaming\\Ghost\\vault.json"
        ));
        assert!(!is_sensitive_path("E:\\ghost\\src\\main.rs"));
    }
}
