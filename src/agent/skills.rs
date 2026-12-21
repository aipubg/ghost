//! Agent skills: SKILL.md bundles loaded from the skills folders.
//!
//! A skill is a folder with a SKILL.md whose YAML frontmatter has `name` and
//! `description` (optionally `allowed-tools`, `tags`, `trust`). The model sees the
//! list as `<available_skills>` XML, and when the user gives a target, Ghost
//! automatically scores & activates the matching skills in combination.
//!
//! Skills must contain reviewed instructions. Legacy auto-generated tool lists
//! are rejected until reviewed; a completed model response is not verification.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::sandbox::TrustTier;

const MAX_FILE: u64 = 64 * 1024;

#[derive(Debug, Clone)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub allowed_tools: Vec<String>,
    pub tags: Vec<String>,
    pub trust: TrustTier,
    pub dir: PathBuf,
    pub file: PathBuf,
}

#[derive(Deserialize)]
struct Frontmatter {
    name: String,
    description: String,
    #[serde(
        default,
        rename = "allowed-tools",
        alias = "allowed_tools",
        deserialize_with = "de_string_or_vec"
    )]
    allowed_tools: Vec<String>,
    #[serde(default, deserialize_with = "de_string_or_vec")]
    tags: Vec<String>,
    #[serde(default)]
    trust: Option<String>,
}

fn de_string_or_vec<'de, D>(deserializer: D) -> std::result::Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        Many(Vec<String>),
        One(String),
    }
    match Option::<OneOrMany>::deserialize(deserializer)? {
        None => Ok(Vec::new()),
        Some(OneOrMany::Many(v)) => Ok(v
            .into_iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect()),
        Some(OneOrMany::One(s)) => Ok(split_list_tokens(&s)),
    }
}

fn split_list_tokens(raw: &str) -> Vec<String> {
    raw.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split([',', '|'])
        .map(|p| p.trim().trim_matches('"').trim_matches('\'').to_owned())
        .filter(|p| !p.is_empty())
        .collect()
}

/// Fallback frontmatter parser for SKILL.md files with unquoted colons in `description:`
/// or multi-format lists (`allowed-tools: Bash, Read, Task`).
fn parse_frontmatter_lenient(raw: &str) -> Option<Frontmatter> {
    let mut name = String::new();
    let mut description = String::new();
    let mut allowed_tools = Vec::new();
    let mut tags = Vec::new();
    let mut trust = None;
    let mut active_key = "";

    for line in raw.lines() {
        let trimmed_end = line.trim_end_matches('\r');
        let trimmed = trimmed_end.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let is_indented = trimmed_end.starts_with(' ') || trimmed_end.starts_with('\t');
        if is_indented && trimmed.starts_with("- ") {
            let item = trimmed
                .trim_start_matches("- ")
                .trim()
                .trim_matches('"')
                .trim_matches('\'');
            if active_key == "allowed-tools" || active_key == "allowed_tools" {
                if !item.is_empty() {
                    allowed_tools.push(item.to_owned());
                }
            } else if active_key == "tags" && !item.is_empty() {
                tags.push(item.to_owned());
            }
            continue;
        }
        if is_indented && active_key == "description" {
            if !description.is_empty() {
                description.push(' ');
            }
            description.push_str(trimmed);
            continue;
        }
        if !is_indented {
            if let Some((k, v)) = trimmed.split_once(':') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim();
                let unquoted = val
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .or_else(|| val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                    .unwrap_or(val)
                    .trim();
                match key.as_str() {
                    "name" => {
                        active_key = "name";
                        name = unquoted.to_owned();
                    }
                    "description" => {
                        active_key = "description";
                        if unquoted != "|"
                            && unquoted != ">"
                            && unquoted != "|-"
                            && unquoted != ">-"
                        {
                            description = unquoted.to_owned();
                        }
                    }
                    "allowed-tools" | "allowed_tools" => {
                        active_key = "allowed-tools";
                        if !unquoted.is_empty() {
                            allowed_tools.extend(split_list_tokens(unquoted));
                        }
                    }
                    "tags" => {
                        active_key = "tags";
                        if !unquoted.is_empty() {
                            tags.extend(split_list_tokens(unquoted));
                        }
                    }
                    "trust" | "sandbox" => {
                        active_key = "trust";
                        if !unquoted.is_empty() {
                            trust = Some(unquoted.to_owned());
                        }
                    }
                    _ => {
                        active_key = "";
                    }
                }
            }
        }
    }

    if name.trim().is_empty() || description.trim().is_empty() {
        return None;
    }
    Some(Frontmatter {
        name,
        description,
        allowed_tools,
        tags,
        trust,
    })
}

pub fn parse_skill_file(file: &Path) -> Result<Skill> {
    let text =
        std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    let body = text.trim_start_matches('\u{feff}');
    if body.contains(
        "This skill was automatically synthesized from a successful run. Review and refine it.",
    ) {
        bail!("unreviewed legacy auto-synthesized skill; review and replace its generated instructions before activating");
    }
    let Some(rest) = body.strip_prefix("---") else {
        bail!("{} has no YAML frontmatter", file.display());
    };
    let end = rest
        .find("\n---")
        .or_else(|| rest.find("\r\n---"))
        .with_context(|| format!("{} frontmatter is not closed", file.display()))?;
    let fm_raw = &rest[..end];
    let fm: Frontmatter = match serde_yaml::from_str::<Frontmatter>(fm_raw) {
        Ok(parsed) => parsed,
        Err(yaml_err) => parse_frontmatter_lenient(fm_raw)
            .with_context(|| format!("{} frontmatter is invalid: {yaml_err}", file.display()))?,
    };
    if fm.name.trim().is_empty() || fm.description.trim().is_empty() {
        bail!("{} needs a name and a description", file.display());
    }
    let dir = file
        .parent()
        .context("skill file has no folder")?
        .canonicalize()?;
    let folder_name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut tags = fm.tags;
    if !folder_name.is_empty() && !tags.iter().any(|t| t.eq_ignore_ascii_case(&folder_name)) {
        tags.push(folder_name);
    }
    let trust = fm
        .trust
        .as_deref()
        .and_then(TrustTier::from_str)
        .unwrap_or(TrustTier::Trusted);
    Ok(Skill {
        name: fm.name.trim().to_owned(),
        description: fm.description.trim().to_owned(),
        allowed_tools: fm.allowed_tools,
        tags,
        trust,
        dir,
        file: file.to_path_buf(),
    })
}

/// Write a new skill as `<root>/<name>/SKILL.md`; refuses to overwrite one that exists.
pub fn create(
    root: &Path,
    name: &str,
    description: &str,
    instructions: &str,
    tools: &[String],
) -> Result<PathBuf> {
    let slug: String = name
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() || slug.len() > 64 {
        bail!("give the skill a short name of letters and numbers");
    }
    let description = description.trim();
    if description.is_empty() || description.chars().count() > 600 {
        bail!("say in 1-600 characters when Ghost should use this skill");
    }
    if instructions.trim().is_empty() || instructions.len() as u64 > MAX_FILE - 2048 {
        bail!("the instructions are empty or too long");
    }
    let dir = root.join(&slug);
    if dir.join("SKILL.md").exists() {
        bail!("a skill named {slug} already exists");
    }
    std::fs::create_dir_all(&dir)?;
    // JSON strings are valid YAML scalars, so quoting through serde_json keeps colons safe.
    let mut text = format!(
        "---\nname: {}\ndescription: {}\n",
        serde_json::to_string(&slug)?,
        serde_json::to_string(description)?
    );
    let tools: Vec<&str> = tools
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .collect();
    if !tools.is_empty() {
        text.push_str(&format!(
            "allowed-tools: {}\n",
            serde_json::to_string(&tools)?
        ));
    }
    text.push_str("---\n\n");
    text.push_str(instructions.trim());
    text.push('\n');
    let file = dir.join("SKILL.md");
    std::fs::write(&file, text)?;
    parse_skill_file(&file).context("the new skill could not be read back")?;
    Ok(file)
}

pub fn discover(root: &Path) -> Vec<Skill> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return vec![];
    };
    let mut skills: Vec<Skill> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path().join("SKILL.md"))
        .filter(|f| f.is_file())
        .filter_map(|f| match parse_skill_file(&f) {
            Ok(s) => Some(s),
            Err(e) => {
                // Skills are rescanned every few minutes: name the file, and say it once.
                static WARNED: std::sync::Mutex<Option<HashSet<PathBuf>>> =
                    std::sync::Mutex::new(None);
                let mut warned = WARNED.lock().unwrap_or_else(|p| p.into_inner());
                if warned.get_or_insert_with(HashSet::new).insert(f.clone()) {
                    tracing::warn!("skipping skill {}: {e:#}", f.display());
                }
                None
            }
        })
        .collect();
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills.dedup_by(|a, b| a.name == b.name);
    skills
}

/// Workspace skill folders (when running inside or alongside the Ghost source repo).
pub fn workspace_skills_dirs() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for base in crate::config::source_dir()
        .into_iter()
        .chain(std::env::current_dir().ok())
    {
        for candidate in [base.join("skills"), base.join(".agents").join("skills")] {
            if candidate.is_dir() && !roots.contains(&candidate) {
                roots.push(candidate);
            }
        }
    }
    roots
}

/// Preferred writable skills directory: workspace `skills/` in dev repo if present, else `<ghost_dir>/skills`.
pub fn writable_skills_dir(ghost_dir: &Path) -> PathBuf {
    crate::config::source_dir()
        .map(|d| d.join("skills"))
        .filter(|d| d.is_dir())
        .unwrap_or_else(|| ghost_dir.join("skills"))
}

/// All writable user/workspace skill roots (in precedence order).
pub fn user_skill_roots(ghost_dir: &Path) -> Vec<PathBuf> {
    let mut roots = vec![
        ghost_dir.join("skills"),
        ghost_dir.join(".agents").join("skills"),
    ];
    let writable = writable_skills_dir(ghost_dir);
    if !roots.contains(&writable) {
        roots.push(writable);
    }
    for ws in workspace_skills_dirs() {
        if !roots.contains(&ws) {
            roots.push(ws);
        }
    }
    roots
}

/// Discover all active skills across user AppData, `.agents/skills`, bundled exe skills, and workspace skills.
/// Earlier roots take precedence when two folders define the same skill name.
pub fn discover_all(ghost_dir: &Path) -> Vec<Skill> {
    let mut roots = vec![
        ghost_dir.join("skills"),
        ghost_dir.join(".agents").join("skills"),
    ];
    // A build in Ghost's source uses the skills of the source: the copy beside it is as old as
    // the build and still has the ones that were taken out since.
    if let (None, Ok(exe)) = (crate::config::source_dir(), std::env::current_exe()) {
        if let Some(par) = exe.parent() {
            for candidate in [par.join("skills"), par.join(".agents").join("skills")] {
                if !roots.contains(&candidate) {
                    roots.push(candidate);
                }
            }
        }
    }
    for ws in workspace_skills_dirs() {
        if !roots.contains(&ws) {
            roots.push(ws);
        }
    }

    let mut list = Vec::new();
    let mut seen = HashSet::new();
    for root in roots {
        for s in discover(&root) {
            if seen.insert(s.name.clone()) {
                list.push(s);
            }
        }
    }
    list.sort_by(|a, b| a.name.cmp(&b.name));
    list
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn available_xml(skills: &[Skill]) -> String {
    if skills.is_empty() {
        return String::new();
    }
    let mut lines = vec!["<available_skills>".to_owned()];
    for s in skills {
        lines.push("  <skill>".into());
        lines.push(format!("    <name>{}</name>", xml_escape(&s.name)));
        lines.push(format!(
            "    <description>{}</description>",
            xml_escape(&s.description)
        ));
        if !s.allowed_tools.is_empty() {
            lines.push(format!(
                "    <allowed_tools>{}</allowed_tools>",
                xml_escape(&s.allowed_tools.join(", "))
            ));
        }
        lines.push("  </skill>".into());
    }
    lines.push("</available_skills>".into());
    lines.join("\n")
}

/// The skills that fit `target` with their descriptions, the others by name only: over a
/// hundred descriptions in every model call cost more attention than they give.
pub fn available_for(skills: &[Skill], target: &str, most: usize) -> String {
    if skills.len() <= most {
        return available_xml(skills);
    }
    let fitting = match_for_target(skills, target, most);
    let shown: Vec<Skill> = fitting.iter().map(|s| (*s).clone()).collect();
    let others: Vec<&str> = skills
        .iter()
        .filter(|s| !shown.iter().any(|x| x.name == s.name))
        .map(|s| s.name.as_str())
        .collect();
    let described = available_xml(&shown);
    let body = described
        .strip_prefix("<available_skills>")
        .and_then(|b| b.strip_suffix("</available_skills>"))
        .unwrap_or("\n");
    format!(
        "<available_skills>{body}  <other_skill_names>{}</other_skill_names>\n</available_skills>",
        xml_escape(&others.join(", "))
    )
}

pub fn find<'a>(skills: &'a [Skill], name: &str) -> Result<&'a Skill> {
    skills
        .iter()
        .find(|s| s.name == name)
        .with_context(|| format!("no skill named {name:?}"))
}

pub fn instructions(skill: &Skill) -> Result<String> {
    read_capped(&skill.file)
}

/// The skill's folder as a person would type it (without Windows' `\\?\` prefix).
pub fn folder_shown(skill: &Skill) -> String {
    let shown = skill.dir.display().to_string();
    if let Some(share) = shown.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{share}")
    } else {
        shown.strip_prefix(r"\\?\").unwrap_or(&shown).to_owned()
    }
}

/// Where a skill's own files are, for a skill that has more than its SKILL.md: its text
/// names them as `scripts/x.py` or `references/y.md`, which mean nothing without the folder.
pub fn folder_note(skill: &Skill) -> String {
    let has_files = std::fs::read_dir(&skill.dir)
        .map(|entries| {
            entries
                .flatten()
                .any(|e| !e.file_name().eq_ignore_ascii_case("SKILL.md"))
        })
        .unwrap_or(false);
    if has_files {
        format!(
            "Skill folder: {}\nPaths in this skill such as scripts/… or references/… are inside that folder: read them with read_skill_file, run a script by its full path.\n\n",
            folder_shown(skill)
        )
    } else {
        String::new()
    }
}

/// Strip YAML frontmatter and return the actionable Markdown body capped cleanly.
pub fn body_markdown(skill: &Skill, max_chars: usize) -> Result<String> {
    let raw = read_capped(&skill.file)?;
    let trimmed = raw.trim_start_matches('\u{feff}');
    let body = if let Some(rest) = trimmed.strip_prefix("---") {
        rest.find("\n---")
            .map(|i| rest[i + 4..].trim_start())
            .unwrap_or(trimmed)
    } else {
        trimmed
    };
    Ok(body.chars().take(max_chars).collect())
}

/// The words of a text: lowercase letters and digits, two or more long.
fn word_set(text: &str) -> HashSet<String> {
    text.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() >= 2)
        .map(str::to_owned)
        .collect()
}

/// `needle` in `hay` as a word of its own, not inside a longer one.
fn has_word(hay: &str, needle: &str) -> bool {
    let b = hay.as_bytes();
    hay.match_indices(needle).any(|(i, _)| {
        let end = i + needle.len();
        (i == 0 || !b[i - 1].is_ascii_alphanumeric())
            && (end >= b.len() || !b[end].is_ascii_alphanumeric())
    })
}

/// Two forms of one word ("debug", "debugging"), both at least `n` letters.
fn same_stem(a: &str, b: &str, n: usize) -> bool {
    a.len() >= n && b.len() >= n && (a.starts_with(b) || b.starts_with(a))
}

fn tokenize_target(target: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "the", "and", "for", "with", "this", "that", "from", "into", "your", "have", "what",
        "make", "create", "build", "help", "need", "want", "please", "just", "all", "use", "karo",
        "krna", "hai", "hain", "mein", "me", "ko", "ka", "ki", "ke", "se", "pe", "banao", "dikhao",
        "isko", "usko", "aur", "yeh", "woh", "abhi", "kya", "kaise", "kitna", "kitne", "kitni",
        "kaun", "kaunsa", "kaunsi", "kab", "kahan", "mujhe", "mera", "meri", "mere", "tum", "aap",
        "do", "de", "dena", "chahiye", "wala", "wali", "raha", "rahi", "rahe", "tha", "thi", "kar",
        "kr", "ho", "hota", "hoga", "par", "bhi", "toh", "to", "ek",
    ];
    let mut seen = HashSet::new();
    let mut tokens = Vec::new();
    for raw in target
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
    {
        if raw.len() < 2 || STOP.contains(&raw) {
            continue;
        }
        if seen.insert(raw.to_owned()) {
            tokens.push(raw.to_owned());
        }
    }
    tokens
}

/// Score all loaded skills against a user target/task and return the top `max` matching skills.
pub fn match_for_target<'a>(skills: &'a [Skill], target: &str, max: usize) -> Vec<&'a Skill> {
    if skills.is_empty() || max == 0 || target.trim().is_empty() {
        return Vec::new();
    }
    let low_target = target.to_ascii_lowercase();
    let mut query_tokens = tokenize_target(target);
    // Domain expansions so high-level targets activate full relevant skill combinations
    // As words of their own: there is no "repo" in "report" and no "fix" in "prefix".
    let said: Vec<String> = low_target
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect();
    let has = |stems: &[&str]| {
        said.iter().any(|w| {
            stems.iter().any(|s| {
                w.strip_prefix(s).is_some_and(|end| {
                    matches!(end, "" | "s" | "es" | "d" | "ed" | "ing" | "er" | "ers")
                })
            })
        })
    };
    if low_target.contains("http://")
        || low_target.contains("https://")
        || has(&["website", "browser"])
    {
        for extra in ["web", "browser", "qa", "playwright"] {
            if !query_tokens.iter().any(|t| t == extra) {
                query_tokens.push(extra.into());
            }
        }
    }
    if low_target.contains("github.com")
        || low_target.contains("pull request")
        || has(&["repo", "repository", "repositorie"])
    {
        for extra in ["github", "code", "review", "pr"] {
            if !query_tokens.iter().any(|t| t == extra) {
                query_tokens.push(extra.into());
            }
        }
    }
    if low_target.contains("skill")
        && (low_target.contains("setup")
            || low_target.contains("set up")
            || low_target.contains("install")
            || low_target.contains("create")
            || low_target.contains("github")
            || has(&["repo", "repository"]))
    {
        for extra in ["skill", "setup", "install", "github", "repo"] {
            if !query_tokens.iter().any(|t| t == extra) {
                query_tokens.push(extra.into());
            }
        }
    }
    if has(&[
        "security",
        "audit",
        "vuln",
        "vulnerable",
        "vulnerability",
        "vulnerabilitie",
    ]) {
        for extra in ["security", "audit", "triage", "scan"] {
            if !query_tokens.iter().any(|t| t == extra) {
                query_tokens.push(extra.into());
            }
        }
    }
    if has(&["bug", "error", "fix", "crash"]) {
        for extra in ["debug", "debugging", "systematic", "test"] {
            if !query_tokens.iter().any(|t| t == extra) {
                query_tokens.push(extra.into());
            }
        }
    }

    // Whole words only, and only words that tell skills apart. Matching inside words
    // ("din", a day, inside "coordination") and on words most skills share ("tool",
    // "code", "user") put bug-bounty playbooks into "open this folder".
    struct Words {
        parts: Vec<String>,
        tags: HashSet<String>,
        desc: HashSet<String>,
    }
    let words: Vec<Words> = skills
        .iter()
        .map(|s| Words {
            parts: s
                .name
                .to_ascii_lowercase()
                .split(['-', '_', ' '])
                .filter(|p| p.len() >= 2)
                .map(str::to_owned)
                .collect(),
            tags: s.tags.iter().flat_map(|t| word_set(t)).collect(),
            desc: word_set(&s.description),
        })
        .collect();
    let mut used_by: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for w in &words {
        let mut all: HashSet<&str> = w.desc.iter().map(String::as_str).collect();
        all.extend(w.tags.iter().map(String::as_str));
        all.extend(w.parts.iter().map(String::as_str));
        for x in all {
            *used_by.entry(x).or_default() += 1;
        }
    }
    let rare_limit = (skills.len() / 12).max(2);
    let rare = |w: &str| used_by.get(w).copied().unwrap_or(0) <= rare_limit;

    let mut scored: Vec<(&'a Skill, usize)> = skills
        .iter()
        .zip(&words)
        .filter_map(|(s, w)| {
            let name_low = s.name.to_ascii_lowercase();
            let (mut score, mut described) = (0usize, 0usize);
            if name_low.len() >= 3 && has_word(&low_target, &name_low) {
                score += 12;
            }
            for qt in query_tokens.iter().map(String::as_str) {
                if !rare(qt) {
                    continue;
                }
                if w.parts.iter().any(|p| p == qt) {
                    score += 5;
                } else if w.parts.iter().any(|p| same_stem(qt, p, 4) && rare(p)) {
                    score += 3;
                }
                if w.tags.contains(qt) {
                    score += 4;
                } else if w.tags.iter().any(|t| same_stem(qt, t, 4) && rare(t)) {
                    score += 3;
                }
                if w.desc.contains(qt) {
                    described += 2;
                } else if w.desc.iter().any(|d| same_stem(qt, d, 5) && rare(d)) {
                    described += 1;
                }
            }
            // Any long text shares a few words with any description ("status", "resolved"):
            // there the name or a tag has to fit as well.
            score += if query_tokens.len() > 14 {
                described.min(4)
            } else {
                described
            };
            (score >= 5).then_some((s, score))
        })
        .collect();

    scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.name.cmp(&b.0.name)));
    scored.into_iter().take(max).map(|(s, _)| s).collect()
}

/// Render combined concise instructions for auto-matched target skills.
pub fn build_auto_matched_block(matched: &[&Skill]) -> String {
    if matched.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "\n\n## Auto-Matched Skills Active for This Target\n\
         The following matching skills were automatically activated for this request. Combine and apply their workflows & toolsets:\n",
    );
    let mut total = 0usize;
    for s in matched {
        if total >= 6000 {
            break;
        }
        let whole = body_markdown(s, usize::MAX).unwrap_or_default();
        let whole = whole.trim();
        let mut body: String = whole.chars().take(1400).collect();
        if body.len() < whole.len() {
            body.push_str("\n… (only its start: `activate_skill` gives all of it)");
        }
        let block = format!(
            "\n### Skill: `{}` ({})\n{}{}\n",
            s.name,
            if s.allowed_tools.is_empty() {
                "standard tools".to_owned()
            } else {
                format!("tools: {}", s.allowed_tools.join(", "))
            },
            folder_note(s),
            body
        );
        total += block.len();
        out.push_str(&block);
    }
    out
}

/// Read a file inside an activated skill's folder; paths may not escape it.
pub fn read_file(skill: &Skill, relative: &str) -> Result<String> {
    let rel = relative.trim();
    if rel.is_empty() {
        bail!("relative_path is required");
    }
    let candidate = skill
        .dir
        .join(rel)
        .canonicalize()
        .with_context(|| format!("{rel} does not exist in skill {}", skill.name))?;
    if !candidate.starts_with(&skill.dir) {
        bail!("relative_path must stay inside the skill folder");
    }
    read_capped(&candidate)
}

fn read_capped(path: &Path) -> Result<String> {
    let len = std::fs::metadata(path)?.len();
    if len > MAX_FILE {
        bail!("{} is {len} bytes; the limit is {MAX_FILE}", path.display());
    }
    Ok(std::fs::read_to_string(path)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_and_guards_paths() {
        let root = std::env::temp_dir().join(format!("ghost-skills-{}", uuid::Uuid::new_v4()));
        let dir = root.join("invoice");
        std::fs::create_dir_all(dir.join("ref")).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            "---\nname: invoice\ndescription: Fill in an invoice <fast>\nallowed-tools: [write_file]\n---\nSteps here.",
        )
        .unwrap();
        std::fs::write(dir.join("ref").join("rates.txt"), "rate=5").unwrap();
        std::fs::write(root.join("secret.txt"), "nope").unwrap();
        std::fs::create_dir_all(root.join("broken")).unwrap();
        std::fs::write(root.join("broken").join("SKILL.md"), "no frontmatter").unwrap();

        let skills = discover(&root);
        assert_eq!(skills.len(), 1);
        let xml = available_xml(&skills);
        assert!(xml.contains("&lt;fast&gt;"));
        let s = find(&skills, "invoice").unwrap();
        assert!(instructions(s).unwrap().contains("Steps here"));
        assert_eq!(read_file(s, "ref/rates.txt").unwrap(), "rate=5");
        assert!(read_file(s, "../secret.txt").is_err());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn lenient_parser_handles_colons_and_csv_allowed_tools_and_matches_target() {
        let root =
            std::env::temp_dir().join(format!("ghost-skills-lenient-{}", uuid::Uuid::new_v4()));
        let qa_dir = root.join("advanced-qa");
        let gh_dir = root.join("github");
        std::fs::create_dir_all(&qa_dir).unwrap();
        std::fs::create_dir_all(&gh_dir).unwrap();
        std::fs::write(
            qa_dir.join("SKILL.md"),
            "---\nname: advanced-qa\ndescription: Specialized QA: uncover UX friction and bugs\nallowed-tools: Bash, Read, Task\n---\nRun browser checks.",
        )
        .unwrap();
        std::fs::write(
            gh_dir.join("SKILL.md"),
            "---\nname: github\ndescription: GitHub PRs and repository triage\nallowed-tools: mcp_github, run_shell\n---\nCheck PR status.",
        )
        .unwrap();

        let skills = discover(&root);
        assert_eq!(skills.len(), 2);
        let qa = find(&skills, "advanced-qa").unwrap();
        assert_eq!(qa.allowed_tools, vec!["Bash", "Read", "Task"]);
        let matched = match_for_target(
            &skills,
            "https://github.com/org/repo pull request UX audit bugs",
            4,
        );
        assert!(!matched.is_empty());
        assert!(matched.iter().any(|s| s.name == "github"));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn matching_needs_whole_words_that_tell_skills_apart() {
        let skill = |name: &str, description: &str, tags: &[&str]| Skill {
            name: name.into(),
            description: description.into(),
            allowed_tools: Vec::new(),
            tags: tags.iter().map(|t| (*t).to_owned()).collect(),
            trust: TrustTier::Trusted,
            dir: PathBuf::new(),
            file: PathBuf::new(),
        };
        let mut skills = vec![
            skill(
                "agent-coordination",
                "Spawning agents and coordinating multi-agent tasks with a tool pool.",
                &["coordinator"],
            ),
            skill(
                "browser-use",
                "Drive web pages in the browser with a tool.",
                &["web"],
            ),
            skill(
                "agent-desktop-windows",
                "Control native Windows desktop apps with a tool.",
                &["desktop"],
            ),
        ];
        // Enough skills that a word they all share stops counting.
        for i in 0..24 {
            skills.push(skill(
                &format!("filler-{i}"),
                "A tool that helps with code for the user.",
                &[],
            ));
        }
        let names = |target: &str| {
            match_for_target(&skills, target, 4)
                .iter()
                .map(|s| s.name.clone())
                .collect::<Vec<_>>()
        };
        assert!(
            names("abhi kitne baje hain aur aaj kaunsa din hai?").is_empty(),
            "\"din\" is not inside \"coordination\""
        );
        assert!(
            names("use a tool to write code").is_empty(),
            "words every skill uses pick none"
        );
        assert_eq!(names("YouTube kholo browser mein"), ["browser-use"]);
        assert_eq!(
            names("minimize all desktop windows"),
            ["agent-desktop-windows"]
        );
        assert!(
            names("coordinate the agents").contains(&"agent-coordination".to_owned()),
            "stems still count"
        );

        skills.push(skill(
            "exposure-monitoring",
            "Report whether each resolved finding has a new status in the source, with a fallback.",
            &["asm"],
        ));
        skills.push(skill("github", "Pull requests and repositories.", &[]));
        let names = |target: &str| {
            match_for_target(&skills, target, 4)
                .iter()
                .map(|s| s.name.clone())
                .collect::<Vec<_>>()
        };
        let job = "Verify that the notes file exists and is readable, say which path form resolved and use the long form as a fallback. Give the size in bytes, an encoding hint and a language hint from the first sample, and return that status when the source is missing, empty or binary.";
        assert!(names(job).is_empty(), "{:?}", names(job));
        assert!(
            names("write my weekly report").is_empty(),
            "a report is no repo"
        );
        assert_eq!(names("clone this repo"), ["github"]);
    }

    #[test]
    fn discovers_workspace_skill_setup_and_matches_setup_requests() {
        let tmp = std::env::temp_dir().join(format!("ghost-skills-all-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let all = discover_all(&tmp);
        assert!(all.iter().any(|s| s.name == "skill-setup"));
        let matched = match_for_target(&all, "set up the skill from this GitHub repo", 4);
        assert!(matched.iter().any(|s| s.name == "skill-setup"));
        std::fs::remove_dir_all(tmp).ok();
    }
}
