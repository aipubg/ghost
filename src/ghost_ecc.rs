//! The ECC catalog for the `ghost_ecc_summary` and `ghost_ecc_search` tools: the agents,
//! commands, hooks, rules, skills, plugins and workflows of an ECC checkout
//! (https://github.com/affaan-m/ECC), counted and found by name, never run.
//! Adapted from the capability registry of ghost ECC's core (MIT), so building Ghost
//! needs nothing outside its own folder.
use anyhow::{Context, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// The ECC checkout: GHOST_ECC_ROOT, the one ghost_install_github put in Ghost's extensions
/// folder, then the developer's clone beside Ghost's source.
pub fn root() -> Option<PathBuf> {
    let named = std::env::var_os("GHOST_ECC_ROOT")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty());
    named
        .into_iter()
        .chain([crate::config::Config::dir().join("extensions").join("ecc")])
        .chain(crate::config::clone_beside_source("ECC"))
        .find(|p| p.join("agents").is_dir() || p.join("skills").is_dir())
}

fn not_found() -> anyhow::Error {
    anyhow::anyhow!(
        "No ECC checkout was found: set GHOST_ECC_ROOT to one, or install https://github.com/affaan-m/ECC with ghost_install_github."
    )
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct CapabilitySummary {
    pub root: PathBuf,
    pub agents: usize,
    pub commands: usize,
    pub hooks: usize,
    pub rules: usize,
    pub skills: usize,
    pub plugins: usize,
    pub workflows: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct CapabilityMatch {
    pub kind: String,
    pub name: String,
    pub path: PathBuf,
}

fn count_files(root: &Path, extensions: &[&str]) -> usize {
    walkdir::WalkDir::new(root)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter(|e| {
            e.path()
                .extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| extensions.iter().any(|y| x.eq_ignore_ascii_case(y)))
        })
        .count()
}

fn summarize(root: &Path) -> Result<CapabilitySummary> {
    let root = root
        .canonicalize()
        .with_context(|| format!("ECC root not found: {}", root.display()))?;
    Ok(CapabilitySummary {
        agents: count_files(&root.join("agents"), &["md", "yaml", "yml", "json"]),
        commands: count_files(&root.join("commands"), &["md"]),
        hooks: count_files(&root.join("hooks"), &["json", "js", "mjs", "py", "sh"]),
        rules: count_files(&root.join("rules"), &["md"]),
        skills: walkdir::WalkDir::new(root.join("skills"))
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file() && e.file_name() == "SKILL.md")
            .count(),
        plugins: count_files(&root.join("plugins"), &["json", "js", "mjs", "md"]),
        workflows: count_files(&root.join("workflows"), &["js", "json", "yaml", "yml"]),
        root,
    })
}

fn find(root: &Path, query: &str, limit: usize) -> Result<Vec<CapabilityMatch>> {
    let root = root.canonicalize()?;
    let q = query.to_ascii_lowercase();
    let mut out = Vec::new();
    if limit == 0 {
        return Ok(out);
    }
    for (kind, dir) in [
        ("agent", "agents"),
        ("command", "commands"),
        ("hook", "hooks"),
        ("rule", "rules"),
        ("skill", "skills"),
        ("plugin", "plugins"),
        ("workflow", "workflows"),
    ] {
        for entry in walkdir::WalkDir::new(root.join(dir))
            .sort_by_file_name()
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
        {
            let name = entry.file_name().to_string_lossy().to_string();
            let rel = entry
                .path()
                .strip_prefix(&root)?
                .to_string_lossy()
                .to_ascii_lowercase();
            if name.to_ascii_lowercase().contains(&q) || rel.contains(&q) {
                out.push(CapabilityMatch {
                    kind: kind.into(),
                    name,
                    path: entry.path().to_path_buf(),
                });
                if out.len() >= limit {
                    return Ok(out);
                }
            }
        }
    }
    Ok(out)
}

pub fn summary() -> Result<String> {
    let root = root().ok_or_else(not_found)?;
    Ok(serde_json::to_string_pretty(&summarize(&root)?)?)
}

pub fn search(query: &str, limit: usize) -> Result<String> {
    let root = root().ok_or_else(not_found)?;
    Ok(serde_json::to_string_pretty(&find(
        &root,
        query,
        limit.min(500),
    )?)?)
}
