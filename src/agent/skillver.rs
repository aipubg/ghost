//! Versioned skills with rollback, and promotion of verified learning.
//!
//! Every change to a user skill keeps the version it replaced in
//! `<skill>/.versions/` with a log of who changed it and why, so a skill that
//! got worse can be rolled back. A rollback is itself a new version, so
//! nothing is ever lost.
//!
//! Idle research produces skill drafts. A draft becomes a real skill only when
//! its finding was independently verified *and* the user confirmed it was
//! useful (`/learning feedback <id> useful`); it is never run automatically
//! before that.

use anyhow::{bail, Context, Result};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use super::db::Db;
use super::skills;
use super::text::unix_ms;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Version {
    pub version: u32,
    pub ts: i64,
    /// "user", "agent", "learning:<finding id>", "rollback to v3"…
    pub source: String,
    #[serde(default)]
    pub reason: String,
}

fn versions_dir(skill_dir: &Path) -> PathBuf {
    skill_dir.join(".versions")
}

fn log_path(skill_dir: &Path) -> PathBuf {
    versions_dir(skill_dir).join("log.json")
}

pub fn history(skill_dir: &Path) -> Vec<Version> {
    std::fs::read_to_string(log_path(skill_dir))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_log(skill_dir: &Path, log: &[Version]) -> Result<()> {
    let path = log_path(skill_dir);
    let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, serde_json::to_string_pretty(log)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// Save `text` as the skill's new SKILL.md, keeping every earlier version.
/// The new text must parse as a skill; otherwise nothing changes.
pub fn write_version(skill_dir: &Path, text: &str, source: &str, reason: &str) -> Result<u32> {
    let file = skill_dir.join("SKILL.md");
    std::fs::create_dir_all(versions_dir(skill_dir))?;
    let mut log = history(skill_dir);
    // A skill made before versioning: its current text becomes v1.
    if log.is_empty() {
        if let Ok(old) = std::fs::read_to_string(&file) {
            std::fs::write(versions_dir(skill_dir).join("v1.md"), old)?;
            log.push(Version {
                version: 1,
                ts: unix_ms(),
                source: "original".into(),
                reason: String::new(),
            });
        }
    }
    let next = log.last().map_or(1, |v| v.version + 1);
    // Check the new text on a staging copy before it replaces anything.
    let staging = skill_dir.join(format!("SKILL.{}.tmp", uuid::Uuid::new_v4().simple()));
    std::fs::write(&staging, text)?;
    let parsed = skills::parse_skill_file(&staging);
    if let Err(e) = parsed {
        let _ = std::fs::remove_file(&staging);
        return Err(e.context("the new skill text is not a valid skill; nothing was changed"));
    }
    std::fs::write(versions_dir(skill_dir).join(format!("v{next}.md")), text)?;
    if let Err(e) = std::fs::rename(&staging, &file) {
        let _ = std::fs::remove_file(&staging);
        return Err(e.into());
    }
    log.push(Version {
        version: next,
        ts: unix_ms(),
        source: source.to_owned(),
        reason: reason.to_owned(),
    });
    save_log(skill_dir, &log)?;
    Ok(next)
}

/// Bring back an earlier version (saved as a new version).
pub fn rollback(skill_dir: &Path, version: u32) -> Result<u32> {
    let old = std::fs::read_to_string(versions_dir(skill_dir).join(format!("v{version}.md")))
        .with_context(|| format!("there is no version {version} of this skill"))?;
    write_version(skill_dir, &old, &format!("rollback to v{version}"), "")
}

pub fn read_version(skill_dir: &Path, version: u32) -> Result<String> {
    std::fs::read_to_string(versions_dir(skill_dir).join(format!("v{version}.md")))
        .with_context(|| format!("there is no version {version} of this skill"))
}

/// A user skill's folder by name. Bundled skills are read-only and not found here.
pub fn user_skill_dir(root: &Path, name: &str) -> Result<PathBuf> {
    let found = skills::discover(root)
        .into_iter()
        .find(|s| s.name == name.trim());
    match found {
        Some(s) => Ok(s.dir),
        None => bail!("no user skill named {name:?} (built-in skills can't be changed)"),
    }
}

/// Find a writable user/workspace skill directory across multiple skill roots.
pub fn user_skill_dir_in_roots(roots: &[PathBuf], name: &str) -> Result<(PathBuf, PathBuf)> {
    let trimmed = name.trim();
    for root in roots {
        if let Some(s) = skills::discover(root)
            .into_iter()
            .find(|s| s.name == trimmed)
        {
            return Ok((root.clone(), s.dir));
        }
    }
    bail!("no user skill named {name:?} (built-in skills can't be changed)")
}

/// Rewrite a user skill's instructions (and optionally its description), as a new version.
pub fn update(
    root: &Path,
    name: &str,
    instructions: &str,
    description: Option<&str>,
    source: &str,
    reason: &str,
) -> Result<u32> {
    let dir = user_skill_dir(root, name)?;
    let current = skills::parse_skill_file(&dir.join("SKILL.md"))?;
    let description = description
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .unwrap_or(&current.description);
    let mut text = format!(
        "---\nname: {}\ndescription: {}\n",
        serde_json::to_string(&current.name)?,
        serde_json::to_string(description)?
    );
    if !current.allowed_tools.is_empty() {
        text.push_str(&format!(
            "allowed-tools: {}\n",
            serde_json::to_string(&current.allowed_tools)?
        ));
    }
    text.push_str("---\n\n");
    text.push_str(instructions.trim());
    text.push('\n');
    write_version(&dir, &text, source, reason)
}

/// Rewrite a user/workspace skill's instructions across candidate skill roots.
pub fn update_in_roots(
    roots: &[PathBuf],
    name: &str,
    instructions: &str,
    description: Option<&str>,
    source: &str,
    reason: &str,
) -> Result<u32> {
    let (root, _) = user_skill_dir_in_roots(roots, name)?;
    update(&root, name, instructions, description, source, reason)
}

fn slug(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .take(8)
        .collect::<Vec<_>>()
        .join("-")
}

/// Turn a verified, user-confirmed research finding into a skill (or a new version of it).
pub fn promote_finding(db: &Db, root: &Path, finding_id: &str) -> Result<Option<String>> {
    let row: Option<(String, String, String, String, String, Option<bool>)> = db.with(|c| {
        Ok(c.query_row(
            "SELECT title, claim, evidence, skill, status, reward FROM learning_findings WHERE id = ?1",
            [finding_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .optional()?)
    })?;
    let Some((title, claim, evidence, steps, status, reward)) = row else {
        bail!("no finding {finding_id}")
    };
    if status != "verified" || reward != Some(true) {
        return Ok(None);
    }
    if steps.trim().is_empty() {
        return Ok(None);
    }
    let name = format!("learned-{}", slug(&title));
    if name.len() <= "learned-".len() {
        return Ok(None);
    }
    let sources: Vec<String> = serde_json::from_str::<Vec<serde_json::Value>>(&evidence)
        .unwrap_or_default()
        .iter()
        .filter_map(|e| e["url"].as_str().map(|u| format!("- {u}")))
        .collect();
    let body = format!(
        "{}\n\n## Steps\n{}\n\n## Where this comes from\nVerified research finding {finding_id}, confirmed useful by the user.\n{}",
        claim.trim(),
        steps.trim(),
        sources.join("\n")
    );
    let description: String = format!("Learned: {}", title.trim())
        .chars()
        .take(300)
        .collect();
    let dir = root.join(&name);
    let version = if dir.join("SKILL.md").is_file() {
        update(
            root,
            &name,
            &body,
            Some(description.as_str()),
            &format!("learning:{finding_id}"),
            "verified finding",
        )?
    } else {
        skills::create(root, &name, &description, &body, &[])?;
        // Start its history so the next change can be rolled back to this one.
        write_version(
            &dir,
            &std::fs::read_to_string(dir.join("SKILL.md"))?,
            &format!("learning:{finding_id}"),
            "verified finding",
        )?
    };
    Ok(Some(format!(
        "Saved as skill `{name}` (version {version})."
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_rollback() {
        let root =
            std::env::temp_dir().join(format!("ghost-skillver-{}", uuid::Uuid::new_v4().simple()));
        let file = skills::create(
            &root,
            "tidy-notes",
            "Use when tidying notes",
            "Step one.",
            &[],
        )
        .unwrap();
        let dir = file.parent().unwrap().to_path_buf();
        assert_eq!(
            update(
                &root,
                "tidy-notes",
                "Step one, better.",
                None,
                "user",
                "clearer"
            )
            .unwrap(),
            2
        );
        assert!(std::fs::read_to_string(&file).unwrap().contains("better"));
        assert!(
            write_version(&dir, "not a skill", "agent", "").is_err(),
            "broken text never replaces a skill"
        );
        assert_eq!(rollback(&dir, 1).unwrap(), 3);
        let now = std::fs::read_to_string(&file).unwrap();
        assert!(now.contains("Step one.") && !now.contains("better"));
        assert_eq!(history(&dir).len(), 3);
        assert_eq!(history(&dir)[2].source, "rollback to v1");
        let _ = std::fs::remove_dir_all(&root);
    }
}
