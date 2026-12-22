//! Auto-detect, inspect, and install GitHub repositories (Skills, MCP servers, CLI tools, or hybrids)
//! dropped into Ghost Voice or Chat, including full autonomous GitHub-to-Skill setup.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::Serialize;

use super::{custom_tools, mcp, skills, skillver, vault};

#[derive(Debug, Clone, Serialize)]
pub struct McpCandidate {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub required_env: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CliCandidate {
    pub name: String,
    pub description: String,
    pub runtime: String, // "python" | "node" | "rust" | "script"
    pub entry: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RepoInspection {
    pub kind: String, // "skill" | "mcp" | "cli_tool" | "hybrid" | "unknown"
    pub repo_name: String,
    pub description: String,
    pub has_readme: bool,
    pub readme_excerpt: String,
    pub dep_manifests: Vec<String>,
    pub key_files: Vec<String>,
    pub skill_dirs: Vec<PathBuf>,
    pub mcp: Option<McpCandidate>,
    pub cli: Option<CliCandidate>,
    pub questions_needed: Vec<String>,
    pub summary: String,
}

pub fn normalize_github_repo_url(raw: &str) -> Result<(String, String)> {
    let trimmed = raw
        .trim()
        .trim_matches(|c| c == '<' || c == '>' || c == '"' || c == '\'');
    let p = Path::new(trimmed);
    if p.exists() && p.is_dir() {
        let slug = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("extension")
            .to_owned();
        return Ok((p.display().to_string(), sanitize_slug(&slug)));
    }

    let cleaned_host = trimmed
        .trim_end_matches('/')
        .strip_prefix("https://github.com/")
        .or_else(|| trimmed.trim_end_matches('/').strip_prefix("http://github.com/"))
        .or_else(|| trimmed.trim_end_matches('/').strip_prefix("github.com/"))
        .or_else(|| {
            // Support concise `owner/repo` shorthand if it looks like a valid GitHub slug pair.
            if !trimmed.contains(':') && !trimmed.contains('\\') && trimmed.matches('/').count() == 1 {
                Some(trimmed.trim_end_matches('/'))
            } else {
                None
            }
        })
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Expected a https://github.com/owner/repo URL, owner/repo, or local directory path, got: {trimmed}"
            )
        })?;

    let mut segs = cleaned_host.split('/').filter(|s| !s.is_empty());
    let owner = segs.next().context("Missing GitHub owner in URL")?;
    let repo_raw = segs.next().context("Missing GitHub repo name in URL")?;
    let repo = repo_raw.strip_suffix(".git").unwrap_or(repo_raw);
    if owner.contains("..") || repo.contains("..") || owner.contains(' ') || repo.contains(' ') {
        bail!("Invalid GitHub repository URL");
    }
    Ok((
        format!("https://github.com/{owner}/{repo}.git"),
        sanitize_slug(repo),
    ))
}

fn sanitize_slug(raw: &str) -> String {
    let mut s: String = raw
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    while s.contains("--") {
        s = s.replace("--", "-");
    }
    s = s.trim_matches('_').trim_matches('-').to_owned();
    if s.is_empty() {
        "extension".into()
    } else {
        s.chars().take(48).collect()
    }
}

fn sanitize_tool_ident(raw: &str) -> String {
    let mut s: String = raw
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                c
            } else {
                '_'
            }
        })
        .collect();
    while s.contains("__") {
        s = s.replace("__", "_");
    }
    s = s.trim_matches('_').to_owned();
    if !s.chars().next().is_some_and(|c| c.is_ascii_lowercase()) {
        s = format!("gh_{s}");
    }
    s.chars().take(40).collect()
}

fn collect_skill_dirs(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if root.join("SKILL.md").is_file() {
        out.push(root.to_path_buf());
    }
    for sub in [
        "skills",
        ".agents/skills",
        "codex-skill",
        "cli-anything-plugin",
    ] {
        let base = root.join(sub);
        if base.join("SKILL.md").is_file() && !out.contains(&base) {
            out.push(base.clone());
        }
        if let Ok(entries) = std::fs::read_dir(&base) {
            for e in entries.flatten().take(40) {
                let p = e.path();
                if p.is_dir() && p.join("SKILL.md").is_file() && !out.contains(&p) {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// The words of a README line: no pictures, badges, HTML or marks, and links by their name.
fn plain_line(line: &str) -> String {
    let drop = |text: &str, what: &str, with: &str| {
        regex::Regex::new(what)
            .map(|r| r.replace_all(text, with).into_owned())
            .unwrap_or_else(|_| text.to_owned())
    };
    let t = drop(line, r"!\[[^\]]*\]\([^)]*\)", "");
    let t = drop(&t, r"\[([^\]]*)\]\([^)]*\)", "$1");
    let t = drop(&t, r"<!--.*?(-->|$)|</?[A-Za-z][^>]*(>|$)", "");
    t.replace(['`', '*', '[', ']'], "")
        .trim_start_matches(['>', ' '])
        .trim()
        .to_owned()
}

/// A folder as a skill names it: through %APPDATA% when it is in there, so the text holds for
/// any user name and PC. PowerShell and Ghost's file tools both read that form.
fn folder_for_text(p: &Path) -> String {
    dirs::config_dir()
        .and_then(|base| {
            p.strip_prefix(base)
                .ok()
                .map(|rest| format!(r"$env:APPDATA\{}", rest.display()))
        })
        .unwrap_or_else(|| p.display().to_string())
}

fn read_readme_summary(root: &Path) -> (bool, String, String) {
    let candidates = [
        "README.md",
        "readme.md",
        "README.MD",
        "README.rst",
        "README.txt",
    ];
    for name in candidates {
        let p = root.join(name);
        if let Ok(txt) = std::fs::read_to_string(&p) {
            let mut clean_lines = Vec::new();
            let mut first_prose = String::new();
            let mut in_code = false;
            for line in txt.lines().take(120) {
                let t = line.trim();
                if t.starts_with("```") {
                    in_code = !in_code;
                }
                let said = plain_line(t);
                if said.is_empty() && !in_code && !t.starts_with("```") {
                    continue;
                }
                clean_lines.push(t.to_owned());
                if !in_code
                    && first_prose.is_empty()
                    && !t.starts_with('#')
                    && !t.starts_with('|')
                    && said.len() >= 18
                {
                    first_prose = said;
                }
                if clean_lines.join("\n").len() >= 1000 {
                    break;
                }
            }
            let excerpt: String = clean_lines.join("\n").chars().take(1000).collect();
            let short_desc: String = first_prose.chars().take(260).collect();
            return (true, excerpt, short_desc);
        }
    }
    (false, String::new(), String::new())
}

fn collect_key_files(root: &Path) -> (Vec<String>, Vec<String>) {
    let mut manifests = Vec::new();
    for m in [
        "SKILL.md",
        "mcp.json",
        ".mcp.json",
        "requirements.txt",
        "pyproject.toml",
        "setup.py",
        "package.json",
        "Cargo.toml",
        "Makefile",
    ] {
        if root.join(m).is_file() {
            manifests.push(m.to_owned());
        }
    }

    let mut key_files = Vec::new();
    if let Ok(entries) = std::fs::read_dir(root) {
        for e in entries.flatten().take(40) {
            let nm = e.file_name().to_string_lossy().into_owned();
            if nm.starts_with('.') && nm != ".agents" && nm != ".mcp.json" {
                continue;
            }
            if matches!(
                nm.as_str(),
                "node_modules" | "target" | "__pycache__" | ".venv" | "venv"
            ) {
                continue;
            }
            let p = e.path();
            if p.is_dir() {
                key_files.push(format!("{nm}/"));
                if matches!(nm.as_str(), "scripts" | "bin" | "src" | "tools") {
                    if let Ok(sub) = std::fs::read_dir(&p) {
                        for se in sub.flatten().take(8) {
                            let snm = se.file_name().to_string_lossy().into_owned();
                            if !snm.starts_with('.') {
                                key_files.push(format!("{nm}/{snm}"));
                            }
                        }
                    }
                }
            } else {
                key_files.push(nm);
            }
            if key_files.len() >= 24 {
                break;
            }
        }
    }
    key_files.sort();
    (manifests, key_files)
}

fn detect_required_env_vars(root: &Path) -> Vec<String> {
    let mut vars = Vec::new();
    for fname in [".env.example", ".env.sample", "README.md"] {
        let p = root.join(fname);
        if let Ok(txt) = std::fs::read_to_string(&p) {
            for line in txt.lines().take(250) {
                for tok in line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
                    if tok.len() >= 6
                        && tok.len() <= 48
                        && tok
                            .bytes()
                            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                        && (tok.ends_with("_API_KEY")
                            || tok.ends_with("_TOKEN")
                            || tok.ends_with("_SECRET"))
                        && !vars.iter().any(|x| x == tok)
                    {
                        vars.push(tok.to_owned());
                    }
                }
            }
        }
    }
    vars.truncate(6);
    vars
}

/// Inspect a checked-out directory to classify whether it is a Skill, MCP Server, CLI Tool, or Hybrid.
pub fn inspect_repo_dir(dir: &Path, fallback_name: &str) -> RepoInspection {
    let repo_name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_name)
        .to_owned();
    let skill_dirs = collect_skill_dirs(dir);
    let required_env = detect_required_env_vars(dir);
    let (has_readme, readme_excerpt, readme_desc) = read_readme_summary(dir);
    let (dep_manifests, key_files) = collect_key_files(dir);

    let mut mcp_cand: Option<McpCandidate> = None;
    let mut cli_cand: Option<CliCandidate> = None;
    let mut pkg_desc = String::new();

    // 1. Check explicit mcp.json / .mcp.json
    for mf in ["mcp.json", ".mcp.json"] {
        let mp = dir.join(mf);
        if let Ok(txt) = std::fs::read_to_string(&mp) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
                if let Some(obj) = v.get("mcpServers").and_then(|x| x.as_object()) {
                    if let Some((srv_name, srv_val)) = obj.iter().next() {
                        let cmd = srv_val["command"].as_str().unwrap_or("npx").to_owned();
                        let args: Vec<String> = srv_val["args"]
                            .as_array()
                            .map(|a| {
                                a.iter()
                                    .filter_map(|x| x.as_str().map(str::to_owned))
                                    .collect()
                            })
                            .unwrap_or_default();
                        mcp_cand = Some(McpCandidate {
                            name: sanitize_slug(srv_name),
                            command: cmd,
                            args,
                            required_env: required_env.clone(),
                        });
                        break;
                    }
                }
            }
        }
    }

    // 2. Check package.json (Node MCP server or CLI tool)
    let pkg_path = dir.join("package.json");
    if let Ok(txt) = std::fs::read_to_string(&pkg_path) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
            let pkg_name = v["name"].as_str().unwrap_or(&repo_name);
            let deps = v["dependencies"].to_string();
            let desc = v["description"].as_str().unwrap_or("").to_owned();
            if !desc.trim().is_empty() {
                pkg_desc = desc.trim().to_owned();
            }
            let is_mcp = deps.contains("@modelcontextprotocol/sdk")
                || pkg_name.contains("mcp")
                || desc.to_ascii_lowercase().contains("mcp server");
            if is_mcp && mcp_cand.is_none() {
                let main_js = v["main"].as_str().unwrap_or("index.js");
                mcp_cand = Some(McpCandidate {
                    name: sanitize_slug(pkg_name),
                    command: "node".into(),
                    args: vec![dir.join(main_js).display().to_string()],
                    required_env: required_env.clone(),
                });
            }
            if !is_mcp
                && (v.get("bin").is_some()
                    || v.get("scripts").and_then(|s| s.get("start")).is_some())
            {
                let entry = v["bin"]
                    .as_str()
                    .or_else(|| {
                        v["bin"]
                            .as_object()
                            .and_then(|o| o.values().next()?.as_str())
                    })
                    .or_else(|| v["main"].as_str())
                    .unwrap_or("index.js");
                cli_cand = Some(CliCandidate {
                    name: sanitize_tool_ident(pkg_name),
                    description: if desc.is_empty() {
                        format!("CLI tool from {repo_name}")
                    } else {
                        desc
                    },
                    runtime: "node".into(),
                    entry: dir.join(entry).display().to_string(),
                });
            }
        }
    }

    // 3. Check Python (pyproject.toml / setup.py / requirements.txt)
    if mcp_cand.is_none() || cli_cand.is_none() {
        for pyf in ["pyproject.toml", "setup.py", "requirements.txt"] {
            let pp = dir.join(pyf);
            if let Ok(txt) = std::fs::read_to_string(&pp) {
                let low = txt.to_ascii_lowercase();
                if (low.contains("fastmcp")
                    || low.contains("modelcontextprotocol")
                    || low.contains("\"mcp\""))
                    && mcp_cand.is_none()
                {
                    mcp_cand = Some(McpCandidate {
                        name: sanitize_slug(&repo_name),
                        command: "python".into(),
                        args: vec!["-m".into(), sanitize_tool_ident(&repo_name)],
                        required_env: required_env.clone(),
                    });
                } else if (low.contains("[project.scripts]") || low.contains("console_scripts"))
                    && cli_cand.is_none()
                {
                    cli_cand = Some(CliCandidate {
                        name: sanitize_tool_ident(&repo_name),
                        description: format!("Python CLI tool from {repo_name}"),
                        runtime: "python".into(),
                        entry: dir.display().to_string(),
                    });
                }
            }
        }
    }

    // 4. Check Cargo.toml (Rust binary / workspace)
    let cargo_toml = dir.join("Cargo.toml");
    let src_cargo = dir.join("src").join("Cargo.toml");
    if cli_cand.is_none() && (cargo_toml.is_file() || src_cargo.is_file()) {
        let ct_path = if src_cargo.is_file() {
            &src_cargo
        } else {
            &cargo_toml
        };
        if let Ok(txt) = std::fs::read_to_string(ct_path) {
            if txt.contains("[[bin]]") || dir.join("src").join("main.rs").is_file() {
                cli_cand = Some(CliCandidate {
                    name: sanitize_tool_ident(&repo_name),
                    description: format!("Native Rust CLI from {repo_name}"),
                    runtime: "rust".into(),
                    entry: ct_path.display().to_string(),
                });
            }
        }
    }

    let has_skills = !skill_dirs.is_empty();
    let has_mcp = mcp_cand.is_some();
    let has_cli = cli_cand.is_some();
    let kind = match (has_skills, has_mcp, has_cli) {
        (true, false, false) => "skill",
        (false, true, false) => "mcp",
        (false, false, true) => "cli_tool",
        (s, m, c) if (s as u8 + m as u8 + c as u8) >= 2 => "hybrid",
        _ => "unknown",
    }
    .to_owned();

    let description = if !pkg_desc.is_empty() {
        pkg_desc
    } else if !readme_desc.is_empty() {
        readme_desc
    } else if let Some(cli) = &cli_cand {
        cli.description.clone()
    } else {
        format!("Repository skill and workflow from {repo_name}")
    };

    let mut questions = Vec::new();
    if let Some(m) = &mcp_cand {
        if !m.required_env.is_empty() {
            questions.push(format!(
                "MCP server `{}` may require environment credentials ({}). Should I enable it now or wait for those keys?",
                m.name,
                m.required_env.join(", ")
            ));
        }
    }
    if kind == "unknown" && !has_readme && key_files.is_empty() {
        questions.push(format!(
            "Repository `{repo_name}` appears empty or lacks SKILL.md, README.md, and manifest files."
        ));
    }

    let summary = format!(
        "Detected kind={kind} for `{repo_name}` (skills={}, mcp={}, cli={}, manifests={})",
        skill_dirs.len(),
        mcp_cand.as_ref().map(|m| m.name.as_str()).unwrap_or("none"),
        cli_cand.as_ref().map(|c| c.name.as_str()).unwrap_or("none"),
        dep_manifests.join(",")
    );

    RepoInspection {
        kind,
        repo_name,
        description,
        has_readme,
        readme_excerpt,
        dep_manifests,
        key_files,
        skill_dirs,
        mcp: mcp_cand,
        cli: cli_cand,
        questions_needed: questions,
        summary,
    }
}

fn should_skip_copy(name: &std::ffi::OsStr) -> bool {
    matches!(
        name.to_str(),
        Some(".git" | "node_modules" | "target" | "__pycache__" | ".venv" | "venv" | ".mypy_cache")
    )
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)?.flatten() {
        if should_skip_copy(&entry.file_name()) {
            continue;
        }
        let sp = entry.path();
        let dp = dst.join(entry.file_name());
        if sp.is_dir() {
            copy_dir_recursive(&sp, &dp)?;
        } else {
            let _ = std::fs::copy(&sp, &dp)?;
        }
    }
    Ok(())
}

fn install_dependencies(checkout_dir: &Path, py: &str) -> (Vec<String>, Vec<String>) {
    let mut installed = Vec::new();
    let mut errors = Vec::new();

    let req = checkout_dir.join("requirements.txt");
    if req.is_file() {
        match super::tools::hidden_command(py)
            .args([
                "-m",
                "pip",
                "install",
                "--disable-pip-version-check",
                "-q",
                "-r",
                &req.display().to_string(),
            ])
            .output()
        {
            Ok(out) if out.status.success() => installed.push("pip:requirements.txt".into()),
            Ok(out) => errors.push(format!(
                "pip requirements.txt failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )),
            Err(e) => errors.push(format!("pip requirements.txt error: {e}")),
        }
    }

    if checkout_dir.join("pyproject.toml").is_file() || checkout_dir.join("setup.py").is_file() {
        let out = super::tools::hidden_command(py)
            .args([
                "-m",
                "pip",
                "install",
                "--disable-pip-version-check",
                "-q",
                "-e",
                &checkout_dir.display().to_string(),
            ])
            .output();
        match out {
            Ok(o) if o.status.success() => installed.push("pip:editable".into()),
            _ => {
                // Retry without build isolation for offline/locked build backends.
                match super::tools::hidden_command(py)
                    .args([
                        "-m",
                        "pip",
                        "install",
                        "--disable-pip-version-check",
                        "--no-deps",
                        "--no-build-isolation",
                        "-q",
                        "-e",
                        &checkout_dir.display().to_string(),
                    ])
                    .output()
                {
                    Ok(o2) if o2.status.success() => {
                        installed.push("pip:editable-no-isolation".into())
                    }
                    Ok(o2) => errors.push(format!(
                        "pip editable install failed: {}",
                        String::from_utf8_lossy(&o2.stderr).trim()
                    )),
                    Err(e) => errors.push(format!("pip editable install error: {e}")),
                }
            }
        }
    }

    if checkout_dir.join("package.json").is_file() && !checkout_dir.join("node_modules").exists() {
        match super::tools::hidden_command("npm")
            .args(["install", "--prefix", &checkout_dir.display().to_string()])
            .output()
        {
            Ok(out) if out.status.success() => installed.push("npm:package.json".into()),
            Ok(out) => errors.push(format!(
                "npm install failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )),
            Err(e) => errors.push(format!("npm install error: {e}")),
        }
    }

    (installed, errors)
}

/// The Python a repository's tools run with. A Python project gets an environment of its own
/// in `<checkout>\.venv`, so what it installs never lands in Ghost's own Python, the one the
/// live voice runs on: installed there, one tool (ScoutSuite) brought 1.2 GB of cloud
/// libraries and an older protobuf that broke the voice.
fn project_python(checkout_dir: &Path, base_py: &str) -> (String, Option<String>) {
    let is_python = ["requirements.txt", "pyproject.toml", "setup.py"]
        .iter()
        .any(|f| checkout_dir.join(f).is_file());
    if !is_python {
        return (base_py.to_owned(), None);
    }
    let venv = checkout_dir.join(".venv");
    let venv_py = venv.join("Scripts").join("python.exe");
    if venv_py.is_file() {
        return (venv_py.display().to_string(), None);
    }
    let not_made = |why: String| {
        format!("Could not make its own Python environment ({why}), so its Python packages were not installed; Ghost's own Python was left alone.")
    };
    match super::tools::hidden_command(base_py)
        .args(["-m", "venv", &venv.display().to_string()])
        .output()
    {
        Ok(o) if o.status.success() && venv_py.is_file() => (
            venv_py.display().to_string(),
            Some(format!(
                "Made it a Python environment of its own: {}",
                venv.display()
            )),
        ),
        Ok(o) => (
            venv_py.display().to_string(),
            Some(not_made(
                String::from_utf8_lossy(&o.stderr).trim().to_owned(),
            )),
        ),
        Err(e) => (venv_py.display().to_string(), Some(not_made(e.to_string()))),
    }
}

/// A Claude-style plugin repo (`.claude-plugin/plugin.json`, `commands/`, `mcp/`) carries more than
/// one skill: register every MCP server it declares, and install its slash commands into Ghost.
fn install_plugin_bundle(
    ghost_dir: &Path,
    checkout_dir: &Path,
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut mcp_added = Vec::new();
    let mut cmds_added = Vec::new();
    let mut notes = Vec::new();

    // 1) MCP servers declared in .claude-plugin/plugin.json (or a top-level plugin.json).
    let manifest = [
        checkout_dir.join(".claude-plugin").join("plugin.json"),
        checkout_dir.join("plugin.json"),
    ]
    .into_iter()
    .find(|p| p.is_file());
    if let Some(mpath) = manifest {
        if let Ok(txt) = std::fs::read_to_string(&mpath) {
            if let Ok(v) =
                serde_json::from_str::<serde_json::Value>(txt.trim_start_matches('\u{feff}'))
            {
                let root = checkout_dir.display().to_string();
                if let Some(servers) = v["mcpServers"].as_object() {
                    let mut mf = mcp::McpFile::load(ghost_dir).unwrap_or_default();
                    let mut changed = false;
                    for (name, s) in servers {
                        let sub = |raw: &str| {
                            raw.replace("${CLAUDE_PLUGIN_ROOT}", &root)
                                .replace("{CLAUDE_PLUGIN_ROOT}", &root)
                        };
                        let command = s["command"].as_str().map(sub);
                        let args: Vec<String> = s["args"]
                            .as_array()
                            .map(|a| a.iter().filter_map(|x| x.as_str()).map(sub).collect())
                            .unwrap_or_default();
                        let mut env = BTreeMap::new();
                        if let Some(e) = s["env"].as_object() {
                            for (k, val) in e {
                                if let Some(vs) = val.as_str() {
                                    env.insert(k.clone(), sub(vs));
                                }
                            }
                        }
                        // Needs config the user hasn't given yet → register disabled so nothing breaks.
                        let needs_cfg = v["userConfig"].as_object().is_some_and(|c| {
                            c.values().any(|f| f["required"].as_bool().unwrap_or(false))
                        });
                        let name = sanitize_slug(name);
                        let cfg = mcp::ServerCfg {
                            command,
                            args,
                            env,
                            cwd: Some(root.clone()),
                            disabled: needs_cfg,
                            description: format!(
                                "From plugin {}",
                                checkout_dir
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("repo")
                            ),
                            ..Default::default()
                        };
                        if mf.upsert(&name, cfg).is_ok() {
                            mcp_added.push(name);
                            changed = true;
                        }
                    }
                    if changed {
                        let _ = mf.save(ghost_dir);
                    }
                }
            }
        }
    }

    // 2) Slash commands: copy commands/*.md into Ghost's commands folder.
    let cmd_src = checkout_dir.join("commands");
    if cmd_src.is_dir() {
        let cmd_dst = super::commands::dir_of(ghost_dir);
        let _ = std::fs::create_dir_all(&cmd_dst);
        for e in std::fs::read_dir(&cmd_src).into_iter().flatten().flatten() {
            let p = e.path();
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_lowercase();
            if p.extension().and_then(|x| x.to_str()) != Some("md")
                || !super::commands::valid_name(&stem)
            {
                continue;
            }
            // Never shadow a built-in command, and don't clobber one the user already has.
            if super::workflow::BUILTIN.iter().any(|(n, _)| *n == stem)
                || matches!(stem.as_str(), "flow" | "feedback" | "learning")
                || cmd_dst.join(format!("{stem}.md")).exists()
            {
                continue;
            }
            if std::fs::copy(&p, cmd_dst.join(format!("{stem}.md"))).is_ok() {
                cmds_added.push(format!("/{stem}"));
            }
        }
    }

    if !mcp_added.is_empty() {
        notes.push(format!(
            "Registered MCP server(s) from the plugin: {}",
            mcp_added.join(", ")
        ));
    }
    if !cmds_added.is_empty() {
        notes.push(format!("Added slash command(s): {}", cmds_added.join(", ")));
    }
    (mcp_added, cmds_added, notes)
}

fn build_synthesized_skill_markdown(
    slug: &str,
    src: &str,
    checkout_dir: &Path,
    info: &RepoInspection,
    deps_installed: &[String],
    installed_tools: &[String],
    installed_mcp: Option<&str>,
) -> Result<String> {
    let mut desc = info.description.trim().replace(['\r', '\n'], " ");
    if desc.is_empty() {
        desc = format!("Use the `{}` repository setup from {}", info.repo_name, src);
    }
    if desc.chars().count() > 550 {
        desc = desc.chars().take(547).collect::<String>() + "...";
    }

    let mut allowed = vec![
        "run_shell".to_owned(),
        "read_file".to_owned(),
        "list_dir".to_owned(),
    ];
    if info.dep_manifests.iter().any(|m| {
        m.ends_with(".py") || m == "requirements.txt" || m == "pyproject.toml" || m == "setup.py"
    }) || info.key_files.iter().any(|f| f.ends_with(".py"))
    {
        allowed.push("run_python".into());
    }
    for t in installed_tools {
        if !allowed.contains(t) {
            allowed.push(t.clone());
        }
    }

    let tags = vec!["github".to_owned(), slug.to_owned(), info.kind.clone()];

    let mut body = format!(
        "# {}\n\nSource repository: `{}`\nLocal checkout: `{}`\n",
        info.repo_name,
        src,
        folder_for_text(checkout_dir)
    );

    if let Some(mcp_name) = installed_mcp {
        body.push_str(&format!("\n## MCP Integration\nConnected MCP server: `{mcp_name}` (use its `mcp_{mcp_name}_*` tools via `search_tools`).\n"));
    }
    if !installed_tools.is_empty() {
        body.push_str(&format!(
            "\n## Registered CLI Tools\nInvoke directly via tool(s): {}\n",
            installed_tools
                .iter()
                .map(|t| format!("`{t}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !deps_installed.is_empty() {
        body.push_str(&format!(
            "\n## Installed Dependencies\n{}\n",
            deps_installed
                .iter()
                .map(|d| format!("- {d}"))
                .collect::<Vec<_>>()
                .join("\n")
        ));
    }
    if !info.key_files.is_empty() {
        body.push_str(&format!(
            "\n## Repository Structure\n{}\n",
            info.key_files
                .iter()
                .take(18)
                .map(|f| format!("- `{f}`"))
                .collect::<Vec<_>>()
                .join("\n")
        ));
    }
    if !info.readme_excerpt.is_empty() {
        body.push_str(&format!("\n## README Overview\n{}\n", info.readme_excerpt));
    }
    let venv_py = checkout_dir
        .join(".venv")
        .join("Scripts")
        .join("python.exe");
    if venv_py.is_file() {
        body.push_str(&format!(
            "\n## Python\nThis repository has a Python environment of its own. Run its scripts and modules with `& \"{0}\"` (not plain `python`), and install anything more with `& \"{0}\" -m pip install ...`, never into Ghost's own Python.\n",
            folder_for_text(&venv_py)
        ));
    }
    body.push_str(&format!(
        "\n## Execution Workflow\n\
         1. Inspect scripts/entry files inside `{}` before running unfamiliar commands.\n\
         2. Run commands or scripts from `{}` with `run_shell` or registered tools.\n\
         3. If a richer specialized workflow is needed, refine these instructions with `skill_update`.\n",
        folder_for_text(checkout_dir),
        folder_for_text(checkout_dir)
    ));

    let text = format!(
        "---\nname: {}\ndescription: {}\nallowed-tools: {}\ntags: {}\n---\n\n{}",
        serde_json::to_string(slug)?,
        serde_json::to_string(&desc)?,
        serde_json::to_string(&allowed)?,
        serde_json::to_string(&tags)?,
        body.trim()
    );
    Ok(format!("{text}\n"))
}

fn write_or_update_skill(
    skills_dir: &Path,
    slug: &str,
    markdown: &str,
    reason: &str,
) -> Result<PathBuf> {
    let dst_dir = skills_dir.join(slug);
    let file = dst_dir.join("SKILL.md");
    if file.is_file() {
        skillver::write_version(&dst_dir, markdown, "github_setup", reason)?;
    } else {
        std::fs::create_dir_all(&dst_dir)?;
        std::fs::write(&file, markdown)?;
        skills::parse_skill_file(&file).context("synthesized SKILL.md failed validation")?;
    }
    Ok(file)
}

fn verify_setup(skill_files: &[PathBuf], info: &RepoInspection, py: &str) -> (bool, Vec<String>) {
    let mut checks = Vec::new();
    let mut all_ok = !skill_files.is_empty() || info.mcp.is_some() || info.cli.is_some();

    for sf in skill_files {
        match skills::parse_skill_file(sf) {
            Ok(parsed) => checks.push(format!(
                "SKILL.md valid: `{}` ({})",
                parsed.name,
                sf.display()
            )),
            Err(e) => {
                all_ok = false;
                checks.push(format!("SKILL.md invalid ({}): {e:#}", sf.display()));
            }
        }
    }

    if let Some(cli) = &info.cli {
        match cli.runtime.as_str() {
            "python" => {
                let mod_name = sanitize_tool_ident(&cli.name);
                let out = super::tools::hidden_command(py)
                    .args(["-m", &mod_name, "--help"])
                    .output();
                match out {
                    Ok(o) if o.status.success() => {
                        checks.push(format!("Python CLI `{mod_name} --help` passed"))
                    }
                    Ok(o) => checks.push(format!(
                        "Python CLI `{mod_name} --help` exited {}: {}",
                        o.status,
                        String::from_utf8_lossy(&o.stderr).trim()
                    )),
                    Err(e) => checks.push(format!("Python CLI probe failed: {e}")),
                }
            }
            "node" => {
                let entry_exists = Path::new(&cli.entry).is_file();
                if entry_exists {
                    checks.push(format!("Node CLI entrypoint present: {}", cli.entry));
                } else {
                    all_ok = false;
                    checks.push(format!("Node CLI entrypoint missing: {}", cli.entry));
                }
            }
            "rust" => {
                if Path::new(&cli.entry).is_file() {
                    checks.push(format!("Rust Cargo manifest present: {}", cli.entry));
                } else {
                    all_ok = false;
                    checks.push(format!("Rust Cargo manifest missing: {}", cli.entry));
                }
            }
            _ => {}
        }
    }

    (all_ok, checks)
}

pub fn install_github_url(
    ghost_dir: &Path,
    skills_dir: &Path,
    url_or_path: &str,
    mode: &str,
    custom_name: Option<&str>,
) -> Result<serde_json::Value> {
    let (src, slug) = normalize_github_repo_url(url_or_path)?;
    let checkout_dir = if Path::new(&src).is_dir() {
        PathBuf::from(&src)
    } else {
        let ext_root = ghost_dir.join("extensions");
        std::fs::create_dir_all(&ext_root)?;
        let dst = ext_root.join(&slug);
        if dst.join(".git").exists() {
            let _ = super::tools::hidden_command("git")
                .args(["-C", &dst.display().to_string(), "pull", "--ff-only"])
                .output();
        } else {
            let out = super::tools::hidden_command("git")
                .args(["clone", "--depth", "1", &src, &dst.display().to_string()])
                .output()
                .context("running git clone")?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr);
                bail!("git clone failed: {}", err.trim());
            }
        }
        dst
    };

    let info = inspect_repo_dir(&checkout_dir, &slug);
    let m = mode.trim().to_ascii_lowercase();
    if m == "inspect" {
        return Ok(serde_json::json!({
            "installed": false,
            "checkout": checkout_dir.display().to_string(),
            "inspection": info,
        }));
    }

    let base_py = crate::agent::live::resolve_python_public()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "python".into());
    let (py, env_note) = project_python(&checkout_dir, &base_py);

    let mut installed_skills = Vec::new();
    let mut skill_files = Vec::new();
    let mut installed_tools = Vec::new();
    let mut installed_mcp: Option<String> = None;
    let mut notes: Vec<String> = env_note.into_iter().collect();
    let mut questions = info.questions_needed.clone();

    // Step 3: Install dependencies across Python/Node manifests before registering skills/tools.
    let (deps_installed, dep_errors) = install_dependencies(&checkout_dir, &py);
    if !deps_installed.is_empty() {
        notes.push(format!(
            "Installed dependencies: {}",
            deps_installed.join(", ")
        ));
    }
    if !dep_errors.is_empty() {
        notes.push(format!("Dependency warnings: {}", dep_errors.join("; ")));
    }

    // Step 4a: Register MCP server if detected
    if m == "auto" || m.is_empty() || m == "mcp" || m == "hybrid" {
        if let Some(mc) = &info.mcp {
            let mut missing_secrets = Vec::new();
            let mut env_map = BTreeMap::new();
            for var in &mc.required_env {
                let in_env = std::env::var(var)
                    .ok()
                    .is_some_and(|v| !v.trim().is_empty());
                let in_vault = vault::get(ghost_dir, var).ok().flatten().is_some();
                if in_vault {
                    env_map.insert(var.clone(), format!("vault:{var}"));
                } else if !in_env {
                    missing_secrets.push(var.clone());
                }
            }
            let mut mf = mcp::McpFile::load(ghost_dir).unwrap_or_default();
            let srv_name = custom_name
                .filter(|s| !s.trim().is_empty())
                .map(sanitize_slug)
                .unwrap_or_else(|| mc.name.clone());
            let srv_cfg = mcp::ServerCfg {
                // `python -m <module>` has to run in the environment the module was installed in.
                command: Some(if mc.command == "python" {
                    py.clone()
                } else {
                    mc.command.clone()
                }),
                args: mc.args.clone(),
                env: env_map,
                cwd: Some(checkout_dir.display().to_string()),
                disabled: !missing_secrets.is_empty(),
                description: format!("Installed from {src}"),
                ..Default::default()
            };
            if mf.upsert(&srv_name, srv_cfg).is_ok() && mf.save(ghost_dir).is_ok() {
                installed_mcp = Some(srv_name.clone());
                if !missing_secrets.is_empty() {
                    notes.push(format!(
                        "Registered MCP `{srv_name}` in mcp.json (disabled until keys are provided)."
                    ));
                    questions = vec![format!(
                        "MCP server `{srv_name}` needs: {}. Please share the value(s) or tell me to enable without them.",
                        missing_secrets.join(", ")
                    )];
                } else {
                    notes.push(format!(
                        "Registered & enabled MCP `{srv_name}` in mcp.json."
                    ));
                }
            }
        }
    }

    // Step 4b: Register CLI tool if detected
    if m == "auto" || m.is_empty() || m == "tool" || m == "cli" || m == "hybrid" {
        if let Some(cli) = &info.cli {
            let cmd_str = match cli.runtime.as_str() {
                "python" => format!(
                    "& '{}' -m {} $env:GHOST_ARG_ARGS",
                    py,
                    sanitize_tool_ident(&cli.name)
                ),
                "node" => format!("node '{}' $env:GHOST_ARG_ARGS", cli.entry),
                "rust" => format!(
                    "cargo run --quiet --manifest-path '{}' -- $env:GHOST_ARG_ARGS",
                    cli.entry
                ),
                _ => String::new(),
            };
            if !cmd_str.is_empty() {
                let mut store = custom_tools::Store::load(ghost_dir).unwrap_or_default();
                let tname = custom_name
                    .filter(|s| !s.trim().is_empty())
                    .map(sanitize_tool_ident)
                    .unwrap_or_else(|| cli.name.clone());
                let ct = custom_tools::CustomTool {
                    name: tname.clone(),
                    description: cli.description.clone(),
                    kind: custom_tools::Kind::Command,
                    command: cmd_str,
                    url: String::new(),
                    params: vec![custom_tools::Param {
                        name: "args".into(),
                        description: "CLI arguments".into(),
                        required: false,
                    }],
                    enabled: true,
                };
                if store.upsert(ct).is_ok() && store.save(ghost_dir).is_ok() {
                    installed_tools.push(tname);
                }
            }
        }
    }

    // Step 4c: Install existing SKILL.md bundles OR synthesize one if missing
    let wants_skill = m == "auto" || m.is_empty() || m == "skill" || m == "hybrid";
    if wants_skill {
        std::fs::create_dir_all(skills_dir)?;
        if !info.skill_dirs.is_empty() {
            for sd in info.skill_dirs.iter().take(12) {
                let sname = custom_name
                    .filter(|s| !s.trim().is_empty() && info.skill_dirs.len() == 1)
                    .map(sanitize_slug)
                    .unwrap_or_else(|| {
                        sd.file_name()
                            .and_then(|n| n.to_str())
                            .map(sanitize_slug)
                            .unwrap_or_else(|| slug.clone())
                    });
                let dst_skill = skills_dir.join(&sname);
                if copy_dir_recursive(sd, &dst_skill).is_ok() {
                    let sf = dst_skill.join("SKILL.md");
                    if skills::parse_skill_file(&sf).is_err() {
                        // Repair frontmatter if the upstream SKILL.md lacked valid YAML frontmatter.
                        if let Ok(raw_body) = std::fs::read_to_string(&sf) {
                            let fixed = format!(
                                "---\nname: {}\ndescription: {}\n---\n\n{}",
                                serde_json::to_string(&sname)?,
                                serde_json::to_string(&info.description)?,
                                raw_body.trim()
                            );
                            let _ = std::fs::write(&sf, fixed);
                        }
                    }
                    installed_skills.push(sname);
                    skill_files.push(sf);
                }
            }
        } else if m == "skill" || m == "hybrid" || info.mcp.is_none() {
            // Repo had no SKILL.md: synthesize one from README, structure, deps, and detected tools.
            let sname = custom_name
                .filter(|s| !s.trim().is_empty())
                .map(sanitize_slug)
                .unwrap_or_else(|| slug.clone());
            let md = build_synthesized_skill_markdown(
                &sname,
                &src,
                &checkout_dir,
                &info,
                &deps_installed,
                &installed_tools,
                installed_mcp.as_deref(),
            )?;
            let sf = write_or_update_skill(skills_dir, &sname, &md, &format!("setup from {src}"))?;
            installed_skills.push(sname);
            skill_files.push(sf);
            notes.push("Synthesized SKILL.md from repository README and structure.".into());
        }
    }

    // Step 4d: Claude-plugin bundle — register all declared MCP servers and slash commands.
    let (bundle_mcp, bundle_cmds, bundle_notes) =
        if wants_skill || m == "auto" || m.is_empty() || m == "hybrid" {
            install_plugin_bundle(ghost_dir, &checkout_dir)
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };
    notes.extend(bundle_notes);
    if installed_mcp.is_none() {
        installed_mcp = bundle_mcp.first().cloned();
    }

    // Step 5: Verify installed skills & runtime entrypoints
    let (verified, verification_checks) = verify_setup(&skill_files, &info, &py);

    Ok(serde_json::json!({
        "installed": true,
        "source": src,
        "checkout": checkout_dir.display().to_string(),
        "kind": info.kind,
        "installed_skills": installed_skills,
        "skill_files": skill_files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "installed_tools": installed_tools,
        "installed_mcp": installed_mcp,
        "plugin_mcp_servers": bundle_mcp,
        "slash_commands": bundle_cmds,
        "deps_installed": deps_installed,
        "dep_errors": dep_errors,
        "verified": verified,
        "verification_checks": verification_checks,
        "skills_updated": !skill_files.is_empty(),
        "questions_needed": questions,
        "notes": notes,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_skill_repo() {
        let dir = std::env::temp_dir().join(format!("ghost-gh-skill-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), "---\nname: demo\n---\n").unwrap();
        let rep = inspect_repo_dir(&dir, "demo");
        assert_eq!(rep.kind, "skill");
        assert_eq!(rep.skill_dirs.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn classifies_mcp_repo_with_missing_env_question() {
        let dir = std::env::temp_dir().join(format!("ghost-gh-mcp-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("package.json"),
            r#"{"name":"my-mcp","main":"server.js","dependencies":{"@modelcontextprotocol/sdk":"^1.0.0"}}"#,
        )
        .unwrap();
        std::fs::write(dir.join(".env.example"), "MY_SERVICE_API_KEY=\n").unwrap();
        let rep = inspect_repo_dir(&dir, "my-mcp");
        assert_eq!(rep.kind, "mcp");
        assert!(rep.mcp.is_some());
        assert!(!rep.questions_needed.is_empty());
        assert!(rep.questions_needed[0].contains("MY_SERVICE_API_KEY"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn classifies_cli_tool_repo() {
        let dir = std::env::temp_dir().join(format!("ghost-gh-cli-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("package.json"),
            r#"{"name":"fast-cli","bin":{"fast-cli":"bin/cli.js"}}"#,
        )
        .unwrap();
        let rep = inspect_repo_dir(&dir, "fast-cli");
        assert_eq!(rep.kind, "cli_tool");
        assert_eq!(rep.cli.unwrap().runtime, "node");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_readme_is_described_by_its_words() {
        assert_eq!(plain_line(r#"<a href="https://semgrep.dev">"#), "");
        assert_eq!(
            plain_line("[![build](https://x/b.svg)](https://x) ![logo](l.png)"),
            ""
        );
        assert_eq!(
            plain_line("> **Pa11y** is [your pal](https://pa11y.org) for `a11y`, if a < b"),
            "Pa11y is your pal for a11y, if a < b"
        );
        assert_eq!(folder_for_text(Path::new(r"Q:\tools\x")), r"Q:\tools\x");
        let inside = dirs::config_dir()
            .unwrap()
            .join("Ghost")
            .join("extensions")
            .join("x");
        assert_eq!(folder_for_text(&inside), r"$env:APPDATA\Ghost\extensions\x");
    }

    #[test]
    fn synthesizes_and_verifies_skill_when_repo_lacks_skill_md() {
        let root = std::env::temp_dir().join(format!("ghost-gh-synth-{}", uuid::Uuid::new_v4()));
        let repo = root.join("cool-helper");
        let ghost_dir = root.join("ghost_data");
        let skills_dir = root.join("skills");
        std::fs::create_dir_all(repo.join("scripts")).unwrap();
        std::fs::create_dir_all(&ghost_dir).unwrap();
        std::fs::write(
            repo.join("README.md"),
            "# Cool Helper\n\nAutomates daily file organization and cleanup tasks cleanly.\n",
        )
        .unwrap();
        std::fs::write(repo.join("scripts").join("run.py"), "print('ok')\n").unwrap();

        let res = install_github_url(
            &ghost_dir,
            &skills_dir,
            &repo.display().to_string(),
            "skill",
            None,
        )
        .unwrap();

        assert_eq!(res["installed"], true);
        assert_eq!(res["verified"], true);
        assert_eq!(res["skills_updated"], true);
        assert_eq!(res["installed_skills"][0], "cool-helper");
        let skill_md = skills_dir.join("cool-helper").join("SKILL.md");
        assert!(skill_md.is_file());
        let parsed = skills::parse_skill_file(&skill_md).unwrap();
        assert_eq!(parsed.name, "cool-helper");
        assert!(parsed
            .description
            .contains("Automates daily file organization"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
