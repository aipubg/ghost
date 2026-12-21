//! Projects and Artifacts.
//!
//! Projects: a named workspace with its own instructions, a working folder and
//! knowledge files. The active project is added to every system prompt, so
//! Ghost works "inside" it. Stored in %APPDATA%\Ghost\projects.json.
//!
//! Artifacts: standalone things Ghost makes (a web page, a document, code, an
//! SVG or a diagram). The agent creates them with `create_artifact` and edits
//! them with `update_artifact`; every edit is a new version. The app shows them
//! in a side panel and on the Artifacts page. Stored in %APPDATA%\Ghost\artifacts.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

fn now_ms() -> i64 {
    super::text::unix_ms()
}

fn atomic_write(path: &Path, text: &str) -> Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    // A unique staging name, so two writers never share a temp file.
    let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, text)?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..10].to_owned()
}

// ── Projects ─────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Project {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub instructions: String,
    /// Default working folder for file work in this project.
    #[serde(default)]
    pub folder: String,
    /// Knowledge files Ghost reads with the project (absolute paths).
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub created: i64,
    #[serde(default)]
    pub updated: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Projects {
    #[serde(default)]
    pub active: String,
    #[serde(default)]
    pub projects: Vec<Project>,
}

const KNOWLEDGE_BUDGET: usize = 24_000;
const TEXT_EXT: &[&str] = &[
    "txt", "md", "markdown", "json", "yaml", "yml", "toml", "csv", "rs", "py", "js", "ts", "tsx",
    "jsx", "html", "css", "c", "h", "cpp", "go", "java", "cs", "sql", "xml", "ini", "log", "ps1",
    "sh", "bat",
];

impl Projects {
    pub fn path(dir: &Path) -> PathBuf {
        dir.join("projects.json")
    }

    pub fn load(dir: &Path) -> Result<Self> {
        let f = Self::path(dir);
        if !f.exists() {
            return Ok(Self::default());
        }
        let t = std::fs::read_to_string(&f)?;
        serde_json::from_str(t.trim_start_matches('\u{feff}'))
            .with_context(|| format!("{} is not valid JSON", f.display()))
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        atomic_write(&Self::path(dir), &serde_json::to_string_pretty(self)?)
    }

    pub fn active(&self) -> Option<&Project> {
        self.projects.iter().find(|p| p.id == self.active)
    }

    /// Add or update; returns the id.
    pub fn upsert(&mut self, mut p: Project) -> Result<String> {
        p.name = p.name.trim().chars().take(80).collect();
        if p.name.is_empty() {
            bail!("give the project a name");
        }
        p.instructions = p.instructions.trim().chars().take(8_000).collect();
        p.folder = p.folder.trim().to_owned();
        if !p.folder.is_empty() && !Path::new(&p.folder).is_absolute() {
            bail!("the folder must be a full path, e.g. E:\\work");
        }
        p.files = p
            .files
            .iter()
            .map(|f| f.trim().trim_matches('"').to_owned())
            .filter(|f| !f.is_empty())
            .take(50)
            .collect();
        if let Some(bad) = p.files.iter().find(|f| !Path::new(f).is_absolute()) {
            bail!("file paths must be full paths: {bad}");
        }
        let t = now_ms();
        p.updated = t;
        match self
            .projects
            .iter_mut()
            .find(|x| !p.id.is_empty() && x.id == p.id)
        {
            Some(old) => {
                p.created = old.created;
                *old = p.clone();
            }
            None => {
                p.id = new_id();
                p.created = t;
                self.projects.push(p.clone());
            }
        }
        Ok(p.id)
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let n = self.projects.len();
        self.projects.retain(|p| p.id != id);
        if self.active == id {
            self.active.clear();
        }
        n != self.projects.len()
    }

    pub fn activate(&mut self, id: &str) -> Result<()> {
        if !id.is_empty() && !self.projects.iter().any(|p| p.id == id) {
            bail!("no such project");
        }
        self.active = id.to_owned();
        Ok(())
    }
}

/// System-prompt text for the active project (empty when none is active).
pub fn project_block(dir: &Path) -> String {
    let Ok(store) = Projects::load(dir) else {
        return String::new();
    };
    let Some(p) = store.active() else {
        return String::new();
    };
    let mut s = format!("\n\n## Current project: {}\nThe user is working in this project; keep answers and file work inside it.", p.name);
    if !p.instructions.is_empty() {
        s.push_str("\n### Project instructions\n");
        s.push_str(&p.instructions);
    }
    if !p.folder.is_empty() {
        s.push_str(&format!(
            "\n### Project folder\n{} — save new files here unless told otherwise.",
            p.folder
        ));
    }
    if !p.files.is_empty() {
        s.push_str("\n### Project knowledge\n");
        let mut budget = KNOWLEDGE_BUDGET;
        let mut listed = Vec::new();
        for f in &p.files {
            let path = Path::new(f);
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_lowercase();
            let text = if TEXT_EXT.contains(&ext.as_str()) {
                std::fs::read_to_string(path).ok()
            } else {
                None
            };
            match text {
                Some(t) if t.len() <= budget => {
                    budget -= t.len();
                    s.push_str(&format!("<file path=\"{f}\">\n{t}\n</file>\n"));
                }
                _ => listed.push(f.as_str()),
            }
        }
        if !listed.is_empty() {
            s.push_str(&format!(
                "Also part of the project (read them with read_file / read_lines when needed): {}",
                listed.join("; ")
            ));
        }
    }
    s
}

// ── Artifacts ────────────────────────────────────────────────────────────────

pub const KINDS: &[&str] = &["html", "markdown", "code", "svg", "mermaid", "text"];
const MAX_ARTIFACT: usize = 2_000_000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Artifact {
    pub id: String,
    pub title: String,
    pub kind: String,
    #[serde(default)]
    pub language: String,
    pub version: u32,
    pub created: i64,
    pub updated: i64,
    #[serde(default)]
    pub project: String,
}

impl Artifact {
    pub fn ext(&self) -> &str {
        match self.kind.as_str() {
            "html" => "html",
            "markdown" => "md",
            "svg" => "svg",
            "mermaid" => "mmd",
            "text" => "txt",
            _ => match self.language.to_lowercase().as_str() {
                "rust" | "rs" => "rs",
                "python" | "py" => "py",
                "javascript" | "js" => "js",
                "typescript" | "ts" => "ts",
                "html" => "html",
                "css" => "css",
                "json" => "json",
                "powershell" | "ps1" => "ps1",
                "bash" | "sh" => "sh",
                "sql" => "sql",
                "go" => "go",
                "java" => "java",
                "c" => "c",
                "cpp" | "c++" => "cpp",
                "csharp" | "c#" | "cs" => "cs",
                "yaml" | "yml" => "yaml",
                "toml" => "toml",
                "xml" => "xml",
                _ => "txt",
            },
        }
    }
}

fn art_dir(dir: &Path) -> PathBuf {
    dir.join("artifacts")
}
fn art_index(dir: &Path) -> PathBuf {
    art_dir(dir).join("index.json")
}

/// One writer at a time for the artifact index (create/update/delete).
fn index_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    L.lock().unwrap_or_else(|p| p.into_inner())
}

fn meta_path(dir: &Path, id: &str) -> PathBuf {
    art_dir(dir).join(id).join("meta.json")
}

/// The index as saved. A missing index is empty; a damaged one is an error, never "empty".
fn load_index(dir: &Path) -> Result<Vec<Artifact>> {
    match std::fs::read_to_string(art_index(dir)) {
        Ok(t) => serde_json::from_str(t.trim_start_matches('\u{feff}'))
            .context("the artifacts index is damaged"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(anyhow::Error::from(e).context("the artifacts index could not be read")),
    }
}

/// Rebuild the index from each artifact folder (its meta.json, or its version files).
/// The damaged index is kept beside it first, so nothing is lost.
fn rebuild_index(dir: &Path) -> Result<Vec<Artifact>> {
    let idx = art_index(dir);
    if idx.exists() {
        let keep = art_dir(dir).join(format!("index.damaged-{}.json", now_ms()));
        std::fs::copy(&idx, &keep).context("could not keep a copy of the damaged index")?;
        tracing::warn!(
            "artifacts index was damaged; kept a copy at {}",
            keep.display()
        );
    }
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(art_dir(dir)) else {
        return Ok(out);
    };
    for e in entries.flatten() {
        let folder = e.path();
        if !folder.is_dir() {
            continue;
        }
        let id = e.file_name().to_string_lossy().into_owned();
        if let Some(a) = std::fs::read_to_string(folder.join("meta.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Artifact>(&t).ok())
        {
            out.push(a);
            continue;
        }
        // Older artifacts without meta.json: recover what the files tell us.
        let mut best: Option<(u32, String, i64)> = None;
        for f in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            let Some((stem, ext)) = name.split_once('.') else {
                continue;
            };
            let Some(v) = stem.strip_prefix('v').and_then(|n| n.parse::<u32>().ok()) else {
                continue;
            };
            let modified = f
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            if best.as_ref().map_or(true, |b| v > b.0) {
                best = Some((v, ext.to_owned(), modified));
            }
        }
        if let Some((version, ext, modified)) = best {
            let kind = match ext.as_str() {
                "html" => "html",
                "md" => "markdown",
                "svg" => "svg",
                "mmd" => "mermaid",
                "txt" => "text",
                _ => "code",
            };
            out.push(Artifact {
                id: id.clone(),
                title: format!("Recovered {id}"),
                kind: kind.into(),
                language: if kind == "code" { ext } else { String::new() },
                version,
                created: modified,
                updated: modified,
                project: String::new(),
            });
        }
    }
    save_index(dir, &out)?;
    Ok(out)
}

/// The index for a change: damaged indexes are rebuilt instead of being overwritten with nothing.
fn index_for_write(dir: &Path) -> Result<Vec<Artifact>> {
    match load_index(dir) {
        Ok(v) => Ok(v),
        Err(e) => {
            tracing::warn!("{e:#}; rebuilding it from the artifact folders");
            rebuild_index(dir)
        }
    }
}

pub fn list(dir: &Path) -> Vec<Artifact> {
    let mut v = match load_index(dir) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!("{e:#}; rebuilding it from the artifact folders");
            let _guard = index_lock();
            rebuild_index(dir).unwrap_or_default()
        }
    };
    v.sort_by(|a, b| b.updated.cmp(&a.updated));
    v
}

fn save_index(dir: &Path, v: &[Artifact]) -> Result<()> {
    atomic_write(&art_index(dir), &serde_json::to_string_pretty(v)?)
}

fn version_path(dir: &Path, a: &Artifact, version: u32) -> PathBuf {
    art_dir(dir)
        .join(&a.id)
        .join(format!("v{version}.{}", a.ext()))
}

/// Write a version file that must not exist yet (two writers can't both claim it).
fn write_new_version(path: &Path, content: &str) -> Result<()> {
    use std::io::Write;
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .with_context(|| {
            format!(
                "{} already exists; someone else saved this version first",
                path.display()
            )
        })?;
    f.write_all(content.as_bytes())?;
    f.sync_all()?;
    Ok(())
}

fn check_content(content: &str) -> Result<()> {
    if content.trim().is_empty() {
        bail!("the artifact is empty");
    }
    if content.len() > MAX_ARTIFACT {
        bail!("the artifact is larger than 2 MB");
    }
    Ok(())
}

pub fn create(
    dir: &Path,
    title: &str,
    kind: &str,
    language: &str,
    content: &str,
) -> Result<Artifact> {
    let kind = kind.trim().to_lowercase();
    if !KINDS.contains(&kind.as_str()) {
        bail!("kind must be one of {}", KINDS.join(", "));
    }
    check_content(content)?;
    let title: String = title.trim().chars().take(120).collect();
    let t = now_ms();
    let project = Projects::load(dir)
        .ok()
        .map(|p| p.active)
        .unwrap_or_default();
    let a = Artifact {
        id: new_id(),
        title: if title.is_empty() {
            "Untitled".into()
        } else {
            title
        },
        kind,
        language: language.trim().to_lowercase(),
        version: 1,
        created: t,
        updated: t,
        project,
    };
    let _guard = index_lock();
    write_new_version(&version_path(dir, &a, 1), content)?;
    atomic_write(&meta_path(dir, &a.id), &serde_json::to_string_pretty(&a)?)?;
    let mut all = index_for_write(dir)?;
    // A rebuilt index may already hold it (its folder was written first).
    all.retain(|x| x.id != a.id);
    all.push(a.clone());
    save_index(dir, &all)?;
    Ok(a)
}

#[cfg(test)]
pub fn update(dir: &Path, id: &str, content: &str, title: Option<&str>) -> Result<Artifact> {
    update_checked(dir, id, content, title, None)
}

/// Save a new version. With `expected_version`, a stale edit (someone saved in between) is refused.
pub fn update_checked(
    dir: &Path,
    id: &str,
    content: &str,
    title: Option<&str>,
    expected_version: Option<u32>,
) -> Result<Artifact> {
    check_content(content)?;
    let _guard = index_lock();
    let mut all = index_for_write(dir)?;
    let a = all
        .iter_mut()
        .find(|a| a.id == id)
        .with_context(|| format!("no artifact {id}"))?;
    if let Some(exp) = expected_version {
        if exp != a.version {
            bail!(
                "conflict: \"{}\" is now at version {}, not {exp}. Read the latest version and apply your change to it.",
                a.title,
                a.version
            );
        }
    }
    let mut next = a.clone();
    next.version += 1;
    next.updated = now_ms();
    if let Some(t) = title.map(str::trim).filter(|t| !t.is_empty()) {
        next.title = t.chars().take(120).collect();
    }
    write_new_version(&version_path(dir, &next, next.version), content)?;
    atomic_write(
        &meta_path(dir, &next.id),
        &serde_json::to_string_pretty(&next)?,
    )?;
    *a = next.clone();
    save_index(dir, &all)?;
    Ok(next)
}

/// (meta, content) of a version (latest when None).
pub fn get(dir: &Path, id: &str, version: Option<u32>) -> Result<(Artifact, String)> {
    let a = list(dir)
        .into_iter()
        .find(|a| a.id == id)
        .with_context(|| format!("no artifact {id}"))?;
    let v = version.unwrap_or(a.version).clamp(1, a.version);
    let text =
        std::fs::read_to_string(version_path(dir, &a, v)).context("artifact file missing")?;
    Ok((a, text))
}

/// Delete an artifact (its folder goes to the Recycle Bin).
pub fn delete(dir: &Path, id: &str) -> Result<()> {
    let _guard = index_lock();
    let mut all = index_for_write(dir)?;
    let n = all.len();
    all.retain(|a| a.id != id);
    if all.len() == n {
        bail!("no artifact {id}");
    }
    let folder = art_dir(dir).join(id);
    if folder.exists() {
        super::files::recycle(&folder)?;
    }
    save_index(dir, &all)
}

/// Copy the latest version to the user's Downloads folder; returns the path.
pub fn export(dir: &Path, id: &str) -> Result<PathBuf> {
    let (a, text) = get(dir, id, None)?;
    let downloads = dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
        .context("no Downloads folder")?;
    std::fs::create_dir_all(&downloads)?;
    let stem: String = a
        .title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim()
        .to_owned();
    let stem = if stem.is_empty() { a.id.clone() } else { stem };
    let mut out = downloads.join(format!("{stem}.{}", a.ext()));
    let mut n = 2;
    while out.exists() {
        out = downloads.join(format!("{stem} ({n}).{}", a.ext()));
        n += 1;
    }
    std::fs::write(&out, text)?;
    Ok(out)
}

/// What the app needs to show one artifact.
pub fn view_json(dir: &Path, id: &str, version: Option<u32>) -> Result<Value> {
    let (a, content) = get(dir, id, version)?;
    let v = version.unwrap_or(a.version).clamp(1, a.version);
    Ok(json!({ "artifact": a, "content": content, "shown_version": v }))
}

/// System-prompt guidance for making artifacts.
pub const ARTIFACT_GUIDE: &str = "\n\n## Artifacts\nWhen you make a standalone deliverable the user will keep, run or reuse — a web page or small app (kind html, one self-contained file), a document or report (markdown), a code file longer than about 20 lines (code, with language), an SVG image (svg) or a diagram (mermaid) — create it with create_artifact instead of pasting it into the reply. To change one, call update_artifact with its id and the full new content. Then answer in one or two sentences; the user sees the artifact in a side panel.";

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("ghost-studio-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn projects_flow() {
        let dir = tmp();
        let mut s = Projects::load(&dir).unwrap();
        assert!(s
            .upsert(Project {
                name: " ".into(),
                ..Default::default()
            })
            .is_err());
        assert!(s
            .upsert(Project {
                name: "X".into(),
                folder: "relative".into(),
                ..Default::default()
            })
            .is_err());
        let note = dir.join("notes.md");
        std::fs::write(&note, "Deadline is Friday.").unwrap();
        let id = s
            .upsert(Project {
                name: "Launch".into(),
                instructions: "Write in Hinglish.".into(),
                folder: dir.display().to_string(),
                files: vec![note.display().to_string()],
                ..Default::default()
            })
            .unwrap();
        s.activate(&id).unwrap();
        s.save(&dir).unwrap();
        let block = project_block(&dir);
        assert!(
            block.contains("Current project: Launch")
                && block.contains("Write in Hinglish.")
                && block.contains("Deadline is Friday.")
        );
        let mut s = Projects::load(&dir).unwrap();
        let mut p = s.active().unwrap().clone();
        p.name = "Launch v2".into();
        assert_eq!(s.upsert(p).unwrap(), id, "editing keeps the id");
        assert!(s.remove(&id));
        assert!(s.active.is_empty(), "deleting the active project clears it");
        s.save(&dir).unwrap();
        assert_eq!(project_block(&dir), "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn artifacts_flow() {
        let dir = tmp();
        assert!(create(&dir, "x", "exe", "", "a").is_err());
        assert!(create(&dir, "x", "html", "", "  ").is_err());
        let a = create(&dir, "Hello page", "html", "", "<h1>v1</h1>").unwrap();
        assert_eq!(a.version, 1);
        let b = update(&dir, &a.id, "<h1>v2</h1>", Some("Hello page 2")).unwrap();
        assert_eq!(b.version, 2);
        assert_eq!(get(&dir, &a.id, None).unwrap().1, "<h1>v2</h1>");
        assert_eq!(get(&dir, &a.id, Some(1)).unwrap().1, "<h1>v1</h1>");
        assert_eq!(list(&dir)[0].title, "Hello page 2");
        let c = create(&dir, "lib", "code", "Rust", "fn main() {}").unwrap();
        assert_eq!(c.ext(), "rs");
        let v = view_json(&dir, &c.id, None).unwrap();
        assert_eq!(v["content"], "fn main() {}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_edits_conflict_and_a_damaged_index_is_rebuilt() {
        let dir = tmp();
        let a = create(&dir, "Notes", "markdown", "", "one").unwrap();
        let b = create(&dir, "Page", "html", "", "<p>x</p>").unwrap();
        update_checked(&dir, &a.id, "two", None, Some(1)).unwrap();
        let stale = update_checked(&dir, &a.id, "two-again", None, Some(1));
        assert!(
            stale.unwrap_err().to_string().contains("conflict"),
            "second writer on v1 is refused"
        );
        // A damaged index: the next create must not wipe the other artifacts.
        std::fs::write(art_index(&dir), "{ not json").unwrap();
        create(&dir, "New", "text", "", "hello").unwrap();
        let all = list(&dir);
        assert!(
            all.iter().any(|x| x.id == a.id && x.version == 2),
            "kept, with its latest version"
        );
        assert!(all.iter().any(|x| x.id == b.id), "kept");
        assert_eq!(all.len(), 3);
        let kept = std::fs::read_dir(art_dir(&dir))
            .unwrap()
            .flatten()
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("index.damaged-")
            });
        assert!(kept, "the damaged index is kept for inspection");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
