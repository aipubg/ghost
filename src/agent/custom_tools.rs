//! Tools the user adds, kept outside Ghost's code in %APPDATA%\Ghost\tools.json.
//! Two kinds: a PowerShell command (arguments arrive as environment variables)
//! or an HTTP endpoint (arguments are POSTed as JSON). Built-in tools are part of
//! Ghost itself and never live here.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::provider::ToolSpec;

const MAX_OUTPUT: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Command,
    Http,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Param {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub required: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CustomTool {
    pub name: String,
    pub description: String,
    pub kind: Kind,
    /// PowerShell command line (kind = command). Arguments: $env:GHOST_ARG_<NAME>, all of them as JSON in $env:GHOST_ARGS.
    #[serde(default)]
    pub command: String,
    /// Endpoint (kind = http); receives the arguments as a JSON POST body.
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub params: Vec<Param>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub tools: Vec<CustomTool>,
}

pub fn path(dir: &Path) -> PathBuf {
    dir.join("tools.json")
}

fn valid_ident(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && s.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

impl Store {
    pub fn load(dir: &Path) -> Result<Self> {
        let file = path(dir);
        if !file.exists() {
            return Ok(Store::default());
        }
        let text = std::fs::read_to_string(&file)
            .with_context(|| format!("reading {}", file.display()))?;
        serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .with_context(|| format!("{} is not valid JSON", file.display()))
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        let file = path(dir);
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, &file)?;
        Ok(())
    }

    /// Add or replace a tool after checking it.
    pub fn upsert(&mut self, mut tool: CustomTool) -> Result<()> {
        tool.name = tool.name.trim().to_lowercase();
        tool.description = tool.description.trim().to_owned();
        if !valid_ident(&tool.name) {
            bail!("name must be lowercase letters, digits and _ (starting with a letter)");
        }
        if tool.description.is_empty() {
            bail!("describe when Ghost should use the tool");
        }
        match tool.kind {
            Kind::Command if tool.command.trim().is_empty() => bail!("the command is empty"),
            Kind::Http
                if !(tool.url.starts_with("http://") || tool.url.starts_with("https://")) =>
            {
                bail!("the URL must start with http:// or https://")
            }
            _ => {}
        }
        tool.params.retain(|p| !p.name.trim().is_empty());
        for p in &mut tool.params {
            p.name = p.name.trim().to_lowercase();
            if !valid_ident(&p.name) {
                bail!(
                    "parameter {:?}: use lowercase letters, digits and _",
                    p.name
                );
            }
        }
        match self.tools.iter_mut().find(|t| t.name == tool.name) {
            Some(t) => *t = tool,
            None => self.tools.push(tool),
        }
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.tools.len();
        self.tools.retain(|t| t.name != name);
        self.tools.len() != before
    }

    pub fn set_enabled(&mut self, name: &str, enabled: bool) -> bool {
        match self.tools.iter_mut().find(|t| t.name == name) {
            Some(t) => {
                t.enabled = enabled;
                true
            }
            None => false,
        }
    }
}

/// Specs for the enabled user tools; names a built-in tool already uses are skipped.
pub fn specs(dir: &Path, taken: &dyn Fn(&str) -> bool) -> Vec<ToolSpec> {
    let store = match Store::load(dir) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("custom tools: {e:#}");
            return vec![];
        }
    };
    store.tools.into_iter().filter(|t| t.enabled).filter_map(|t| {
        if taken(&t.name) {
            tracing::warn!("custom tool {} skipped: a built-in tool has that name", t.name);
            return None;
        }
        let props: serde_json::Map<String, Value> = t.params.iter()
            .map(|p| (p.name.clone(), json!({ "type": "string", "description": p.description })))
            .collect();
        let required: Vec<&str> = t.params.iter().filter(|p| p.required).map(|p| p.name.as_str()).collect();
        Some(ToolSpec {
            name: t.name.clone(),
            description: t.description.clone(),
            input_schema: json!({ "type": "object", "properties": props, "required": required }),
        })
    }).collect()
}

fn clip(mut s: String) -> String {
    if s.len() > MAX_OUTPUT {
        let mut cut = MAX_OUTPUT;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push_str("\n… (output cut)");
    }
    s
}

fn arg_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Run a user tool. `None` when `name` is not one of them.
pub async fn dispatch(dir: &Path, name: &str, input: &Value) -> Option<Result<String>> {
    let tool = Store::load(dir)
        .ok()?
        .tools
        .into_iter()
        .find(|t| t.name == name && t.enabled)?;
    Some(run(&tool, input).await)
}

pub async fn run(tool: &CustomTool, input: &Value) -> Result<String> {
    match tool.kind {
        Kind::Command => {
            let mut cmd = tokio::process::Command::new("powershell");
            cmd.args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                &tool.command,
            ])
            .env("GHOST_ARGS", input.to_string())
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
            if let Some(obj) = input.as_object() {
                for (k, v) in obj {
                    if valid_ident(k) {
                        cmd.env(format!("GHOST_ARG_{}", k.to_uppercase()), arg_text(v));
                    }
                }
            }
            #[cfg(windows)]
            {
                cmd.creation_flags(0x0800_0000);
            } // CREATE_NO_WINDOW
            let out = tokio::time::timeout(Duration::from_secs(120), cmd.output())
                .await
                .context("the command ran longer than 2 minutes")?
                .context("could not start PowerShell")?;
            let mut text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            if !err.is_empty() {
                text.push_str(if text.is_empty() { "" } else { "\n" });
                text.push_str(&err);
            }
            if !out.status.success() {
                bail!(
                    "{} (exit code {})",
                    clip(text),
                    out.status.code().unwrap_or(-1)
                );
            }
            Ok(clip(if text.is_empty() {
                "Done (no output).".into()
            } else {
                text
            }))
        }
        Kind::Http => {
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(60))
                .build()?;
            let resp = client
                .post(&tool.url)
                .json(input)
                .send()
                .await
                .context("request failed")?;
            let status = resp.status();
            let body = resp
                .text()
                .await
                .context("reading HTTP response body failed")?;
            if !status.is_success() {
                bail!("HTTP {status}: {}", clip(body));
            }
            Ok(clip(if body.trim().is_empty() {
                format!("HTTP {status}")
            } else {
                body
            }))
        }
    }
}

/// The list for the Tools page.
pub fn status_json(dir: &Path) -> Value {
    match Store::load(dir) {
        Ok(s) => json!({ "tools": s.tools, "error": null }),
        Err(e) => json!({ "tools": [], "error": format!("{e:#}") }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd_tool(name: &str, command: &str) -> CustomTool {
        CustomTool {
            name: name.into(),
            description: "test".into(),
            kind: Kind::Command,
            command: command.into(),
            url: String::new(),
            params: vec![Param {
                name: "who".into(),
                description: "name".into(),
                required: true,
            }],
            enabled: true,
        }
    }

    #[test]
    fn store_validates_saves_and_removes() {
        let dir = std::env::temp_dir().join(format!("ghost-tools-{}", uuid::Uuid::new_v4()));
        let mut s = Store::load(&dir).unwrap();
        assert!(s.upsert(cmd_tool("Bad Name", "x")).is_err());
        assert!(s.upsert(cmd_tool("ok_name", " ")).is_err());
        let mut http = cmd_tool("hook", "");
        http.kind = Kind::Http;
        http.url = "ftp://x".into();
        assert!(s.upsert(http.clone()).is_err());
        http.url = "http://127.0.0.1:9/x".into();
        s.upsert(http).unwrap();
        s.upsert(cmd_tool("greet", "Write-Output \"hi $env:GHOST_ARG_WHO\""))
            .unwrap();
        s.save(&dir).unwrap();

        let got = specs(&dir, &|n| n == "hook");
        assert_eq!(got.len(), 1, "a name taken by a built-in is skipped");
        assert_eq!(got[0].name, "greet");
        assert_eq!(got[0].input_schema["required"][0], "who");

        let mut s = Store::load(&dir).unwrap();
        assert!(s.set_enabled("greet", false));
        assert!(s.remove("hook"));
        assert!(!s.remove("hook"));
        s.save(&dir).unwrap();
        assert!(specs(&dir, &|_| false).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn command_tool_gets_arguments() {
        let out = run(
            &cmd_tool("greet", "Write-Output \"hi $env:GHOST_ARG_WHO\""),
            &json!({ "who": "Ghost" }),
        )
        .await
        .unwrap();
        assert_eq!(out.trim(), "hi Ghost");
        assert!(run(&cmd_tool("fail", "exit 3"), &json!({})).await.is_err());
    }
}
